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
    /// The user's version of a built-in one, which is back once it is deleted.
    pub customized: bool,
}

const BUILTIN: &[&str] = &[
    include_str!("../templates/general-notes.md"),
    include_str!("../templates/key-takeaways.md"),
    include_str!("../templates/action-items.md"),
    include_str!("../templates/questions-answers.md"),
];

pub const DEFAULT_TEMPLATE: &str = "general-notes";
/// Maximum characters of a template's name in its id.
const MAX_ID_CHARS: usize = 40;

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
        customized: false,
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
    for (_, t) in files(dir) {
        if let Some(existing) = out.iter_mut().find(|e| e.id == t.id) {
            let customized = existing.builtin || existing.customized;
            *existing = Template { customized, ..t };
        } else {
            out.push(t);
        }
    }
    out
}

/// The user's templates with their files, by name. A file that people made
/// themselves can be called anything, and of two with the same id the last one
/// counts.
fn files(dir: &Path) -> Vec<(PathBuf, Template)> {
    let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
    let mut paths: Vec<_> = entries
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "md"))
        .collect();
    paths.sort();
    let read = |path: PathBuf| {
        let text = std::fs::read_to_string(&path).ok();
        let template = text.and_then(|text| parse(&text, false));
        if template.is_none() {
            tracing::warn!(file = %path.display(), "skipping invalid template");
        }
        Some((path, template?))
    };
    paths.into_iter().filter_map(read).collect()
}

/// An id for a new template. Ids are file names in plain letters, and a name in
/// another script may leave nothing of itself. The random end keeps an id from
/// ever coming back: notes know by it what they were written from, and those of
/// a deleted template would become the new one's.
fn new_id(name: &str) -> String {
    let words: Vec<String> = name
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_ascii_lowercase)
        .collect();
    let mut base = words.join("-");
    base.truncate(MAX_ID_CHARS);
    if base.is_empty() {
        base.push_str("template");
    }
    let random = crate::meeting::new_id();
    let end = &random[random.len() - 6..];
    format!("{}-{end}", base.trim_end_matches('-'))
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
    let there = files(dir).into_iter().rfind(|(_, t)| t.id == id.trim());
    let (path, id) = there.map_or_else(
        || {
            let id = if id.trim().is_empty() {
                new_id(&name)
            } else {
                let plain = |c: char| if c.is_ascii_alphanumeric() { c } else { '-' };
                id.trim().to_lowercase().chars().map(plain).collect()
            };
            (dir.join(format!("{id}.md")), id)
        },
        |(path, t)| (path, t.id),
    );
    let text = format!(
        "---\nid: {id}\nname: {name}\ndescription: {description}\n---\n{}\n",
        prompt.trim()
    );
    fsutil::write_atomic(&path, text.as_bytes())?;
    parse(&text, false).ok_or_else(|| io::Error::other("the template can't be read back"))
}

/// Deletes a template of the user's own. A built-in it replaced is back then.
pub fn delete(id: &str) -> io::Result<()> {
    delete_in(&user_dir(), id)
}

fn delete_in(dir: &Path, id: &str) -> io::Result<()> {
    for (path, _) in files(dir).iter().filter(|(_, t)| t.id == id) {
        std::fs::remove_file(path)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_id_is_never_given_twice() {
        for (name, base) in [
            ("Sales: first call!", "sales-first-call-"),
            ("General notes", "general-notes-"),
            ("Интервью", "template-"),
            ("…", "template-"),
        ] {
            let ids = [new_id(name), new_id(name)];
            assert_ne!(ids[0], ids[1]);
            for id in ids {
                assert_eq!(id.strip_prefix(base).map(str::len), Some(6), "{id}");
            }
        }
        let long = new_id(&"word ".repeat(100));
        assert!(long.len() < 50 && !long.contains("--"), "{long}");
    }

    #[test]
    fn a_saved_template_is_read_back() {
        let dir = tempfile::tempdir().unwrap();
        let prompt = "Write an email.\n\n---\n\nname: not the header\n";
        let new = save_in(dir.path(), "", " Follow-up:\n email ", "", prompt).unwrap();
        assert!(new.id.starts_with("follow-up-email-"));
        assert_eq!(new.name, "Follow-up: email");
        assert_eq!(new.prompt, prompt.trim());
        let all = list_with_user_dir(dir.path());
        assert_eq!(all.last(), Some(&new));
        // Another of the same name is another template, and the same id the same.
        save_in(dir.path(), "", "Follow-up: email", "", "Shorter.").unwrap();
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
    fn a_file_made_by_hand_is_changed_and_deleted_too() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("z my sales.md");
        std::fs::write(&file, "---\nid: Sales_Call\nname: Sales\n---\nQualify.").unwrap();
        let own = || {
            let all = list_with_user_dir(dir.path()).into_iter();
            all.filter(|t| !t.builtin).collect::<Vec<_>>()
        };
        save_in(dir.path(), "Sales_Call", "Sales call", "", "Qualify them.").unwrap();
        let [changed] = &own()[..] else {
            panic!("{:?}", own());
        };
        assert_eq!((&*changed.id, &*changed.name), ("Sales_Call", "Sales call"));
        assert!(file.is_file());
        delete_in(dir.path(), "Sales_Call").unwrap();
        assert!(own().is_empty());
        delete_in(dir.path(), "Sales_Call").unwrap();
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
        assert!(!general.builtin && general.customized);
        let sales = all.iter().find(|t| t.id == "sales").unwrap();
        assert_eq!(sales.description, "BANT");
        assert!(!sales.builtin && !sales.customized);
    }
}
