//! Tags on meetings. A tag is a short name stored in `meeting.json` (`tags`),
//! so it lives with the meeting's files, survives an index rebuild and moves
//! with the library. There is no list of tags apart from the meetings: a tag
//! exists while some meeting has it.
//!
//! Tags are compared without regard to case (`Sales` and `sales` are one
//! tag), with Unicode lowercasing: SQLite's `NOCASE` folds only ASCII, which
//! would split Cyrillic or Greek tags.

use std::path::{Path, PathBuf};

use crate::meeting::{MEETING_FILE, Meeting};

/// Longest tag, in characters.
pub const MAX_LEN: usize = 40;

/// Cleans up a tag as typed: trims it, folds runs of white space into one
/// space, drops a leading `#` and control characters, and cuts it to
/// [`MAX_LEN`] characters. `None` when nothing is left.
pub fn normalize(tag: &str) -> Option<String> {
    let cleaned: String = tag
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .filter(|c| !c.is_control())
        .collect();
    let words: Vec<&str> = cleaned.split(' ').filter(|w| !w.is_empty()).collect();
    let joined = words.join(" ");
    let joined = joined.trim_start_matches('#').trim();
    let cut: String = joined.chars().take(MAX_LEN).collect();
    let cut = cut.trim_end();
    (!cut.is_empty()).then(|| cut.to_string())
}

/// What two spellings of one tag have in common: its normalized lowercase
/// form (a tag edited by hand into `meeting.json` may have stray spaces).
pub fn key(tag: &str) -> String {
    normalize(tag).map(|t| t.to_lowercase()).unwrap_or_default()
}

fn sort(tags: &mut [String]) {
    tags.sort_by(|a, b| key(a).cmp(&key(b)).then_with(|| a.cmp(b)));
}

/// Adds `tag` (already normalized) unless the list has it in any case.
/// Returns whether the list changed.
pub fn add(tags: &mut Vec<String>, tag: &str) -> bool {
    let k = key(tag);
    if tags.iter().any(|t| key(t) == k) {
        return false;
    }
    tags.push(tag.to_string());
    sort(tags);
    true
}

/// Removes `tag` in any case. Returns whether the list changed.
pub fn remove(tags: &mut Vec<String>, tag: &str) -> bool {
    let k = key(tag);
    let before = tags.len();
    tags.retain(|t| key(t) != k);
    tags.len() != before
}

/// Renames `from` to `to` (already normalized). A list that has `to` in
/// another spelling gets the new spelling too, so the library keeps one
/// spelling per tag; renaming onto an existing tag merges the two.
/// Returns whether the list changed.
pub fn rename(tags: &mut Vec<String>, from: &str, to: &str) -> bool {
    let (kf, kt) = (key(from), key(to));
    if !tags.iter().any(|t| key(t) == kf || key(t) == kt) {
        return false;
    }
    let before = tags.clone();
    tags.retain(|t| key(t) != kf && key(t) != kt);
    tags.push(to.to_string());
    sort(tags);
    *tags != before
}

/// The spelling a new tag gets: the one the library already uses for it,
/// if any, else the tag as given.
pub fn canonical<'a>(existing: impl IntoIterator<Item = &'a str>, tag: &str) -> String {
    let k = key(tag);
    existing
        .into_iter()
        .find(|t| key(t) == k)
        .map(str::to_string)
        .unwrap_or_else(|| tag.to_string())
}

/// Adds and removes tags (already normalized, in the library's spelling) in
/// one meeting folder, rewriting `meeting.json` only if they change. Returns
/// the meeting as it is now and whether it changed.
pub fn edit(dir: &Path, add: &[String], remove: &[String]) -> std::io::Result<(Meeting, bool)> {
    let mut m = Meeting::load(dir)?;
    let before = m.tags.clone();
    for tag in remove {
        self::remove(&mut m.tags, tag);
    }
    for tag in add {
        self::add(&mut m.tags, tag);
    }
    let changed = m.tags != before;
    if changed {
        m.save(dir)?;
    }
    Ok((m, changed))
}

/// Renames a tag (`to` = `Some`) or removes it (`None`) in each meeting
/// folder, rewriting `meeting.json` where it changes. Returns the folders
/// that changed, for the caller to re-index. A folder that is gone (deleted
/// before the index noticed) is skipped; one that can't be read or written
/// stops the run with that error, and folders before it keep the change.
pub fn retag(dirs: &[PathBuf], from: &str, to: Option<&str>) -> std::io::Result<Vec<PathBuf>> {
    let mut changed = Vec::new();
    for dir in dirs {
        if retag_one(dir, from, to)? {
            changed.push(dir.clone());
        }
    }
    Ok(changed)
}

fn retag_one(dir: &Path, from: &str, to: Option<&str>) -> std::io::Result<bool> {
    if !dir.join(MEETING_FILE).is_file() {
        return Ok(false);
    }
    let mut m = Meeting::load(dir)?;
    let changed = match to {
        Some(to) => rename(&mut m.tags, from, to),
        None => remove(&mut m.tags, from),
    };
    if changed {
        m.save(dir)?;
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meeting::Source;
    use chrono::Utc;

    fn list(tags: &[&str]) -> Vec<String> {
        tags.iter().map(|t| t.to_string()).collect()
    }

    #[test]
    fn normalizes_typed_tags() {
        assert_eq!(normalize("  Sales  "), Some("Sales".into()));
        assert_eq!(normalize("#hiring"), Some("hiring".into()));
        assert_eq!(
            normalize("Q4   planning\tand\nbudget"),
            Some("Q4 planning and budget".into())
        );
        assert_eq!(normalize("  # "), None);
        assert_eq!(normalize("\u{7}"), None);
        // The UI (`lib/tags.ts`) splits and trims on the same white space.
        assert_eq!(normalize("a\u{85}b"), Some("a b".into()));
        assert_eq!(normalize("Sales\u{feff}"), Some("Sales\u{feff}".into()));
        let long = "я".repeat(60);
        assert_eq!(normalize(&long).unwrap().chars().count(), MAX_LEN);
        // A cut that ends on a space leaves no trailing space.
        let spaced = format!("{} b", "a".repeat(MAX_LEN - 1));
        assert_eq!(normalize(&spaced), Some("a".repeat(MAX_LEN - 1)));
    }

    #[test]
    fn compares_without_case_in_any_script() {
        let mut tags = list(&["Продажи"]);
        assert!(!add(&mut tags, "продажи"));
        assert!(add(&mut tags, "Acme"));
        assert!(add(&mut tags, "beta"));
        assert_eq!(tags, list(&["Acme", "beta", "Продажи"]));
        assert!(remove(&mut tags, "ПРОДАЖИ"));
        assert!(!remove(&mut tags, "missing"));
        assert_eq!(tags, list(&["Acme", "beta"]));
    }

    #[test]
    fn renames_and_merges() {
        let mut tags = list(&["Acme", "beta"]);
        assert!(rename(&mut tags, "beta", "Beta"));
        assert_eq!(tags, list(&["Acme", "Beta"]));
        // Onto a tag the list already has: one left.
        assert!(rename(&mut tags, "acme", "beta"));
        assert_eq!(tags, list(&["beta"]));
        // A list with only the target gets its spelling.
        let mut other = list(&["BETA"]);
        assert!(rename(&mut other, "acme", "beta"));
        assert_eq!(other, list(&["beta"]));
        // Neither tag: unchanged.
        let mut none = list(&["x"]);
        assert!(!rename(&mut none, "acme", "beta"));
        // Same spelling: nothing to write.
        let mut same = list(&["beta"]);
        assert!(!rename(&mut same, "beta", "beta"));
    }

    #[test]
    fn reuses_the_library_spelling() {
        let existing = ["Продажи", "Acme"];
        assert_eq!(canonical(existing, "продажи"), "Продажи");
        assert_eq!(canonical(existing, "New"), "New");
    }

    #[test]
    fn edits_one_meeting() {
        let tmp = tempfile::tempdir().unwrap();
        let mut m = Meeting::new("M", Source::Recorded, Utc::now());
        m.tags = list(&["Acme"]);
        m.save(tmp.path()).unwrap();
        let written = || {
            std::fs::metadata(tmp.path().join(MEETING_FILE))
                .unwrap()
                .modified()
                .unwrap()
        };

        let (m, changed) = edit(tmp.path(), &list(&["Q4", "acme"]), &[]).unwrap();
        assert!(changed);
        assert_eq!(m.tags, list(&["Acme", "Q4"]));
        assert_eq!(Meeting::load(tmp.path()).unwrap().tags, m.tags);

        // Nothing to change: the file is left alone.
        let before = written();
        let (_, changed) = edit(tmp.path(), &list(&["q4"]), &list(&["Missing"])).unwrap();
        assert!(!changed);
        assert_eq!(written(), before);

        let (m, changed) = edit(tmp.path(), &[], &list(&["ACME", "q4"])).unwrap();
        assert!(changed);
        assert!(m.tags.is_empty());
    }

    #[test]
    fn retags_meeting_folders() {
        let tmp = tempfile::tempdir().unwrap();
        let mut dirs = Vec::new();
        for (i, tags) in [&["Acme", "Sales"][..], &["sales"], &["Other"]]
            .iter()
            .enumerate()
        {
            let mut m = Meeting::new(format!("M{i}"), Source::Recorded, Utc::now());
            m.tags = list(tags);
            let dir = tmp.path().join(format!("m{i}"));
            std::fs::create_dir_all(&dir).unwrap();
            m.save(&dir).unwrap();
            dirs.push(dir);
        }

        // A folder deleted outside the app is skipped, not an error.
        let mut with_gone = dirs.clone();
        with_gone.insert(1, tmp.path().join("gone"));
        let changed = retag(&with_gone, "SALES", Some("Customers")).unwrap();
        assert_eq!(changed, dirs[..2]);
        assert_eq!(
            Meeting::load(&dirs[0]).unwrap().tags,
            list(&["Acme", "Customers"])
        );
        assert_eq!(Meeting::load(&dirs[1]).unwrap().tags, list(&["Customers"]));

        let changed = retag(&dirs, "customers", None).unwrap();
        assert_eq!(changed, dirs[..2]);
        assert_eq!(Meeting::load(&dirs[0]).unwrap().tags, list(&["Acme"]));
        assert!(Meeting::load(&dirs[1]).unwrap().tags.is_empty());
        assert_eq!(Meeting::load(&dirs[2]).unwrap().tags, list(&["Other"]));
    }
}
