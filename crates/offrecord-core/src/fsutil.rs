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
        sync_all(&f)?;
        drop(f);
        fs::rename(&tmp, path)
    };
    write().inspect_err(|_| {
        // Nobody would look for it, and it has what the user may delete later.
        let _ = fs::remove_file(&tmp);
    })
}

/// Writes a file where the user chose to have it, and tells when that failed.
/// Not [`write_atomic`]: the choice gives access to this file alone, not to a
/// temp file beside it, and a file that is there keeps what the system knows
/// about it.
pub fn write_chosen(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = File::create(path)?;
    file.write_all(bytes)?;
    sync_if_possible(&file, path)
}

/// [`sync_all`] for a disk that may not be able to: that alone is no reason to
/// refuse the file. A disk that tried and failed is.
fn sync_if_possible(file: &File, path: &Path) -> io::Result<()> {
    match sync_all(file) {
        Err(e) if is_unsupported(&e) => {
            tracing::warn!(file = %path.display(), "not flushed: {e}");
            Ok(())
        }
        other => other,
    }
}

/// [`File::sync_all`] that also works on disks where macOS can't do it.
pub(crate) fn sync_all(file: &File) -> io::Result<()> {
    or_plain_fsync(file, file.sync_all())
}

/// [`File::sync_data`] that also works on disks where macOS can't do it.
pub(crate) fn sync_data(file: &File) -> io::Result<()> {
    or_plain_fsync(file, file.sync_data())
}

/// On a Mac the standard library asks for more than `fsync`: that the drive
/// empties its own cache too (`F_FULLFSYNC`). Network disks may not know that
/// request, and then a plain `fsync` is the most there is. It has to be made:
/// WebDAV uploads the file only then, and tells just once that it failed. For
/// the same reason any other error stays: a second try could hide it.
#[cfg(target_os = "macos")]
fn or_plain_fsync(file: &File, full: io::Result<()>) -> io::Result<()> {
    match full {
        Err(e) if is_unsupported(&e) => {
            rustix::io::retry_on_intr(|| rustix::fs::fsync(file))?;
            Ok(())
        }
        other => other,
    }
}

#[cfg(not(target_os = "macos"))]
fn or_plain_fsync(_: &File, full: io::Result<()>) -> io::Result<()> {
    full
}

/// Whether the disk doesn't know a request, rather than failed at it.
fn is_unsupported(e: &io::Error) -> bool {
    #[cfg(target_os = "macos")]
    if let Some(e) = rustix::io::Errno::from_io_error(e) {
        use rustix::io::Errno;
        // WebDAV answers NOTTY.
        return [Errno::NOTTY, Errno::NOTSUP, Errno::OPNOTSUPP, Errno::INVAL].contains(&e);
    }
    // ERROR_INVALID_FUNCTION and ERROR_NOT_SUPPORTED.
    #[cfg(windows)]
    if matches!(e.raw_os_error(), Some(1 | 50)) {
        return true;
    }
    matches!(
        e.kind(),
        io::ErrorKind::Unsupported | io::ErrorKind::InvalidInput
    )
}

/// Waits until a new file is on the disk, for what is deleted once it is
/// there. A full or failing disk may say so only now.
pub(crate) fn settle(path: &Path) -> io::Result<()> {
    // Windows flushes only what is open for writing, and a copy of a
    // write-protected file can't be opened for that.
    match File::options().write(true).open(path) {
        Ok(file) => sync_if_possible(&file, path),
        Err(e) => {
            tracing::warn!(file = %path.display(), "not flushed: {e}");
            Ok(())
        }
    }
}

/// Copies a file and checks that all of it arrived, for what is deleted once
/// it is there. See [`check_saved`] for why [`fs::copy`] doesn't tell.
pub(crate) fn copy_whole(from: &Path, to: &Path) -> io::Result<()> {
    let bytes = fs::copy(from, to)?;
    settle(to)?;
    if fs::metadata(to)?.len() != bytes {
        return Err(not_whole(to));
    }
    Ok(())
}

/// Checks that a file ffmpeg made is on the disk, before what it was made
/// from is deleted.
pub(crate) fn check_saved(path: &Path) -> io::Result<()> {
    settle(path)?;
    check_not_empty(path)
}

/// Whether a file that ffmpeg made arrived. WebDAV uploads a file when it is
/// closed, and closing it reports success even if the server refused it. A new
/// file is empty then, and only its size says so: for a minute or two macOS
/// still reads the whole file from its own copy, so ffprobe finds nothing
/// wrong with it. A file that was there before stays as it was, and nothing
/// tells: delete it before writing it again.
pub(crate) fn check_not_empty(path: &Path) -> io::Result<()> {
    if fs::metadata(path)?.len() == 0 {
        return Err(not_whole(path));
    }
    Ok(())
}

fn not_whole(path: &Path) -> io::Error {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    io::Error::other(format!("{name} could not be written in full"))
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

    /// What a network disk answers can't be had from a local one.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_disk_without_a_full_sync_gets_a_plain_one() {
        use rustix::io::Errno;
        use std::os::fd::OwnedFd;
        let file = tempfile::tempfile().unwrap();
        // A pipe can't be synced at all: the plain try fails too, and says so.
        let (_reader, writer) = io::pipe().unwrap();
        let pipe = File::from(OwnedFd::from(writer));
        for e in [Errno::NOTTY, Errno::NOTSUP, Errno::OPNOTSUPP, Errno::INVAL] {
            or_plain_fsync(&file, Err(e.into())).unwrap();
            assert!(or_plain_fsync(&pipe, Err(e.into())).is_err());
        }
        // The disk failed, and a second try might not say so again.
        for e in [Errno::IO, Errno::NOSPC, Errno::DQUOT] {
            let kept = or_plain_fsync(&file, Err(e.into())).unwrap_err();
            assert_eq!(Errno::from_io_error(&kept), Some(e));
        }
        or_plain_fsync(&pipe, Ok(())).unwrap();
        assert!(sync_all(&pipe).is_err());
        assert!(sync_data(&pipe).is_err());
    }

    #[test]
    fn a_copy_and_an_empty_file_are_told_apart() {
        let dir = tempfile::tempdir().unwrap();
        let (from, to) = (dir.path().join("a"), dir.path().join("b"));
        fs::write(&from, "text").unwrap();
        copy_whole(&from, &to).unwrap();
        check_saved(&to).unwrap();
        fs::write(&to, "").unwrap();
        let e = check_saved(&to).unwrap_err();
        assert_eq!(e.to_string(), "b could not be written in full");
        // Nothing was lost on the way: there was nothing.
        copy_whole(&to, &from).unwrap();
    }

    #[test]
    fn a_chosen_file_is_written_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("Call.md");
        write_chosen(&p, b"a longer text").unwrap();
        write_chosen(&p, b"text").unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"text");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_write_protected_copy_is_still_a_copy() {
        let dir = tempfile::tempdir().unwrap();
        let (from, to) = (dir.path().join("a"), dir.path().join("b"));
        fs::write(&from, "text").unwrap();
        let mut only_read = fs::metadata(&from).unwrap().permissions();
        let writable = only_read.clone();
        only_read.set_readonly(true);
        fs::set_permissions(&from, only_read).unwrap();
        copy_whole(&from, &to).unwrap();
        assert_eq!(fs::read(&to).unwrap(), b"text");
        // Windows doesn't delete them otherwise.
        for file in [&from, &to] {
            fs::set_permissions(file, writable.clone()).unwrap();
        }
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
