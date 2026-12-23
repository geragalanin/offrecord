//! Deleting a meeting for good from a disk where macOS keeps the attributes
//! of `name` in `._name`, as on network folders. They go together with `name`,
//! so they are gone when their turn comes.
#![cfg(target_os = "macos")]

use std::fs;
use std::path::Path;
use std::process::Command;

use offrecord_core::storage::delete_permanently;

fn run(program: &str, args: &[&str], path: &Path) {
    let done = Command::new(program).args(args).arg(path).output().unwrap();
    assert!(done.status.success(), "{program} {args:?}: {done:?}");
}

struct Mounted<'a>(&'a Path);

impl Drop for Mounted<'_> {
    fn drop(&mut self) {
        let _ = Command::new("/usr/bin/hdiutil")
            .args(["detach", "-force"])
            .arg(self.0)
            .output();
    }
}

#[test]
fn deletes_a_meeting_whose_files_have_attributes_next_to_them() {
    let tmp = tempfile::tempdir().unwrap();
    let image = tmp.path().join("disk.dmg");
    let disk = tmp.path().join("disk");
    let hdiutil = "/usr/bin/hdiutil";
    let create = ["create", "-size", "8m", "-fs", "ExFAT", "-volname", "Files"];
    run(hdiutil, &create, &image);
    let at = disk.to_str().unwrap();
    run(hdiutil, &["attach", "-nobrowse", "-mountpoint", at], &image);
    let _mounted = Mounted(&disk);

    let call = disk.join("2026/call");
    fs::create_dir_all(call.join("notes")).unwrap();
    for name in ["meeting.json", "audio.m4a", "notes.md", "notes/email.md"] {
        let file = call.join(name);
        fs::write(&file, "x").unwrap();
        run("/usr/bin/xattr", &["-w", "test", "x"], &file);
    }
    run("/usr/bin/xattr", &["-w", "test", "x"], &call.join("notes"));
    assert!(call.join("._audio.m4a").exists());

    delete_permanently(&call).unwrap();
    assert!(!call.exists());
}
