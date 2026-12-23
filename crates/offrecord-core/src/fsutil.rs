//! Small filesystem helpers: atomic writes and safe file names.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

/// Numbers temp files, so two threads writing one file never share one.
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Writes `bytes` to `path` atomically: write a temp file in the same
/// directory, fsync it, then rename over the destination. The temp name is
/// unique per write, not only per process: two threads of one process (a UI
/// command and a job, or two MCP calls) sharing it would rename each other's
/// half-written file into place.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_and_rename(path, bytes, false)
}

/// [`write_atomic`] that gives the new file the old one's permissions, so
/// another app's private config stays private. Not for the library: a shared
/// or mounted drive may allow writing but not changing permissions.
pub fn write_atomic_keeping_mode(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_and_rename(path, bytes, true)
}

#[cfg_attr(not(unix), allow(unused_variables))]
fn write_and_rename(path: &Path, bytes: &[u8], keep_mode: bool) -> io::Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no parent"))?;
    fs::create_dir_all(dir)?;
    let file_name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no file name"))?
        .to_string_lossy();
    let n = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp = dir.join(format!(".{file_name}.{}.{n}.tmp", std::process::id()));
    let write = || {
        let mut f = File::create(&tmp)?;
        #[cfg(unix)]
        if keep_mode && let Ok(meta) = fs::metadata(path) {
            f.set_permissions(meta.permissions())?;
        }
        f.write_all(bytes)?;
        // Slow on a Mac, and no unit test could tell.
        #[cfg(not(test))]
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, path)
    };
    write().inspect_err(|_| {
        // Nobody would look for it, and it has what the user may delete later.
        let _ = fs::remove_file(&tmp);
    })
}

/// Waits until a new file is on the disk, for what is deleted once it is
/// there. Some network drives can't do this; the file is complete all the same.
pub(crate) fn flush(path: &Path) {
    // Windows flushes only what is open for writing.
    if let Ok(f) = File::options().write(true).open(path)
        && let Err(e) = f.sync_all()
    {
        tracing::warn!(file = %path.display(), "written, but not flushed: {e}");
    }
}

/// Serializes `value` as pretty JSON and writes it atomically.
pub fn write_json_atomic<T: serde::Serialize>(path: &Path, value: &T) -> io::Result<()> {
    let mut bytes = serde_json::to_vec_pretty(value).map_err(io::Error::other)?;
    bytes.push(b'\n');
    write_atomic(path, &bytes)
}

/// Reads and parses a JSON file.
pub fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> io::Result<T> {
    let bytes = fs::read(path)?;
    serde_json::from_slice(&bytes).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

/// Text with every accented letter as one character. File names on a Mac often
/// have "й" and "ё" as two (a letter and an accent), which look the same and
/// compare as different.
pub fn composed(text: &str) -> String {
    use unicode_normalization::UnicodeNormalization as _;
    text.nfc().collect()
}

/// Turns arbitrary text (a meeting title) into a portable file name component.
///
/// Keeps letters of any script, digits, spaces and a few punctuation marks;
/// replaces characters that are invalid on Windows/macOS; trims and limits length.
pub fn sanitize_file_name(input: &str, max_chars: usize) -> String {
    let mut out = String::with_capacity(input.len());
    let mut last_space = false;
    for ch in input.chars() {
        let mapped = match ch {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => ' ',
            c if c.is_control() => ' ',
            c => c,
        };
        if mapped.is_whitespace() {
            if !last_space && !out.is_empty() {
                out.push(' ');
            }
            last_space = true;
        } else {
            out.push(mapped);
            last_space = false;
        }
    }
    let trimmed: String = out.trim().chars().take(max_chars).collect();
    let trimmed = trimmed.trim_end_matches(['.', ' ']).to_string();
    if trimmed.is_empty() {
        "Untitled".to_string()
    } else {
        trimmed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn threads_writing_one_file_never_leave_it_half_written() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("meeting.json");
        let writers: Vec<_> = (0..16)
            .map(|i| {
                let path = path.clone();
                std::thread::spawn(move || {
                    let value = serde_json::json!({ "writer": i, "pad": "x".repeat(64 * 1024) });
                    for _ in 0..20 {
                        write_json_atomic(&path, &value).unwrap();
                    }
                })
            })
            .collect();
        for w in writers {
            w.join().unwrap();
        }
        let v: serde_json::Value = read_json(&path).unwrap();
        assert!(v["writer"].is_u64());
        let left: Vec<_> = fs::read_dir(dir.path()).unwrap().flatten().collect();
        assert_eq!(left.len(), 1, "no temp files left behind");
    }

    #[test]
    fn sanitize_keeps_unicode_and_strips_invalid() {
        assert_eq!(
            sanitize_file_name("Встреча: план/итоги?", 80),
            "Встреча план итоги"
        );
        assert_eq!(sanitize_file_name("  a\u{0007}b  ", 80), "a b");
        assert_eq!(sanitize_file_name("...", 80), "Untitled");
        assert_eq!(sanitize_file_name("会議 ・ 計画", 80), "会議 ・ 計画");
        assert_eq!(sanitize_file_name("abcdef", 3), "abc");
    }

    #[test]
    fn atomic_write_replaces_content() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("x.json");
        write_atomic(&p, b"one").unwrap();
        write_atomic(&p, b"two").unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"two");
        let leftovers: Vec<_> = fs::read_dir(dir.path()).unwrap().collect();
        assert_eq!(leftovers.len(), 1);
    }

    #[test]
    fn a_failed_write_leaves_nothing_behind() {
        let dir = tempfile::tempdir().unwrap();
        // A folder with something in it can't be replaced by a file.
        let p = dir.path().join("x.json");
        fs::create_dir_all(p.join("y")).unwrap();
        assert!(write_atomic(&p, b"one").is_err());
        let left: Vec<_> = fs::read_dir(dir.path()).unwrap().flatten().collect();
        assert_eq!(left.len(), 1);
        assert!(p.join("y").is_dir());
    }

    #[cfg(unix)]
    #[test]
    fn atomic_write_can_keep_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("private.json");
        fs::write(&p, b"one").unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o600)).unwrap();
        write_atomic_keeping_mode(&p, b"two").unwrap();
        assert_eq!(
            fs::metadata(&p).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
}
