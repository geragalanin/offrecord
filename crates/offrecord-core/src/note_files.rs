//! The notes a meeting has, as files in its folder: several kinds (one per
//! template, and those by the user's own instructions), and of each kind a
//! version per time it was written.
//!
//! One version is the main one, `summary.md` with `notes.json`: what people
//! find in the folder, what agents read first and what names the meeting. It
//! is the newest of the kind the meeting got first. All others are in
//! `notes/`, two files each:
//!
//! ```text
//! notes/2026-12-22 15.12.40 Key takeaways.json   the notes, by whom and from what
//! notes/2026-12-22 15.12.40 Key takeaways.md     the same to read, or to edit
//! ```
//!
//! A version tells about itself, and there is no list of them elsewhere. One in
//! `meeting.json` would be lost as soon as an older Offrecord saves that file
//! (an agent's server that still runs after an update, another computer with
//! the same synced library).
//!
//! Versions are told apart by when they were written ([`ProviderInfo::at`]),
//! which stays the same when one moves between the two places.

use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config::Config;
use crate::fsutil;
use crate::index::SUMMARY_MD;
use crate::meeting::{Meeting, NotesFrom, ProviderInfo, StageStatus};
use crate::notes::{NOTES_JSON, Notes, render_markdown};
use crate::templates::{self, DEFAULT_TEMPLATE, Template};
use crate::time::{self, Timestamp};

/// Folder of the versions that are not the main one.
pub const NOTES_DIR: &str = "notes";
/// What notes by the user's own instructions are called.
pub const CUSTOM_NOTES: &str = "Custom notes";
/// Maximum characters of the kind's name in a file name.
const MAX_NAME_CHARS: usize = 40;

/// Who wrote notes, when and from what.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Written {
    /// Without a `template` for the user's own instructions.
    #[serde(flatten)]
    pub by: ProviderInfo,
    /// What the template was called: it may be deleted since.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template_name: Option<String>,
    /// The user's own words, in notes without a template.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
}

impl Written {
    pub fn from(&self) -> NotesFrom {
        match (&self.by.template, &self.instructions) {
            (Some(id), _) => NotesFrom::Template(id.clone()),
            (None, Some(text)) => NotesFrom::Instructions(text.clone()),
            // A `summary.md` that Offrecord didn't write.
            (None, None) => NotesFrom::Template(DEFAULT_TEMPLATE.into()),
        }
    }

    /// What this kind of notes is called.
    pub fn kind_name(&self) -> String {
        match self.from() {
            NotesFrom::Instructions(_) => CUSTOM_NOTES.into(),
            NotesFrom::Template(id) => templates::get(&id)
                .map(|t| t.name)
                .or_else(|| self.template_name.clone())
                .unwrap_or(id),
        }
    }
}

/// One version of a meeting's notes.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Version {
    #[serde(flatten)]
    pub written: Written,
    /// As in its file, with what the user changed there.
    pub markdown: String,
    /// It is `summary.md`.
    pub main: bool,
    #[serde(skip)]
    notes: Notes,
    /// Its name in `notes/`, without the extension.
    #[serde(skip)]
    stem: Option<String>,
}

impl Version {
    /// The Markdown file, in the meeting's folder `dir`.
    pub fn path(&self, dir: &Path) -> PathBuf {
        match &self.stem {
            Some(stem) => dir.join(NOTES_DIR).join(format!("{stem}.md")),
            None => dir.join(SUMMARY_MD),
        }
    }

    fn at(&self) -> Timestamp {
        self.written.by.at
    }

    fn is_same_kind(&self, other: &Self) -> bool {
        self.written.from().is_same_kind(&other.written.from())
    }

    fn is_custom(&self) -> bool {
        matches!(self.written.from(), NotesFrom::Instructions(_))
    }
}

/// `notes.json` and the JSON files in `notes/`.
#[derive(Serialize, Deserialize)]
struct NotesFile {
    #[serde(flatten)]
    notes: Notes,
    /// Missing in a `notes.json` from before there were versions, or by an
    /// older Offrecord: `meeting.json` tells then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    written: Option<Written>,
}

/// The version in `summary.md`.
fn main_version(dir: &Path, m: &Meeting) -> Option<Version> {
    let path = dir.join(SUMMARY_MD);
    let markdown = read_text(&path)?;
    let (notes, written) = match fsutil::read_json::<NotesFile>(&dir.join(NOTES_JSON)) {
        Ok(file) => (file.notes, file.written),
        Err(_) => (Notes::default(), None),
    };
    let known = || {
        m.summary.clone().map(|by| Written {
            by,
            template_name: None,
            instructions: None,
        })
    };
    // Neither knows about it: somebody put the file there.
    let found = || Written {
        by: ProviderInfo {
            provider: String::new(),
            model: String::new(),
            at: std::fs::metadata(&path)
                .and_then(|f| f.modified())
                .ok()
                .and_then(|t| Timestamp::try_from(t).ok())
                .unwrap_or(m.started_at),
            template: None,
            failed: Vec::new(),
        },
        template_name: None,
        instructions: None,
    };
    Some(Version {
        written: written.or_else(known).unwrap_or_else(found),
        markdown,
        main: true,
        notes,
        stem: None,
    })
}

/// What a Markdown file says, if anything.
fn read_text(path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    (!text.trim().is_empty()).then_some(text)
}

/// The versions in `notes/`, by file name.
fn stored(dir: &Path) -> Vec<Version> {
    let folder = dir.join(NOTES_DIR);
    let Ok(entries) = std::fs::read_dir(&folder) else {
        return Vec::new();
    };
    let mut stems: Vec<String> = entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            // A dot starts the names of files that a system or a sync tool adds.
            let stem = name.strip_suffix(".json").filter(|s| !s.starts_with('.'))?;
            Some(stem.to_string())
        })
        .collect();
    stems.sort();
    stems
        .into_iter()
        .filter_map(|stem| {
            let path = folder.join(format!("{stem}.json"));
            let file: NotesFile = fsutil::read_json(&path)
                .inspect_err(|e| tracing::warn!(file = %path.display(), "skipping notes: {e}"))
                .ok()?;
            let markdown = read_text(&folder.join(format!("{stem}.md")))
                .unwrap_or_else(|| render_markdown(&file.notes));
            Some(Version {
                written: file.written?,
                markdown,
                main: false,
                notes: file.notes,
                stem: Some(stem),
            })
        })
        .collect()
}

/// Every version of every kind, the oldest first.
pub fn versions(dir: &Path, m: &Meeting) -> Vec<Version> {
    let mut out: Vec<Version> = main_version(dir, m).into_iter().collect();
    for v in stored(dir) {
        // A version can be in both places after a crash between two files, and
        // a sync tool may leave copies.
        if !out.iter().any(|known| known.at() == v.at()) {
            out.push(v);
        }
    }
    out.sort_by_key(Version::at);
    out
}

/// The notes to read: the main ones, then the newest of each other kind.
pub fn current(dir: &Path, m: &Meeting) -> Vec<Version> {
    let (mut out, rest): (Vec<_>, Vec<_>) = versions(dir, m).into_iter().partition(|v| v.main);
    for v in rest.into_iter().rev() {
        if !out.iter().any(|known| known.is_same_kind(&v)) {
            out.push(v);
        }
    }
    out
}

/// How the meeting stands with its notes, `current` ones. Another kind that
/// failed next to the main notes is no trouble with the meeting: its page tells
/// about it where that kind is.
pub fn status(m: &Meeting, current: &[Version]) -> StageStatus {
    let status = m.stages.summarize.status;
    let main = current.first().filter(|v| v.main);
    match (&m.stages.summarize_from, main) {
        (Some(failed), Some(main))
            if status == StageStatus::Failed && !failed.is_same_kind(&main.written.from()) =>
        {
            StageStatus::Done
        }
        _ => status,
    }
}

/// What to write notes from when nobody said, as after a new transcript: the
/// template of the meeting's main notes, so that they stay of their kind, or
/// else the one in Settings.
pub fn usual(dir: &Path, m: &Meeting, cfg: &Config) -> NotesFrom {
    let main = main_version(dir, m).map(|v| v.written.from());
    let of_main = main.and_then(|from| match from {
        NotesFrom::Template(id) => Some(id),
        NotesFrom::Instructions(_) => None,
    });
    let id = of_main
        .into_iter()
        .chain([cfg.summary.template.clone()])
        // Either may have been deleted since.
        .find(|id| templates::get(id).is_some())
        .unwrap_or_else(|| DEFAULT_TEMPLATE.into());
    NotesFrom::Template(id)
}

/// What to write the main notes again from.
pub fn again(dir: &Path, m: &Meeting, cfg: &Config) -> NotesFrom {
    match main_version(dir, m).map(|v| v.written.from()) {
        Some(from @ NotesFrom::Instructions(_)) => from,
        _ => usual(dir, m, cfg),
    }
}

/// Saves notes that were just written as the newest version of their kind; the
/// earlier ones stay. Only the main notes name the meeting: with several kinds
/// its title would change with each. To be called in [`Meeting::update`],
/// which keeps others away from these files meanwhile.
pub fn add(dir: &Path, m: &mut Meeting, notes: &Notes, written: Written) -> io::Result<()> {
    let old = main_version(dir, m);
    let mut new = Version {
        written,
        markdown: render_markdown(notes),
        main: false,
        notes: notes.clone(),
        stem: None,
    };
    // Own instructions can ask for anything, such as an email. Their notes are
    // the meeting's only as long as there are no others.
    new.main = old
        .as_ref()
        .is_none_or(|old| old.is_same_kind(&new) || old.is_custom());
    if !new.main {
        return store(dir, &new);
    }
    if let Some(old) = old {
        store(dir, &old)?;
    }
    make_main(dir, m, &new)?;
    let title = notes.title.trim();
    if !m.title_is_custom && !title.is_empty() {
        m.title = title.to_string();
    }
    Ok(())
}

/// Deletes one version for good. After the main one, another takes its place:
/// an earlier version of the same kind, or else the newest of the others.
/// Returns whether there was such a version.
pub fn delete(dir: &Path, at: Timestamp) -> io::Result<bool> {
    let (_, deleted) = Meeting::update(dir, |m| delete_from(dir, m, at))?;
    deleted
}

fn delete_from(dir: &Path, m: &mut Meeting, at: Timestamp) -> io::Result<bool> {
    let mut rest = versions(dir, m);
    let Some(i) = rest.iter().position(|v| v.at() == at) else {
        return Ok(false);
    };
    let version = rest.remove(i);
    if version.main {
        let next = rest
            .iter()
            .max_by_key(|v| (v.is_same_kind(&version), !v.is_custom(), v.at()));
        match next {
            Some(next) => {
                make_main(dir, m, next)?;
                remove_stored(dir, next.at(), None)?;
            }
            None => {
                remove_file(&dir.join(SUMMARY_MD))?;
                remove_file(&dir.join(NOTES_JSON))?;
                m.summary = None;
            }
        }
    }
    remove_stored(dir, at, None)?;
    // Nothing writes them again by itself: the user wants none. Unless some
    // are being written right now.
    if rest.is_empty() && m.stages.summarize.status != StageStatus::Running {
        m.stages.summarize.set(StageStatus::Skipped, None);
        m.stages.summarize_from = None;
    }
    Ok(true)
}

/// Makes the notes by these instructions the first ones of `template`, which
/// the user made of them. Returns how many versions it now has.
pub fn move_to_template(dir: &Path, instructions: &str, template: &Template) -> io::Result<usize> {
    let words = NotesFrom::Instructions(instructions.into());
    let (_, moved) = Meeting::update(dir, |m| {
        // Notes by them that failed are of the new kind now, too.
        let stages = &mut m.stages;
        if stages.summarize.status != StageStatus::Running
            && stages.summarize_from.as_ref() == Some(&words)
        {
            stages.summarize_from = Some(NotesFrom::Template(template.id.clone()));
        }
        let mut moved = 0;
        for mut v in versions(dir, m) {
            if v.written.from() != words {
                continue;
            }
            v.written.by.template = Some(template.id.clone());
            v.written.template_name = Some(template.name.clone());
            v.written.instructions = None;
            if v.main {
                make_main(dir, m, &v)?;
            } else {
                // Its file is named after its kind.
                let stem = free_stem(&dir.join(NOTES_DIR), &v);
                write_stored(dir, &stem, &v)?;
                remove_stored(dir, v.at(), Some(&stem))?;
            }
            moved += 1;
        }
        io::Result::Ok(moved)
    })?;
    moved
}

/// Writes a version as `summary.md` and `notes.json`.
fn make_main(dir: &Path, m: &mut Meeting, v: &Version) -> io::Result<()> {
    fsutil::write_json_atomic(&dir.join(NOTES_JSON), &file_of(v))?;
    fsutil::write_atomic(&dir.join(SUMMARY_MD), v.markdown.as_bytes())?;
    m.summary = Some(v.written.by.clone());
    Ok(())
}

/// Writes a version into `notes/`. A copy and not a move, so that a crash in
/// between leaves the version twice (see [`versions`]) and never nowhere.
fn store(dir: &Path, v: &Version) -> io::Result<()> {
    let there = stored(dir).into_iter().find(|s| s.at() == v.at());
    let stem = there
        .and_then(|s| s.stem)
        .unwrap_or_else(|| free_stem(&dir.join(NOTES_DIR), v));
    write_stored(dir, &stem, v)
}

fn write_stored(dir: &Path, stem: &str, v: &Version) -> io::Result<()> {
    let folder = dir.join(NOTES_DIR);
    // The JSON last: without it there is no version.
    fsutil::write_atomic(&folder.join(format!("{stem}.md")), v.markdown.as_bytes())?;
    fsutil::write_json_atomic(&folder.join(format!("{stem}.json")), &file_of(v))
}

fn file_of(v: &Version) -> NotesFile {
    NotesFile {
        notes: v.notes.clone(),
        written: Some(v.written.clone()),
    }
}

/// `2026-12-22 15.12.40 Key takeaways`, in local time like the meeting's own
/// folder, with ` (2)` and so on when the name is taken.
fn free_stem(folder: &Path, v: &Version) -> String {
    let at = time::local(v.at()).strftime("%Y-%m-%d %H.%M.%S");
    let name = fsutil::sanitize_file_name(&v.written.kind_name(), MAX_NAME_CHARS);
    let base = format!("{at} {name}");
    let is_taken = |stem: &str| {
        ["json", "md"]
            .iter()
            .any(|ext| folder.join(format!("{stem}.{ext}")).exists())
    };
    let mut stem = base.clone();
    let mut n = 2;
    while is_taken(&stem) {
        stem = format!("{base} ({n})");
        n += 1;
    }
    stem
}

/// Removes a version from `notes/`, all copies of it but the one to `keep`, and
/// the folder once it is empty.
fn remove_stored(dir: &Path, at: Timestamp, keep: Option<&str>) -> io::Result<()> {
    let folder = dir.join(NOTES_DIR);
    for stem in stored(dir)
        .into_iter()
        .filter(|v| v.at() == at)
        .filter_map(|v| v.stem)
        .filter(|stem| keep != Some(stem))
    {
        // The JSON last here too: until it is gone, trying again finds the rest.
        remove_file(&folder.join(format!("{stem}.md")))?;
        remove_file(&folder.join(format!("{stem}.json")))?;
    }
    let _ = std::fs::remove_dir(&folder);
    Ok(())
}

fn remove_file(path: &Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meeting::Source;

    /// No built-in has this id, so its name comes from the notes.
    const SALES: &str = "test-sales-call";
    const HIRING: &str = "test-interview";

    fn at(minute: i64) -> Timestamp {
        Timestamp::from_second(1_798_000_000 + minute * 60).unwrap()
    }

    fn notes(title: &str) -> Notes {
        Notes {
            title: title.into(),
            overview: format!("About {title}."),
            ..Notes::default()
        }
    }

    fn by(minute: i64, template: Option<&str>) -> ProviderInfo {
        ProviderInfo {
            provider: "anthropic".into(),
            model: "m".into(),
            at: at(minute),
            template: template.map(String::from),
            failed: vec![],
        }
    }

    fn from_template(minute: i64, id: &str) -> Written {
        Written {
            by: by(minute, Some(id)),
            template_name: Some(id.trim_start_matches("test-").replace('-', " ")),
            instructions: None,
        }
    }

    fn from_words(minute: i64, text: &str) -> Written {
        Written {
            by: by(minute, None),
            template_name: None,
            instructions: Some(text.into()),
        }
    }

    fn meeting() -> (tempfile::TempDir, std::path::PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("2026/Call");
        std::fs::create_dir_all(&dir).unwrap();
        Meeting::new("Google Meet call", Source::Recorded, at(0))
            .save(&dir)
            .unwrap();
        (tmp, dir)
    }

    fn write(dir: &Path, title: &str, written: Written) {
        let (_, saved) = Meeting::update(dir, |m| add(dir, m, &notes(title), written)).unwrap();
        saved.unwrap();
    }

    fn titles(versions: &[Version]) -> Vec<&str> {
        let title = |v: &'_ Version| v.markdown.lines().next().map(str::len).unwrap_or(0);
        versions
            .iter()
            .map(|v| v.markdown[..title(v)].trim_start_matches("# "))
            .collect()
    }

    fn all(dir: &Path) -> Vec<Version> {
        versions(dir, &Meeting::load(dir).unwrap())
    }

    fn summary(dir: &Path) -> String {
        std::fs::read_to_string(dir.join(SUMMARY_MD)).unwrap()
    }

    fn files(dir: &Path) -> Vec<String> {
        let Ok(entries) = std::fs::read_dir(dir.join(NOTES_DIR)) else {
            return vec![];
        };
        let mut names: Vec<String> = entries
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn writing_again_keeps_the_earlier_version_with_its_edits() {
        let (_tmp, dir) = meeting();
        write(&dir, "First", from_template(1, SALES));
        assert!(!dir.join(NOTES_DIR).exists(), "one version is one file");
        let edited = summary(&dir) + "\nMy own line.\n";
        std::fs::write(dir.join(SUMMARY_MD), &edited).unwrap();

        write(&dir, "Second", from_template(2, SALES));
        let found = all(&dir);
        assert_eq!(titles(&found), ["First", "Second"]);
        assert_eq!(found[0].markdown, edited);
        assert_eq!([found[0].main, found[1].main], [false, true]);
        assert!(summary(&dir).starts_with("# Second\n"));
        let m = Meeting::load(&dir).unwrap();
        assert_eq!(m.summary.unwrap().at, at(2));
        assert_eq!(m.title, "Second");

        // A file for people and one for programs, named by when and what.
        let day = time::local(at(1)).strftime("%Y-%m-%d %H.%M.%S");
        let name = format!("{day} sales call");
        assert_eq!(files(&dir), [format!("{name}.json"), format!("{name}.md")]);
        assert!(found.iter().all(|v| v.path(&dir).is_file()));
    }

    #[test]
    fn another_kind_leaves_the_main_notes_and_the_title_alone() {
        let (_tmp, dir) = meeting();
        write(&dir, "Release planning", from_template(1, SALES));
        let before = summary(&dir);
        write(&dir, "Hiring", from_template(2, HIRING));
        write(&dir, "An email", from_words(3, "Write an email."));
        assert_eq!(summary(&dir), before);
        let m = Meeting::load(&dir).unwrap();
        assert_eq!(m.title, "Release planning");
        assert_eq!(m.summary.as_ref().unwrap().template.as_deref(), Some(SALES));

        // Of each kind the newest, and the main one first.
        write(&dir, "Hiring again", from_template(4, HIRING));
        let m = Meeting::load(&dir).unwrap();
        let now = current(&dir, &m);
        assert_eq!(
            titles(&now),
            ["Release planning", "Hiring again", "An email"]
        );
        let names: Vec<String> = now.iter().map(|v| v.written.kind_name()).collect();
        assert_eq!(names, ["sales call", "interview", CUSTOM_NOTES]);
        assert_eq!(all(&dir).len(), 4);
    }

    #[test]
    fn a_title_the_user_gave_stays() {
        let (_tmp, dir) = meeting();
        Meeting::update(&dir, |m| {
            m.title = "Mine".into();
            m.title_is_custom = true;
        })
        .unwrap();
        write(&dir, "First", from_template(1, SALES));
        assert_eq!(Meeting::load(&dir).unwrap().title, "Mine");
    }

    #[test]
    fn own_instructions_stand_in_until_there_are_other_notes() {
        let (_tmp, dir) = meeting();
        write(&dir, "An email", from_words(1, "Write an email."));
        assert!(summary(&dir).starts_with("# An email\n"));
        // Other words are a new version, not another kind.
        write(&dir, "A post", from_words(2, "Write a post."));
        assert!(summary(&dir).starts_with("# A post\n"));

        write(&dir, "Release planning", from_template(3, SALES));
        assert!(summary(&dir).starts_with("# Release planning\n"));
        write(&dir, "A poem", from_words(4, "Write a poem."));
        assert!(summary(&dir).starts_with("# Release planning\n"));
        let found = all(&dir);
        let words: Vec<_> = found
            .iter()
            .filter_map(|v| v.written.instructions.as_deref())
            .collect();
        assert_eq!(words, ["Write an email.", "Write a post.", "Write a poem."]);
    }

    #[test]
    fn notes_from_before_versions_are_the_first_one() {
        let (_tmp, dir) = meeting();
        // As Offrecord 0.1.1 left them.
        std::fs::write(dir.join(SUMMARY_MD), "# Old\n\nText.\n").unwrap();
        std::fs::write(
            dir.join(NOTES_JSON),
            r#"{"title":"Old","overview":"Text.","notes_markdown":"","action_items":[]}"#,
        )
        .unwrap();
        Meeting::update(&dir, |m| m.summary = Some(by(1, Some(SALES)))).unwrap();
        let found = all(&dir);
        assert_eq!(found.len(), 1);
        assert_eq!(
            found[0].written.from(),
            NotesFrom::Template(SALES.to_string())
        );

        write(&dir, "New", from_template(2, SALES));
        let found = all(&dir);
        assert_eq!(titles(&found), ["Old", "New"]);
        assert_eq!(found[0].written.by, by(1, Some(SALES)));
        assert_eq!(found[0].notes.overview, "Text.");
    }

    #[test]
    fn a_file_that_somebody_put_there_is_kept_too() {
        let (_tmp, dir) = meeting();
        std::fs::write(dir.join(SUMMARY_MD), "What I wrote down.\n").unwrap();
        let found = all(&dir);
        assert_eq!(
            found[0].written.from(),
            NotesFrom::Template(DEFAULT_TEMPLATE.into())
        );
        write(&dir, "New", from_template(9_999_999, DEFAULT_TEMPLATE));
        assert_eq!(all(&dir)[0].markdown, "What I wrote down.\n");
        // Nothing in it is no notes.
        let (_tmp, dir) = meeting();
        std::fs::write(dir.join(SUMMARY_MD), " \n").unwrap();
        assert!(all(&dir).is_empty());
    }

    #[test]
    fn deleting_the_main_notes_brings_up_the_next() {
        let (_tmp, dir) = meeting();
        write(&dir, "Sales 1", from_template(1, SALES));
        write(&dir, "Sales 2", from_template(2, SALES));
        write(&dir, "Hiring", from_template(3, HIRING));
        write(&dir, "An email", from_words(4, "Write an email."));

        // Not the newest, but of the same kind.
        assert!(delete(&dir, at(2)).unwrap());
        assert!(summary(&dir).starts_with("# Sales 1\n"));
        assert_eq!(titles(&all(&dir)), ["Sales 1", "Hiring", "An email"]);
        assert_eq!(files(&dir).len(), 4, "it left notes/");
        // Then a template's before an email.
        assert!(delete(&dir, at(1)).unwrap());
        assert!(summary(&dir).starts_with("# Hiring\n"));
        let m = Meeting::load(&dir).unwrap();
        assert_eq!(m.summary.unwrap().template.as_deref(), Some(HIRING));
        // One that is not the main one.
        assert!(delete(&dir, at(4)).unwrap());
        assert!(summary(&dir).starts_with("# Hiring\n"));
        assert!(!dir.join(NOTES_DIR).exists());
        assert!(!delete(&dir, at(4)).unwrap(), "it is gone already");
        assert_eq!(
            Meeting::load(&dir).unwrap().stages.summarize.status,
            StageStatus::Pending
        );

        assert!(delete(&dir, at(3)).unwrap());
        assert!(all(&dir).is_empty());
        for file in [SUMMARY_MD, NOTES_JSON] {
            assert!(!dir.join(file).exists(), "{file}");
        }
        let m = Meeting::load(&dir).unwrap();
        assert_eq!(m.summary, None);
        // The user wants none, so nothing writes them by itself.
        assert_eq!(m.stages.summarize.status, StageStatus::Skipped);
        assert_eq!(m.title, "Sales 2", "the title stays");
    }

    #[test]
    fn deleting_during_a_run_leaves_the_run_alone() {
        let (_tmp, dir) = meeting();
        write(&dir, "First", from_template(1, SALES));
        let from = NotesFrom::Template(HIRING.into());
        Meeting::update(&dir, |m| {
            m.stages.summarize.set(StageStatus::Running, None);
            m.stages.summarize_from = Some(from.clone());
        })
        .unwrap();
        delete(&dir, at(1)).unwrap();
        let m = Meeting::load(&dir).unwrap();
        assert_eq!(m.stages.summarize.status, StageStatus::Running);
        assert_eq!(m.stages.summarize_from, Some(from));
    }

    #[test]
    fn a_version_in_both_places_counts_once() {
        let (_tmp, dir) = meeting();
        write(&dir, "First", from_template(1, SALES));
        // The app ended after the copy, before the new notes were saved.
        let main = all(&dir).remove(0);
        store(&dir, &main).unwrap();
        assert_eq!(files(&dir).len(), 2);
        let found = all(&dir);
        assert_eq!(found.len(), 1);
        assert!(found[0].main);
        // A sync tool's copy.
        let name = files(&dir).remove(0);
        let copy = name.replace(".json", " (conflicted copy).json");
        let folder = dir.join(NOTES_DIR);
        std::fs::copy(folder.join(&name), folder.join(copy)).unwrap();
        assert_eq!(all(&dir).len(), 1);

        write(&dir, "Second", from_template(2, SALES));
        assert_eq!(titles(&all(&dir)), ["First", "Second"]);
        delete(&dir, at(1)).unwrap();
        assert_eq!(files(&dir), [""; 0], "every copy is gone");
        assert_eq!(titles(&all(&dir)), ["Second"]);
    }

    #[test]
    fn what_is_not_a_version_is_skipped() {
        let (_tmp, dir) = meeting();
        write(&dir, "First", from_template(1, SALES));
        write(&dir, "Second", from_template(2, SALES));
        let folder = dir.join(NOTES_DIR);
        for (name, text) in [
            ("._x.json", "\0"),
            ("broken.json", "{"),
            ("other.json", r#"{"title":"No idea by whom"}"#),
            ("mine.md", "Text."),
        ] {
            std::fs::write(folder.join(name), text).unwrap();
        }
        assert_eq!(titles(&all(&dir)), ["First", "Second"]);
        // Without the Markdown, the JSON has all it needs.
        let md = files(&dir)
            .into_iter()
            .find(|f| f.ends_with("sales call.md"))
            .unwrap();
        std::fs::remove_file(folder.join(md)).unwrap();
        assert_eq!(all(&dir)[0].markdown, "# First\n\nAbout First.\n");
        // The folder is the user's too: it stays with what they put there.
        delete(&dir, at(1)).unwrap();
        assert!(folder.join("mine.md").is_file());
    }

    #[test]
    fn versions_of_the_same_second_get_names_of_their_own() {
        let (_tmp, dir) = meeting();
        write(&dir, "Sales", from_template(0, SALES));
        for (i, title) in ["One", "Two"].into_iter().enumerate() {
            let mut written = from_template(1, HIRING);
            written.by.at = at(1) + time::SignedDuration::from_millis(i as i64);
            write(&dir, title, written);
        }
        assert_eq!(files(&dir).len(), 4);
        assert_eq!(titles(&all(&dir)), ["Sales", "One", "Two"]);
    }

    #[test]
    fn instructions_saved_as_a_template_take_their_notes_along() {
        let (_tmp, dir) = meeting();
        write(&dir, "Email 1", from_words(1, "Write an email."));
        write(&dir, "Email 2", from_words(2, "Write an email."));
        write(&dir, "A post", from_words(3, "Write a post."));
        let template = Template {
            id: "test-email".into(),
            name: "Follow-up".into(),
            description: String::new(),
            prompt: "Write an email.".into(),
            builtin: false,
        };
        Meeting::update(&dir, |m| {
            m.stages.summarize.set(StageStatus::Failed, None);
            m.stages.summarize_from = Some(NotesFrom::Instructions("Write an email.".into()));
        })
        .unwrap();
        assert_eq!(
            move_to_template(&dir, "Write an email.", &template).unwrap(),
            2
        );
        let failed = Meeting::load(&dir).unwrap().stages.summarize_from;
        assert_eq!(failed, Some(NotesFrom::Template("test-email".into())));
        let of = |v: &Version| v.written.from();
        let found = all(&dir);
        assert_eq!(titles(&found), ["Email 1", "Email 2", "A post"]);
        assert_eq!(of(&found[0]), NotesFrom::Template("test-email".into()));
        assert_eq!(of(&found[1]), NotesFrom::Template("test-email".into()));
        assert_eq!(
            of(&found[2]),
            NotesFrom::Instructions("Write a post.".into())
        );
        assert!(found[2].main, "it was, and is");
        // Named after what they are now, and nothing left of the old names.
        assert_eq!(files(&dir).len(), 4);
        assert!(files(&dir).iter().all(|f| f.contains(" Follow-up.")));
    }

    #[test]
    fn automatic_notes_stay_of_the_kind_the_meeting_has() {
        let (_tmp, dir) = meeting();
        let mut cfg = Config::default();
        cfg.summary.template = "key-takeaways".into();
        let kinds = |cfg: &Config| {
            let m = Meeting::load(&dir).unwrap();
            (usual(&dir, &m, cfg), again(&dir, &m, cfg))
        };
        let template = |id: &str| NotesFrom::Template(id.into());
        assert_eq!(kinds(&cfg).0, template("key-takeaways"));
        // Written once for this meeting: not what comes by itself.
        write(&dir, "An email", from_words(1, "Write an email."));
        let words = NotesFrom::Instructions("Write an email.".into());
        assert_eq!(kinds(&cfg), (template("key-takeaways"), words));

        write(&dir, "To do", from_template(2, "action-items"));
        let both = (template("action-items"), template("action-items"));
        assert_eq!(kinds(&cfg), both);
        // A template that was deleted can't be used again, here or in Settings.
        delete(&dir, at(2)).unwrap();
        delete(&dir, at(1)).unwrap();
        write(&dir, "Sales", from_template(3, SALES));
        let both = (template("key-takeaways"), template("key-takeaways"));
        assert_eq!(kinds(&cfg), both);
        cfg.summary.template = HIRING.into();
        assert_eq!(kinds(&cfg).0, template(DEFAULT_TEMPLATE));
    }
}
