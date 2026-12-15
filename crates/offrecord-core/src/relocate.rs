//! Moving the library to another folder.
//!
//! On the same volume every meeting folder is renamed. To another volume
//! everything is copied first, then the app switches to the new folder, and
//! only then are the originals deleted: whatever stops the move before that (a
//! full disk, a pulled cable, the app quitting) leaves the old library whole
//! and in use. Only what was copied is deleted, never a whole year: a folder
//! that turned up meanwhile stays where it is.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::library::incoming_dir;
use crate::meeting::MEETING_FILE;

/// Where copies wait until all of them are there. The name is one that
/// [`crate::import::clean_up`] deletes if the app quits in the middle and the
/// folder becomes the library later.
const COPIES: &str = "copy-library";
/// How often files that change while they are copied are copied again.
const MAX_PASSES: usize = 10;
/// Written by Finder into any folder it shows; not worth keeping a folder for.
const DS_STORE: &str = ".DS_Store";

/// Moves every meeting of the library `from` into the folder `to`. `switch`
/// makes `to` the library: it is called once everything is there, and if it
/// fails the move is undone.
///
/// Nothing else may write to either library meanwhile, as far as the app can
/// help it. Returns how many recordings stayed in `from`, because they changed
/// at the last moment or could not be deleted.
pub fn move_library(
    from: &Path,
    to: &Path,
    switch: impl FnOnce() -> io::Result<()>,
) -> io::Result<usize> {
    if same_volume(from, to) {
        by_rename(from, to, switch).map(|()| 0)
    } else {
        by_copy(from, to, switch)
    }
}

/// What to move, relative to the library: everything in the year folders, and
/// meetings that the user keeps in folders of their own. Other folders are not
/// Offrecord's (a library can be a folder such as Documents).
fn items(library: &Path) -> io::Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    for group in fs::read_dir(library)? {
        let group = group?;
        let name = group.file_name().to_string_lossy().to_string();
        if name.starts_with('.') || !group.path().is_dir() {
            continue;
        }
        let is_year = name.len() == 4 && name.bytes().all(|b| b.is_ascii_digit());
        for item in fs::read_dir(group.path())? {
            let item = item?;
            if item.file_name() != DS_STORE && (is_year || item.path().join(MEETING_FILE).is_file())
            {
                out.push(Path::new(&group.file_name()).join(item.file_name()));
            }
        }
    }
    out.sort();
    Ok(out)
}

/// Whether a file can be renamed from one folder into the other.
fn same_volume(from: &Path, to: &Path) -> bool {
    let name = format!(".offrecord-move-{}", std::process::id());
    let (a, b) = (from.join(&name), to.join(&name));
    let same = File::create(&a).is_ok() && fs::rename(&a, &b).is_ok();
    let _ = fs::remove_file(&a);
    let _ = fs::remove_file(&b);
    same
}

/// `path`, or `path (2)`, `path (3)`... when something has that name.
fn free_name(path: &Path) -> PathBuf {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let mut free = path.to_path_buf();
    let mut n = 2;
    while free.symlink_metadata().is_ok() {
        free = path.with_file_name(format!("{name} ({n})"));
        n += 1;
    }
    free
}

/// Removes the year folders of `items` that are empty now.
fn remove_empty_groups(library: &Path, items: &[PathBuf]) {
    let mut groups: Vec<&Path> = items.iter().filter_map(|i| i.parent()).collect();
    groups.dedup();
    for group in groups {
        let dir = library.join(group);
        let only_ds_store = fs::read_dir(&dir)
            .is_ok_and(|mut files| files.all(|f| f.is_ok_and(|f| f.file_name() == DS_STORE)));
        if only_ds_store {
            let _ = fs::remove_file(dir.join(DS_STORE));
            let _ = fs::remove_dir(&dir);
        }
    }
}

fn by_rename(from: &Path, to: &Path, switch: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
    let items = items(from)?;
    let mut moved: Vec<(PathBuf, PathBuf)> = Vec::new();
    let result = (|| {
        for item in &items {
            let source = from.join(item);
            let dest = free_name(&to.join(item));
            if let Some(group) = dest.parent() {
                fs::create_dir_all(group)?;
            }
            fs::rename(&source, &dest)?;
            moved.push((source, dest));
        }
        switch()
    })();
    if result.is_err() {
        for (source, dest) in moved.iter().rev() {
            if let Err(e) = fs::rename(dest, source) {
                tracing::error!(dir = %dest.display(), "could not move a recording back: {e}");
            }
        }
        remove_empty_groups(to, &items);
        return result;
    }
    remove_empty_groups(from, &items);
    Ok(())
}

/// Tells whether a file changed since it was copied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stamp {
    bytes: u64,
    modified: Option<SystemTime>,
}

/// Adds every file at or below `library/path` to `out`, by its path in the
/// library.
fn stamp_files(library: &Path, path: &Path, out: &mut BTreeMap<PathBuf, Stamp>) -> io::Result<()> {
    let full = library.join(path);
    let meta = match fs::metadata(&full) {
        Ok(m) => m,
        // A temp file that was renamed into place since the folder was listed.
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    if meta.is_dir() {
        for entry in fs::read_dir(&full)? {
            stamp_files(library, &path.join(entry?.file_name()), out)?;
        }
    } else {
        let stamp = Stamp {
            bytes: meta.len(),
            modified: meta.modified().ok(),
        };
        out.insert(path.to_path_buf(), stamp);
    }
    Ok(())
}

fn stamps(library: &Path, items: &[PathBuf]) -> io::Result<BTreeMap<PathBuf, Stamp>> {
    let mut out = BTreeMap::new();
    for item in items {
        stamp_files(library, item, &mut out)?;
    }
    Ok(out)
}

/// Copies one file and waits until it is on the disk: the original is deleted
/// later, and an external disk may be pulled out soon after.
fn copy_file(source: &Path, dest: &Path) -> io::Result<u64> {
    if let Some(dir) = dest.parent() {
        fs::create_dir_all(dir)?;
    }
    let bytes = fs::copy(source, dest)?;
    // Some network drives can't do this; the copy is complete all the same.
    if let Ok(f) = OpenOptions::new().write(true).open(dest)
        && let Err(e) = f.sync_all()
    {
        tracing::warn!(file = %dest.display(), "copied, but not flushed: {e}");
    }
    Ok(bytes)
}

/// Copies every item of `from` into `copies`, again where something changed
/// meanwhile, until the copies match. Returns the items and their files.
fn copy_all(from: &Path, copies: &Path) -> io::Result<(Vec<PathBuf>, BTreeMap<PathBuf, Stamp>)> {
    let mut copied: BTreeMap<PathBuf, Stamp> = BTreeMap::new();
    for _ in 0..MAX_PASSES {
        let items = items(from)?;
        let now = stamps(from, &items)?;
        if now == copied {
            return Ok((items, copied));
        }
        copied.retain(|file, _| {
            let stays = now.contains_key(file);
            if !stays {
                let _ = fs::remove_file(copies.join(file));
            }
            stays
        });
        for (file, stamp) in now {
            if copied.get(&file) == Some(&stamp) {
                continue;
            }
            copied.remove(&file);
            match copy_file(&from.join(&file), &copies.join(&file)) {
                Ok(bytes) if bytes == stamp.bytes => {
                    copied.insert(file, stamp);
                }
                // It changed while it was copied: the next pass gets it.
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
        }
    }
    Err(io::Error::other("the recordings keep changing"))
}

/// Whether `dest` is the same meeting with all that `copy` has: an earlier move
/// was cut off after it put this one into place.
fn has_all_of(copy: &Path, dest: &Path) -> bool {
    let meeting = |dir: &Path| fs::read(dir.join(MEETING_FILE));
    let (Ok(a), Ok(b)) = (meeting(copy), meeting(dest)) else {
        return false;
    };
    let (mut ours, mut theirs) = (BTreeMap::new(), BTreeMap::new());
    a == b
        && stamp_files(copy, Path::new(""), &mut ours).is_ok()
        && stamp_files(dest, Path::new(""), &mut theirs).is_ok()
        && ours
            .iter()
            .all(|(file, s)| theirs.get(file).is_some_and(|t| t.bytes == s.bytes))
}

fn by_copy(from: &Path, to: &Path, switch: impl FnOnce() -> io::Result<()>) -> io::Result<usize> {
    let copies = incoming_dir(to, COPIES);
    if copies.exists() {
        fs::remove_dir_all(&copies)?;
    }
    let mut placed: Vec<PathBuf> = Vec::new();
    let result = (|| -> io::Result<_> {
        let (items, copied) = copy_all(from, &copies)?;
        for item in &items {
            let copy = copies.join(item);
            // An empty folder has nothing to copy.
            if !copy.exists() {
                continue;
            }
            let wanted = to.join(item);
            if has_all_of(&copy, &wanted) {
                continue;
            }
            if let Some(group) = wanted.parent() {
                fs::create_dir_all(group)?;
            }
            let dest = free_name(&wanted);
            fs::rename(&copy, &dest)?;
            placed.push(dest);
        }
        switch()?;
        Ok((items, copied))
    })();
    if result.is_err() {
        for dest in &placed {
            let removed = if dest.is_dir() {
                fs::remove_dir_all(dest)
            } else {
                fs::remove_file(dest)
            };
            if let Err(e) = removed {
                tracing::error!(path = %dest.display(), "a copy stays in the new folder: {e}");
            }
        }
    }
    let _ = fs::remove_dir_all(&copies);
    if let Some(incoming) = copies.parent() {
        // Only when nothing else is in it.
        let _ = fs::remove_dir(incoming);
    }
    let (items, copied) = result?;

    // The new folder is the library now.
    let mut left = 0;
    for item in &items {
        if let Err(e) = remove_original(from, item, &copied) {
            left += 1;
            tracing::warn!(path = %from.join(item).display(), "stays in the old library: {e}");
        }
    }
    remove_empty_groups(from, &items);
    Ok(left)
}

/// Deletes what was copied, unless it changed since.
fn remove_original(
    library: &Path,
    item: &Path,
    copied: &BTreeMap<PathBuf, Stamp>,
) -> io::Result<()> {
    let mut now = BTreeMap::new();
    stamp_files(library, item, &mut now)?;
    if now.iter().any(|(file, s)| copied.get(file) != Some(s)) {
        return Err(io::Error::other("it changed after it was copied"));
    }
    let path = library.join(item);
    if path.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meeting::{Meeting, Source};

    /// Adds a meeting with a video and a track, and returns its path in the
    /// library.
    fn add(library: &Path, group: &str, name: &str) -> PathBuf {
        let item = Path::new(group).join(name);
        let dir = library.join(&item);
        fs::create_dir_all(dir.join("tracks")).unwrap();
        fs::write(dir.join("video.mp4"), name.repeat(1000)).unwrap();
        fs::write(dir.join("tracks/mic.opus"), "mic").unwrap();
        Meeting::new(name, Source::Recorded, chrono::Utc::now())
            .save(&dir)
            .unwrap();
        item
    }

    fn whole(library: &Path, item: &Path) -> bool {
        let dir = library.join(item);
        let name = item.file_name().unwrap().to_string_lossy();
        // The name a copy got may differ from the title.
        Meeting::load(&dir).is_ok_and(|m| name.starts_with(&m.title))
            && dir.join("tracks/mic.opus").is_file()
            && fs::read_to_string(dir.join("video.mp4"))
                .is_ok_and(|v| v.len() % 1000 == 0 && !v.is_empty())
    }

    /// An old library with two meetings, and the new folder.
    fn libraries() -> (tempfile::TempDir, PathBuf, PathBuf, [PathBuf; 2]) {
        let tmp = tempfile::tempdir().unwrap();
        let (from, to) = (tmp.path().join("old"), tmp.path().join("new"));
        fs::create_dir_all(&to).unwrap();
        let items = [add(&from, "2025", "One"), add(&from, "2026", "Two")];
        (tmp, from, to, items)
    }

    type Switch<'a> = &'a mut dyn FnMut() -> io::Result<()>;

    /// Both ways to move, whatever volume the test runs on.
    fn both(test: impl Fn(&dyn Fn(&Path, &Path, Switch) -> io::Result<usize>)) {
        test(&|from, to, switch| by_rename(from, to, switch).map(|()| 0));
        test(&|from, to, switch| by_copy(from, to, switch));
    }

    #[test]
    fn moves_every_meeting_and_nothing_else() {
        both(|run| {
            let (_tmp, from, to, items) = libraries();
            let own = add(&from, "Clients", "Three");
            fs::write(from.join("Clients/list.txt"), "mine").unwrap();
            fs::create_dir_all(from.join("Taxes/2026")).unwrap();
            fs::write(from.join("2026/.DS_Store"), "x").unwrap();
            assert_eq!(run(&from, &to, &mut || Ok(())).unwrap(), 0);
            for item in items.iter().chain([&own]) {
                assert!(whole(&to, item), "{}", item.display());
                assert!(!from.join(item).exists());
            }
            assert!(!from.join("2025").exists() && !from.join("2026").exists());
            assert!(from.join("Clients/list.txt").is_file());
            assert!(from.join("Taxes/2026").is_dir() && !to.join("Taxes").exists());
            assert!(!to.join(".offrecord-incoming").exists());
        });
    }

    #[test]
    fn originals_stay_until_the_app_uses_the_new_folder() {
        let (_tmp, from, to, items) = libraries();
        let left = by_copy(&from, &to, || {
            for item in &items {
                assert!(whole(&from, item) && whole(&to, item));
            }
            Ok(())
        });
        assert_eq!(left.unwrap(), 0);
    }

    #[test]
    fn a_recording_saved_during_the_move_is_never_deleted() {
        both(|run| {
            let (_tmp, from, to, items) = libraries();
            let mut late = PathBuf::new();
            run(&from, &to, &mut || {
                late = add(&from, "2026", "Late");
                Ok(())
            })
            .unwrap();
            assert!(whole(&from, &late));
            assert!(items.iter().all(|i| whole(&to, i)));
        });
    }

    #[test]
    fn a_meeting_changed_after_its_copy_stays() {
        let (_tmp, from, to, [one, two]) = libraries();
        let left = by_copy(&from, &to, || {
            Meeting::update(&from.join(&two), |m| m.tags.push("Late".into())).map(|_| ())
        });
        assert_eq!(left.unwrap(), 1);
        assert!(whole(&from, &two) && whole(&to, &two) && whole(&to, &one));
        assert!(!from.join(&one).exists());
    }

    #[test]
    fn a_failed_switch_undoes_the_move() {
        both(|run| {
            let (_tmp, from, to, items) = libraries();
            let error = run(&from, &to, &mut || Err(io::Error::other("no config")));
            assert_eq!(error.unwrap_err().to_string(), "no config");
            for item in &items {
                assert!(whole(&from, item), "{}", item.display());
                assert!(!to.join(item).exists());
            }
        });
    }

    #[cfg(unix)]
    #[test]
    fn a_copy_that_fails_leaves_the_old_library_whole_and_can_be_repeated() {
        use std::os::unix::fs::PermissionsExt;
        let (_tmp, from, to, items) = libraries();
        let video = from.join(&items[1]).join("video.mp4");
        let mode = |m| fs::set_permissions(&video, fs::Permissions::from_mode(m)).unwrap();
        mode(0o000);
        // Root reads it all the same.
        if fs::read(&video).is_ok() {
            return;
        }
        assert!(by_copy(&from, &to, || panic!("not everything was copied")).is_err());
        mode(0o644);
        assert!(
            items
                .iter()
                .all(|i| whole(&from, i) && !to.join(i).exists())
        );
        by_copy(&from, &to, || Ok(())).unwrap();
        assert!(
            items
                .iter()
                .all(|i| whole(&to, i) && !from.join(i).exists())
        );
    }

    #[test]
    fn a_name_that_is_taken_gets_a_number() {
        both(|run| {
            let (_tmp, from, to, [one, _]) = libraries();
            // What an earlier version left of a move that was cut off.
            fs::create_dir_all(to.join(&one)).unwrap();
            fs::write(to.join(&one).join("video.mp4"), "half").unwrap();
            run(&from, &to, &mut || Ok(())).unwrap();
            assert!(whole(&to, Path::new("2025/One (2)")));
            assert!(!from.join(&one).exists());
        });
    }

    #[test]
    fn a_copy_put_into_place_earlier_is_not_made_twice() {
        let (_tmp, from, to, [one, two]) = libraries();
        copy_all(&from, &to).unwrap();
        by_copy(&from, &to, || Ok(())).unwrap();
        assert!(whole(&to, &one) && whole(&to, &two));
        assert!(!to.join("2025/One (2)").exists());
        assert!(!from.join(&one).exists());
    }
}
