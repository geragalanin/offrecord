//! Against the system's own Trash, never the one of whoever runs the tests:
//! macOS gets a disk image with a Trash of its own, Linux a home folder for
//! one process. Windows has only the real Recycle Bin, so what was put there
//! is taken out again.

use std::fs;
use std::path::{Path, PathBuf};

use offrecord_trash::{TrashError, move_to_trash};

/// CI has everything the tests need, so there a missing part is a failure;
/// elsewhere the test says what it leaves out.
#[cfg(not(target_os = "macos"))]
fn skip(why: &str) {
    assert!(std::env::var_os("GITHUB_ACTIONS").is_none(), "{why}");
    eprintln!("skipped: {why}");
}

/// A meeting folder `<library>/2026/<name>`.
fn meeting(library: &Path, name: &str) -> PathBuf {
    let dir = library.join("2026").join(name);
    fs::create_dir_all(dir.join("notes")).unwrap();
    fs::write(dir.join("meeting.json"), "{}").unwrap();
    fs::write(dir.join("notes/email.md"), "Hi").unwrap();
    dir
}

fn is_whole(dir: &Path) -> bool {
    dir.join("meeting.json").is_file() && dir.join("notes/email.md").is_file()
}

#[cfg(target_os = "macos")]
mod macos {
    use super::*;
    use std::os::unix::fs::{MetadataExt, symlink};
    use std::process::Command;

    fn hdiutil(args: &[&str], path: &Path) {
        let done = Command::new("/usr/bin/hdiutil")
            .args(args)
            .arg(path)
            .output()
            .unwrap();
        assert!(done.status.success(), "{args:?}: {done:?}");
    }

    struct Disk {
        image: PathBuf,
        mounted: PathBuf,
    }

    impl Disk {
        fn attach(&self, option: &str) {
            let mounted = self.mounted.to_str().unwrap();
            let args = ["attach", "-nobrowse", option, "-mountpoint", mounted];
            hdiutil(&args, &self.image);
        }

        fn detach(&self) {
            hdiutil(&["detach", "-force"], &self.mounted);
        }
    }

    impl Drop for Disk {
        fn drop(&mut self) {
            let _ = Command::new("/usr/bin/hdiutil")
                .args(["detach", "-force"])
                .arg(&self.mounted)
                .output();
        }
    }

    #[test]
    fn moves_to_the_trash_of_the_disk_or_says_there_is_none() {
        let tmp = tempfile::tempdir().unwrap();
        let disk = Disk {
            image: tmp.path().join("disk.dmg"),
            mounted: tmp.path().join("disk"),
        };
        // HFS+ gives names back with й and ё as two characters.
        let create = ["create", "-size", "8m", "-fs", "HFS+", "-volname", "Trash"];
        hdiutil(&create, &disk.image);
        disk.attach("-readwrite");

        let call = meeting(&disk.mounted, "Созвон Йети ё");
        let kept = meeting(&disk.mounted, "kept");
        let link = disk.mounted.join("link");
        symlink(&kept, &link).unwrap();
        move_to_trash(&call).unwrap();
        move_to_trash(&link).unwrap();
        assert!(!call.exists());
        assert!(link.symlink_metadata().is_err());
        assert!(is_whole(&kept), "a link goes without what it points to");
        let uid = fs::metadata(tmp.path()).unwrap().uid();
        let trash = disk.mounted.join(".Trashes").join(uid.to_string());
        assert!(is_whole(&trash.join("Созвон Йети ё")));

        let missing = move_to_trash(&call);
        assert!(matches!(missing, Err(TrashError::Failed(_))), "{missing:?}");

        // A network folder gives the same answer (tried with WebDAV).
        disk.detach();
        disk.attach("-readonly");
        assert_eq!(move_to_trash(&kept), Err(TrashError::NoTrash));
        assert!(is_whole(&kept));
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use std::process::Command;

    /// Set for the process below, so that `--ignored` doesn't run it in the
    /// real home folder.
    const HOME_IS_A_COPY: &str = "OFFRECORD_TEST_HOME_IS_A_COPY";

    /// GLib reads the home folder once per process, so the test runs in a
    /// process of its own (`in_a_home_of_its_own`).
    #[test]
    fn moves_to_the_trash_or_says_there_is_none() {
        let home = tempfile::tempdir().unwrap();
        let done = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "linux::in_a_home_of_its_own", "--ignored"])
            .env("HOME", home.path())
            .env("XDG_DATA_HOME", home.path().join("data"))
            .env(HOME_IS_A_COPY, "1")
            .output()
            .unwrap();
        let output = String::from_utf8_lossy(&done.stdout);
        assert!(done.status.success(), "{output}");
        assert!(output.contains("1 passed"), "{output}");
    }

    #[test]
    #[ignore = "started by the test above"]
    fn in_a_home_of_its_own() {
        if std::env::var_os(HOME_IS_A_COPY).is_none() {
            return;
        }
        let home = PathBuf::from(std::env::var_os("HOME").unwrap());
        let call = meeting(&home, "Созвон Йети ё");
        move_to_trash(&call).unwrap();
        assert!(!call.exists());
        let trash = home.join("data/Trash");
        assert!(is_whole(&trash.join("files/Созвон Йети ё")));
        assert!(trash.join("info/Созвон Йети ё.trashinfo").is_file());

        let missing = move_to_trash(&call);
        assert!(matches!(missing, Err(TrashError::Failed(_))), "{missing:?}");

        // Shared memory: a disk that gets no Trash.
        let Ok(memory) = tempfile::tempdir_in("/dev/shm") else {
            return skip("there is no /dev/shm");
        };
        let call = meeting(memory.path(), "call");
        assert_eq!(move_to_trash(&call), Err(TrashError::NoTrash));
        assert!(is_whole(&call));
    }
}

#[cfg(windows)]
mod windows {
    use super::*;
    use std::os::windows::fs::OpenOptionsExt;
    use std::process::Command;
    use std::sync::{Mutex, MutexGuard, PoisonError};

    /// One test at a time: one of them changes the Recycle Bin's settings.
    fn recycle_bin() -> MutexGuard<'static, ()> {
        static BIN: Mutex<()> = Mutex::new(());
        BIN.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The record of `original` in the Recycle Bin of its disk, `$I...`; what
    /// was deleted is next to it as `$R...`.
    fn record_of(original: &Path) -> Option<PathBuf> {
        let path = plain(original);
        let wanted: Vec<u8> = path.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let bin = format!(r"{}\$Recycle.Bin", &path[..2]);
        let users = fs::read_dir(bin).unwrap().flatten();
        users
            .filter_map(|user| fs::read_dir(user.path()).ok())
            .flat_map(|files| files.flatten())
            .filter(|f| f.file_name().to_string_lossy().starts_with("$I"))
            .map(|f| f.path())
            .find(|f| {
                fs::read(f).is_ok_and(|record| record.windows(wanted.len()).any(|w| w == wanted))
            })
    }

    /// Without the `\\?\` of a canonical path.
    fn plain(path: &Path) -> String {
        let path = path.to_str().unwrap();
        path.strip_prefix(r"\\?\").unwrap_or(path).to_string()
    }

    fn library() -> (tempfile::TempDir, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        // How the app saves the library folder: `\\?\C:\...`.
        let library = tmp.path().canonicalize().unwrap();
        (tmp, library)
    }

    #[test]
    fn moves_to_the_recycle_bin() {
        let _bin = recycle_bin();
        let (tmp, library) = library();
        for call in [
            meeting(&library, "Созвон Йети ё"),
            // As it is given, perhaps with a short name (`RUNNER~1`).
            meeting(tmp.path(), "call"),
        ] {
            let original = call.canonicalize().unwrap();
            move_to_trash(&call).unwrap();
            assert!(!call.exists());
            let record = record_of(&original).expect("it is in the Recycle Bin");
            let name = record.file_name().unwrap().to_str().unwrap();
            let deleted = record.with_file_name(name.replacen("$I", "$R", 1));
            assert!(is_whole(&deleted));
            fs::remove_dir_all(deleted).unwrap();
            fs::remove_file(record).unwrap();
        }
        let missing = move_to_trash(&library.join("missing"));
        assert!(matches!(missing, Err(TrashError::Failed(_))), "{missing:?}");
    }

    #[test]
    fn leaves_a_meeting_whole_while_a_file_is_in_use() {
        let _bin = recycle_bin();
        let (_tmp, library) = library();
        let call = meeting(&library, "call");
        let mut options = fs::OpenOptions::new();
        let file = options.read(true).share_mode(0);
        let open = file.open(call.join("notes/email.md")).unwrap();
        let result = move_to_trash(&call);
        drop(open);
        let Err(TrashError::Failed(words)) = result else {
            panic!("{result:?}");
        };
        assert!(words.contains("another program is using it"), "{words}");
        assert!(is_whole(&call));
    }

    #[test]
    fn never_takes_another_folder_with_a_similar_name() {
        let _bin = recycle_bin();
        let (_tmp, library) = library();
        let call = meeting(&library, "call");
        // Only a `\\?\` path can name it; without it Windows reads `call`.
        let dotted = meeting(&library, "call.");
        let result = move_to_trash(&dotted);
        assert!(matches!(result, Err(TrashError::Failed(_))), "{result:?}");
        assert!(is_whole(&call));
        assert!(is_whole(&dotted));
    }

    #[test]
    fn says_that_a_network_folder_has_no_recycle_bin() {
        let _bin = recycle_bin();
        let (_tmp, library) = library();
        let call = meeting(&library, "call");
        // The disk as an administrator reaches it over the network.
        let path = plain(&call);
        let shared = PathBuf::from(format!(r"\\localhost\{}${}", &path[..1], &path[2..]));
        if !shared.exists() {
            return skip("the disk can't be opened over the network");
        }
        assert_eq!(move_to_trash(&shared), Err(TrashError::NoTrash));
        assert!(is_whole(&call));
        let canonical = shared.canonicalize().unwrap();
        assert_eq!(move_to_trash(&canonical), Err(TrashError::NoTrash));
        assert!(is_whole(&call));
    }

    /// Only in CI: it changes the settings of the Recycle Bin.
    #[test]
    fn says_that_a_meeting_does_not_fit_in_the_recycle_bin() {
        if std::env::var_os("GITHUB_ACTIONS").is_none() {
            return;
        }
        let _bin = recycle_bin();
        let (_tmp, library) = library();
        let call = meeting(&library, "big call");
        fs::write(call.join("video.mp4"), vec![0; 8 << 20]).unwrap();
        let disk = plain(&library)[..2].to_string();
        let volume = Command::new("mountvol").args([&disk, "/L"]).output();
        let volume = String::from_utf8(volume.unwrap().stdout).unwrap();
        let guid = &volume[volume.find('{').unwrap()..=volume.find('}').unwrap()];
        let key = format!(
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\BitBucket\Volume\{guid}"
        );
        let set = |name: &str, value: &str| {
            let args = [
                "add",
                &key,
                "/v",
                name,
                "/t",
                "REG_DWORD",
                "/d",
                value,
                "/f",
            ];
            assert!(Command::new("reg").args(args).status().unwrap().success());
        };
        set("NukeOnDelete", "0");
        set("MaxCapacity", "1");
        let too_big = move_to_trash(&call);
        let video_too_big = move_to_trash(&call.join("video.mp4"));
        // Turned off: "Don't move files to the Recycle Bin".
        set("MaxCapacity", "50000");
        set("NukeOnDelete", "1");
        let turned_off = move_to_trash(&call);
        // Before any check can fail: the other tests need it.
        set("NukeOnDelete", "0");
        assert_eq!(too_big, Err(TrashError::DoesNotFit));
        assert_eq!(video_too_big, Err(TrashError::DoesNotFit));
        assert_eq!(turned_off, Err(TrashError::NoTrash));
        assert!(is_whole(&call) && call.join("video.mp4").is_file());
    }
}
