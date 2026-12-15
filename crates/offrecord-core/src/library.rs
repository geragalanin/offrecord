//! Layout of the user's library folder.

use std::path::{Path, PathBuf};

use chrono::{DateTime, Local, Utc};

use crate::fsutil::sanitize_file_name;

/// Hidden folder inside the library where meeting folders are assembled
/// before being moved into place with a single rename.
pub const INCOMING_DIR: &str = ".offrecord-incoming";

/// Maximum characters of the title used in a folder name.
const MAX_TITLE_CHARS: usize = 80;
/// And bytes: Linux allows 255 for the whole name, which 80 Chinese characters
/// and the date exceed.
const MAX_TITLE_BYTES: usize = 200;

/// `<library>/<YYYY>/<YYYY-MM-DD HH.mm> <title>`, using local time.
/// Appends ` (2)`, ` (3)`, ... if the folder already exists.
pub fn meeting_folder_path(library: &Path, started_at: DateTime<Utc>, title: &str) -> PathBuf {
    let local = started_at.with_timezone(&Local);
    let mut title = sanitize_file_name(title, MAX_TITLE_CHARS);
    title.truncate(title.floor_char_boundary(MAX_TITLE_BYTES));
    let year = local.format("%Y").to_string();
    let base = format!("{} {}", local.format("%Y-%m-%d %H.%M"), title.trim_end());
    let parent = library.join(year);
    let mut candidate = parent.join(&base);
    let mut n = 2;
    while candidate.exists() {
        candidate = parent.join(format!("{base} ({n})"));
        n += 1;
    }
    candidate
}

/// Working directory for assembling a meeting folder.
pub fn incoming_dir(library: &Path, id: &str) -> PathBuf {
    library.join(INCOMING_DIR).join(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn folder_names_are_dated_and_unique() {
        let lib = tempfile::tempdir().unwrap();
        let t = Local
            .with_ymd_and_hms(2026, 12, 8, 14, 30, 0)
            .unwrap()
            .with_timezone(&Utc);
        let a = meeting_folder_path(lib.path(), t, "Weekly: sync");
        assert!(
            a.ends_with("2026/2026-12-08 14.30 Weekly sync"),
            "{}",
            a.display()
        );
        std::fs::create_dir_all(&a).unwrap();
        let b = meeting_folder_path(lib.path(), t, "Weekly: sync");
        assert!(b.ends_with("2026/2026-12-08 14.30 Weekly sync (2)"));
        let long = meeting_folder_path(lib.path(), t, &"会議".repeat(60));
        let name = long.file_name().unwrap().to_string_lossy().to_string();
        assert!(name.len() <= 220 && name.ends_with(['会', '議']), "{name}");
    }
}
