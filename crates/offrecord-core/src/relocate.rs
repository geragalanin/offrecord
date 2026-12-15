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

use crate::library::{INCOMING_DIR, incoming_dir};
use crate::meeting::{MEETING_FILE, new_id};

/// Where copies wait until all of them are there. Not a name that
/// [`crate::import::clean_up`] deletes: if a disk is pulled out right after a
/// move, its file system may go back to a moment when they were still here.
const COPIES: &str = "library-copy";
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
    match relation(from, to)? {
        Relation::Same => Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "that is the library folder itself, under another name",
        )),
        Relation::OneVolume => by_rename(from, to, switch).map(|()| 0),
        Relation::Apart => by_copy(from, to, switch),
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
            let name = item.file_name();
            // Never copies on their way, whatever folder they are in.
            if name != DS_STORE
                && name != INCOMING_DIR
                && (is_year || item.path().join(MEETING_FILE).is_file())
            {
                out.push(Path::new(&group.file_name()).join(item.file_name()));
            }
        }
    }
    out.sort();
    Ok(out)
}

#[derive(Debug, PartialEq, Eq)]
enum Relation {
    /// One folder by two paths, such as a network drive mounted twice. Paths
    /// don't tell, and "moving" it would delete what was just copied.
    Same,
    /// A file can be renamed from one into the other.
    OneVolume,
    Apart,
}

/// How two folders relate, found out with a file. The name is new each time and
/// is never looked up before it is created: a network drive remembers for a
/// while that a file is not there, also after it was made through another path.
fn relation(from: &Path, to: &Path) -> io::Result<Relation> {
    let name = format!(".offrecord-move-{}", new_id());
    let (a, b) = (from.join(&name), to.join(&name));
    if File::create_new(&a).is_err() {
        // A disk that can only be read: copied from, and nothing is deleted.
        return Ok(Relation::Apart);
    }
    // Closed at once: Windows may refuse to rename over an open file.
    let relation = match File::create_new(&b).map(drop) {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(Relation::Same),
        Err(e) => Err(e),
        Ok(_) if fs::rename(&a, &b).is_ok() => Ok(Relation::OneVolume),
        Ok(_) => Ok(Relation::Apart),
    };
    let _ = fs::remove_file(&a);
    let _ = fs::remove_file(&b);
    relation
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

/// Adds every file at or below `base/path` to `out`, by its path in `base`.
fn stamp_files(base: &Path, path: &Path, out: &mut BTreeMap<PathBuf, Stamp>) -> io::Result<()> {
    let full = base.join(path);
    let meta = match fs::metadata(&full) {
        Ok(m) => m,
        // A temp file that was renamed into place since the folder was listed.
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    if meta.is_dir() {
        for entry in fs::read_dir(&full)? {
            stamp_files(base, &path.join(entry?.file_name()), out)?;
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

/// The folder an item is in and its name there.
fn place(library: &Path, item: &Path) -> (PathBuf, PathBuf) {
    let group = item.parent().unwrap_or(Path::new(""));
    let name = item.file_name().unwrap_or_default();
    (library.join(group), name.into())
}

fn stamps(library: &Path, item: &Path) -> io::Result<BTreeMap<PathBuf, Stamp>> {
    let (group, name) = place(library, item);
    let mut out = BTreeMap::new();
    stamp_files(&group, &name, &mut out)?;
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

/// The copy of one item.
struct Copied {
    /// Has the item in it, under its own name. A folder for each: names that
    /// differ only in case are one name on many disks.
    dir: PathBuf,
    /// What the item had when it was copied, by the path in `dir`.
    files: BTreeMap<PathBuf, Stamp>,
}

impl Copied {
    /// Whether every file is there in full. They are counted too: two names
    /// that the new disk takes for one would both find the same file.
    fn is_whole(&self) -> bool {
        let mut there = BTreeMap::new();
        if stamp_files(&self.dir, Path::new(""), &mut there).is_err() {
            return false;
        }
        let files: Vec<_> = self
            .files
            .iter()
            .filter(|(f, _)| !is_mac_extra(f))
            .collect();
        there.keys().filter(|f| !is_mac_extra(f)).count() >= files.len()
            && files.iter().all(|(file, stamp)| {
                fs::metadata(self.dir.join(file)).is_ok_and(|m| m.len() == stamp.bytes)
            })
    }
}

/// `._name`, where macOS keeps a file's attributes on disks that have no room
/// for them. It adds and rewrites these by itself.
fn is_mac_extra(file: &Path) -> bool {
    file.file_name()
        .is_some_and(|name| name.as_encoded_bytes().starts_with(b"._"))
}

/// Copies every item of `from` into `copies`, again where something changed
/// meanwhile, until the copies match.
fn copy_all(from: &Path, copies: &Path) -> io::Result<BTreeMap<PathBuf, Copied>> {
    let mut done: BTreeMap<PathBuf, Copied> = BTreeMap::new();
    let mut dirs = 0;
    for _ in 0..MAX_PASSES {
        let items = items(from)?;
        let mut settled = true;
        done.retain(|item, copy| {
            let stays = items.contains(item);
            if !stays {
                let _ = fs::remove_dir_all(&copy.dir);
                settled = false;
            }
            stays
        });
        for item in items {
            let now = stamps(from, &item)?;
            let (group, _) = place(from, &item);
            let copy = done.entry(item).or_insert_with(|| {
                dirs += 1;
                Copied {
                    dir: copies.join(dirs.to_string()),
                    files: BTreeMap::new(),
                }
            });
            if now == copy.files {
                continue;
            }
            settled = false;
            for file in copy.files.keys().filter(|f| !now.contains_key(*f)) {
                let _ = fs::remove_file(copy.dir.join(file));
            }
            copy.files
                .retain(|file, stamp| now.get(file) == Some(stamp));
            for (file, stamp) in now {
                if copy.files.contains_key(&file) {
                    continue;
                }
                match copy_file(&group.join(&file), &copy.dir.join(&file)) {
                    Ok(bytes) if bytes == stamp.bytes => {
                        copy.files.insert(file, stamp);
                    }
                    // It changed while it was copied: the next pass gets it.
                    Ok(_) => {}
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e),
                }
            }
        }
        if settled {
            return Ok(done);
        }
    }
    Err(io::Error::other("the recordings keep changing"))
}

/// Puts the copies where they belong in the library `to`.
fn place_all(
    copied: &BTreeMap<PathBuf, Copied>,
    to: &Path,
    placed: &mut Vec<PathBuf>,
) -> io::Result<()> {
    let mut groups: Vec<PathBuf> = vec![to.to_path_buf()];
    for (item, copy) in copied {
        // An empty folder has nothing to copy, and stays where it is.
        if copy.files.is_empty() {
            continue;
        }
        if !copy.is_whole() {
            let name = item.display();
            return Err(io::Error::other(format!("the copy of {name} is not whole")));
        }
        let (group, name) = place(to, item);
        fs::create_dir_all(&group)?;
        let dest = free_name(&group.join(&name));
        fs::rename(copy.dir.join(&name), &dest)?;
        placed.push(dest);
        if groups.last() != Some(&group) {
            groups.push(group);
        }
    }
    // The new names have to be on the disk before the originals go. Windows
    // can't do this with folders, and some network drives can't either.
    for group in groups {
        let _ = File::open(group).and_then(|dir| dir.sync_all());
    }
    Ok(())
}

fn by_copy(from: &Path, to: &Path, switch: impl FnOnce() -> io::Result<()>) -> io::Result<usize> {
    let copies = incoming_dir(to, COPIES);
    if copies.exists() {
        fs::remove_dir_all(&copies)?;
    }
    let mut placed: Vec<PathBuf> = Vec::new();
    let result = (|| -> io::Result<_> {
        let copied = copy_all(from, &copies)?;
        place_all(&copied, to, &mut placed)?;
        switch()?;
        Ok(copied)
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
    let copied = result?;

    // The new folder is the library now.
    let mut left = 0;
    for (item, copy) in copied.iter().filter(|(_, c)| !c.files.is_empty()) {
        if let Err(e) = remove_original(from, item, copy) {
            left += 1;
            tracing::warn!(path = %from.join(item).display(), "stays in the old library: {e}");
        }
    }
    let items: Vec<PathBuf> = copied.into_keys().collect();
    remove_empty_groups(from, &items);
    Ok(left)
}

/// Deletes what was copied, unless it changed since.
fn remove_original(library: &Path, item: &Path, copy: &Copied) -> io::Result<()> {
    let now = stamps(library, item)?;
    if now.iter().any(|(file, s)| copy.files.get(file) != Some(s)) {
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
        Meeting::new(name, Source::Recorded, crate::time::Timestamp::now())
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

    #[cfg(unix)]
    #[test]
    fn the_library_under_another_name_is_not_moved_onto_itself() {
        let (tmp, from, _, items) = libraries();
        let alias = tmp.path().join("alias");
        std::os::unix::fs::symlink(&from, &alias).unwrap();
        let moved = move_library(&from, &alias, || panic!("nothing to switch to"));
        assert!(moved.unwrap_err().to_string().contains("itself"));
        assert!(items.iter().all(|i| whole(&from, i)));
        // Nothing is lost even if that were not noticed.
        by_copy(&from, &alias, || Ok(())).unwrap();
        assert!(whole(&from, Path::new("2025/One (2)")));
        assert!(whole(&from, Path::new("2026/Two (2)")));
    }

    #[cfg(unix)]
    #[test]
    fn a_library_that_can_only_be_read_is_copied() {
        use std::os::unix::fs::PermissionsExt;
        let (_tmp, from, to, items) = libraries();
        let mode = |m| {
            for dir in [&from, &from.join("2025"), &from.join("2026")] {
                fs::set_permissions(dir, fs::Permissions::from_mode(m)).unwrap();
            }
        };
        mode(0o555);
        // Root writes there all the same.
        if File::create(from.join("x")).is_err() {
            let left = move_library(&from, &to, || Ok(())).unwrap();
            assert_eq!(left, 2);
            assert!(items.iter().all(|i| whole(&to, i)));
        }
        mode(0o755);
    }

    #[test]
    fn a_copy_is_whole_with_every_file_in_full() {
        let (_tmp, from, to, [one, _]) = libraries();
        fs::write(from.join(&one).join("._video.mp4"), "attributes").unwrap();
        let mut copied = copy_all(&from, &to).unwrap();
        let copy = copied.get_mut(&one).unwrap();
        assert!(copy.is_whole());
        let dir = copy.dir.join("One");
        // macOS rewrites these by itself.
        fs::write(dir.join("._video.mp4"), "other attributes").unwrap();
        assert!(copy.is_whole());
        // Two names that became one file, which both find there.
        let video = copy.files[Path::new("One/video.mp4")];
        copy.files
            .insert("One/./video.mp4/../VIDEO.mp4".into(), video);
        assert!(!copy.is_whole());
        copy.files.retain(|f, _| !f.ends_with("VIDEO.mp4"));
        fs::write(dir.join("video.mp4"), "cut off").unwrap();
        assert!(!copy.is_whole());
    }

    #[test]
    fn folders_tell_how_they_relate() {
        let (_tmp, from, to, _) = libraries();
        assert_eq!(relation(&from, &to).unwrap(), Relation::OneVolume);
        assert_eq!(relation(&from, &from).unwrap(), Relation::Same);
        // Nothing is left of it.
        assert_eq!(fs::read_dir(&to).unwrap().count(), 0);
    }

    #[test]
    fn a_name_taken_in_another_case_gets_a_number_where_that_is_one_name() {
        let (_tmp, from, to, [one, _]) = libraries();
        add(&to, "2025", "ONE");
        by_copy(&from, &to, || Ok(())).unwrap();
        assert_eq!(fs::read_dir(to.join("2025")).unwrap().count(), 2);
        assert!(!from.join(&one).exists());
    }
}
