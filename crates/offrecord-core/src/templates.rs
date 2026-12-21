//! Note templates: Markdown files with a small front matter block.
//!
//! ```text
//! ---
//! id: general-notes
//! name: General notes
//! description: Summary, key points, decisions and next steps
//! ---
//! Instructions for the model...
//! ```
//!
//! Built-in templates ship with the app; user templates live in
//! `<app data>/templates/*.md` and override built-ins with the same id.

use std::io;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::{fsutil, paths};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Template {
    pub id: String,
    pub name: String,
    pub description: String,
    pub prompt: String,
    pub builtin: bool,
}

const BUILTIN: &[&str] = &[
    include_str!("../templates/general-notes.md"),
    include_str!("../templates/key-takeaways.md"),
    include_str!("../templates/action-items.md"),
    include_str!("../templates/questions-answers.md"),
];

pub const DEFAULT_TEMPLATE: &str = "general-notes";

/// Parses a template file; `None` if the front matter is missing an id.
pub fn parse(text: &str, builtin: bool) -> Option<Template> {
    let text = text.trim_start_matches('\u{feff}');
    let rest = text.strip_prefix("---")?;
    let end = rest.find("\n---")?;
    let (header, body) = rest.split_at(end);
    let body = body.trim_start_matches("\n---").trim();
    let mut id = None;
    let mut name = None;
    let mut description = String::new();
    for line in header.lines() {
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        let v = v.trim().to_string();
        match k.trim() {
            "id" => id = Some(v),
            "name" => name = Some(v),
            "description" => description = v,
            _ => {}
        }
    }
    let id = id.filter(|i| !i.is_empty())?;
    Some(Template {
        name: name.unwrap_or_else(|| id.clone()),
        id,
        description,
        prompt: body.to_string(),
        builtin,
    })
}

/// The user's own templates.
fn user_dir() -> PathBuf {
    paths::app_data_dir().join("templates")
}

/// Built-in templates followed by user templates (user ones replace built-ins).
pub fn list() -> Vec<Template> {
    list_with_user_dir(&user_dir())
}

pub fn list_with_user_dir(dir: &Path) -> Vec<Template> {
    let mut out: Vec<Template> = BUILTIN.iter().filter_map(|t| parse(t, true)).collect();
    if let Ok(entries) = std::fs::read_dir(dir) {
        let mut files: Vec<_> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "md"))
            .collect();
        files.sort();
        for path in files {
            let Some(t) = std::fs::read_to_string(&path)
                .ok()
                .and_then(|s| parse(&s, false))
            else {
                tracing::warn!(file = %path.display(), "skipping invalid template");
                continue;
            };
            if let Some(existing) = out.iter_mut().find(|e| e.id == t.id) {
                *existing = t;
            } else {
                out.push(t);
            }
        }
    }
    out
}

/// An id for a new template with this name that none of `templates` has, so it
/// replaces none of them. Ids are file names in plain letters, and a name in
/// another script may leave nothing of itself.
pub fn new_id(name: &str, templates: &[Template]) -> String {
    let words: Vec<String> = name
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_ascii_lowercase)
        .collect();
    let base = if words.is_empty() {
        "template".to_string()
    } else {
        words.join("-")
    };
    let taken = |id: &str| templates.iter().any(|t| t.id == id);
    let mut id = base.clone();
    let mut n = 2;
    while taken(&id) {
        id = format!("{base}-{n}");
        n += 1;
    }
    id
}

pub fn get(id: &str) -> Option<Template> {
    list().into_iter().find(|t| t.id == id)
}

/// Saves a template of the user's own and returns it as it will be read. With
/// an empty `id` it is a new one; the id of a built-in replaces that.
pub fn save(id: &str, name: &str, description: &str, prompt: &str) -> io::Result<Template> {
    save_in(&user_dir(), id, name, description, prompt)
}

fn save_in(
    dir: &Path,
    id: &str,
    name: &str,
    description: &str,
    prompt: &str,
) -> io::Result<Template> {
    let one_line = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    let (name, description) = (one_line(name), one_line(description));
    let id = if id.trim().is_empty() {
        new_id(&name, &list_with_user_dir(dir))
    } else {
        id.trim()
            .to_lowercase()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect()
    };
    let text = format!(
        "---\nid: {id}\nname: {name}\ndescription: {description}\n---\n{}\n",
        prompt.trim()
    );
    fsutil::write_atomic(&dir.join(format!("{id}.md")), text.as_bytes())?;
    parse(&text, false).ok_or_else(|| io::Error::other("the template can't be read back"))
}

/// Deletes a template of the user's own. A built-in it replaced is back then.
pub fn delete(id: &str) -> io::Result<()> {
    match std::fs::remove_file(user_dir().join(format!("{id}.md"))) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_templates_replace_none() {
        let mut all = list_with_user_dir(Path::new("/nonexistent"));
        assert_eq!(new_id("Sales: first call!", &all), "sales-first-call");
        assert_eq!(new_id("General notes", &all), "general-notes-2");
        for (name, id) in [("Интервью", "template"), ("Планёрка", "template-2")] {
            assert_eq!(new_id(name, &all), id);
            all.push(Template {
                id: id.into(),
                name: name.into(),
                description: String::new(),
                prompt: String::new(),
                builtin: false,
            });
        }
    }

    #[test]
    fn a_saved_template_is_read_back() {
        let dir = tempfile::tempdir().unwrap();
        let prompt = "Write an email.\n\n---\n\nname: not the header\n";
        let new = save_in(dir.path(), "", " Follow-up:\n email ", "", prompt).unwrap();
        assert_eq!(new.id, "follow-up-email");
        assert_eq!(new.name, "Follow-up: email");
        assert_eq!(new.prompt, prompt.trim());
        let all = list_with_user_dir(dir.path());
        assert_eq!(all.last(), Some(&new));
        // Another of the same name is another template, and the same id the same.
        let second = save_in(dir.path(), "", "Follow-up: email", "", "Shorter.").unwrap();
        assert_eq!(second.id, "follow-up-email-2");
        save_in(dir.path(), &new.id, "Follow-up", "To a client", "Short.").unwrap();
        let all = list_with_user_dir(dir.path());
        assert_eq!(all.len(), BUILTIN.len() + 2);
        let changed = all.iter().find(|t| t.id == new.id).unwrap();
        assert_eq!(
            (changed.name.as_str(), changed.prompt.as_str()),
            ("Follow-up", "Short.")
        );
    }

    #[test]
    fn builtins_parse() {
        let all = list_with_user_dir(Path::new("/nonexistent"));
        assert_eq!(all.len(), 4);
        assert!(all.iter().all(|t| t.builtin && !t.prompt.is_empty()));
        assert_eq!(all[0].id, DEFAULT_TEMPLATE);
        assert_eq!(all[0].name, "General notes");
    }

    #[test]
    fn user_templates_override_and_extend() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("a.md"),
            "---\nid: general-notes\nname: My notes\n---\nCustom.",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("b.md"),
            "---\nid: sales\nname: Sales call\ndescription: BANT\n---\nQualify.",
        )
        .unwrap();
        std::fs::write(dir.path().join("broken.md"), "no front matter").unwrap();
        let all = list_with_user_dir(dir.path());
        assert_eq!(all.len(), 5);
        let general = all.iter().find(|t| t.id == "general-notes").unwrap();
        assert_eq!(general.prompt, "Custom.");
        assert!(!general.builtin);
        assert!(
            all.iter()
                .any(|t| t.id == "sales" && t.description == "BANT")
        );
    }
}
