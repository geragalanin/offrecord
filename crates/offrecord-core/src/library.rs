//! Layout of the user's library folder.

use std::path::{Path, PathBuf};

use crate::fsutil::sanitize_file_name;
use crate::time::{self, Timestamp, ZonedDateTime};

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
pub fn meeting_folder_path(library: &Path, started_at: Timestamp, title: &str) -> PathBuf {
    let (year, base) = folder_name(&time::local(started_at), title);
    let parent = library.join(year);
    let mut candidate = parent.join(&base);
    let mut n = 2;
    while candidate.exists() {
        candidate = parent.join(format!("{base} ({n})"));
        n += 1;
    }
    candidate
}

/// The year folder and the folder name of a meeting that started at `at`,
/// in `at`'s time zone.
fn folder_name(at: &ZonedDateTime, title: &str) -> (String, String) {
    let mut title = sanitize_file_name(title, MAX_TITLE_CHARS);
    title.truncate(title.floor_char_boundary(MAX_TITLE_BYTES));
    let year = at.strftime("%Y").to_string();
    let base = format!("{} {}", at.strftime("%Y-%m-%d %H.%M"), title.trim_end());
    (year, base)
}

/// Working directory for assembling a meeting folder.
pub fn incoming_dir(library: &Path, id: &str) -> PathBuf {
    library.join(INCOMING_DIR).join(id)
}

#[cfg(test)]
mod tests {
    use jiff::civil::date;

    use super::*;
    use crate::time::TimeZone;

    #[test]
    fn folder_names_are_dated_and_unique() {
        let lib = tempfile::tempdir().unwrap();
        let t = date(2026, 12, 8)
            .at(14, 30, 0, 0)
            .to_zoned_datetime(TimeZone::system())
            .unwrap()
            .timestamp();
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

    #[test]
    fn folder_names_follow_the_local_clock() {
        // New York, in a POSIX zone that needs no time zone database.
        let tz = TimeZone::posix("EST5EDT,M3.2.0,M11.1.0").unwrap();
        let name = |utc: &str| {
            let at: Timestamp = utc.parse().unwrap();
            folder_name(&at.to_zoned_datetime(tz.clone()), "Sync")
        };
        let named = |year: &str, base: &str| (year.to_string(), base.to_string());
        // Still last year here.
        assert_eq!(
            name("2027-01-01T04:59:59.999Z"),
            named("2026", "2026-12-31 23.59 Sync")
        );
        assert_eq!(
            name("2027-01-01T05:00Z"),
            named("2027", "2027-01-01 00.00 Sync")
        );
        // The clocks go forward at 02:00 on March 8, 2026 ...
        assert_eq!(
            name("2026-03-08T06:59Z"),
            named("2026", "2026-03-08 01.59 Sync")
        );
        assert_eq!(
            name("2026-03-08T07:00Z"),
            named("2026", "2026-03-08 03.00 Sync")
        );
        // ... and back at 02:00 on November 1: 01:30 comes twice.
        assert_eq!(
            name("2026-11-01T05:30Z"),
            named("2026", "2026-11-01 01.30 Sync")
        );
        assert_eq!(
            name("2026-11-01T06:30Z"),
            named("2026", "2026-11-01 01.30 Sync")
        );
    }
}
