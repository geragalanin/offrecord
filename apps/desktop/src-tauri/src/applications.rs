//! Offrecord opened straight from its disk image runs from a read-only
//! place: the image itself, or the temporary copy macOS makes of a freshly
//! downloaded app (App Translocation). There it can't update itself, and it
//! is gone once the image is ejected. So, like many Mac apps, it offers to
//! move itself into Applications when it starts from such a place.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use tauri::AppHandle;
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};

/// The disk image's volume (scripts/dmg/settings.py names it).
const DISK_IMAGE: &str = "/Volumes/Offrecord";

/// The running app bundle (`…/Offrecord.app`), if Offrecord runs from one.
fn running_bundle() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let bundle = exe.parent()?.parent()?.parent()?;
    (bundle.extension()? == "app").then(|| bundle.to_path_buf())
}

/// Whether the app at `bundle` runs from a place to move it out of: App
/// Translocation's copy, or a disk image (read-only, under /Volumes). An app
/// kept in a writable folder of another disk stays where it is.
fn should_offer(bundle: &Path, folder_writable: bool) -> bool {
    let path = bundle.to_string_lossy();
    path.contains("/AppTranslocation/") || (path.starts_with("/Volumes/") && !folder_writable)
}

fn writable(folder: &Path) -> bool {
    let probe = folder.join(format!(".offrecord-move-{}", std::process::id()));
    let ok = std::fs::create_dir(&probe).is_ok();
    if ok {
        let _ = std::fs::remove_dir(&probe);
    }
    ok
}

/// Asks once per launch, from a thread of its own (the dialog blocks).
pub fn offer_move(app: &AppHandle) {
    let Some(bundle) = running_bundle() else {
        return;
    };
    let folder_writable = bundle.parent().is_some_and(writable);
    if !should_offer(&bundle, folder_writable) {
        return;
    }
    let app = app.clone();
    std::thread::spawn(move || {
        let moving = app
            .dialog()
            .message("Offrecord can update itself only from the Applications folder.")
            .title("Move Offrecord to Applications?")
            .kind(MessageDialogKind::Info)
            .buttons(MessageDialogButtons::OkCancelCustom(
                "Move to Applications".into(),
                "Not Now".into(),
            ))
            .blocking_show();
        if !moving {
            return;
        }
        match move_into(Path::new("/Applications"), &bundle) {
            Ok(moved) => relaunch(&app, &moved, &bundle),
            Err(e) => {
                tracing::warn!("moving to Applications failed: {e}");
                app.dialog()
                    .message(format!(
                        "{e}. Drag Offrecord to Applications in the disk image window instead."
                    ))
                    .title("Couldn't move Offrecord")
                    .kind(MessageDialogKind::Warning)
                    .blocking_show();
            }
        }
    });
}

fn move_into(folder: &Path, bundle: &Path) -> Result<PathBuf, String> {
    let name = bundle.file_name().ok_or("The app has no name")?;
    let moved = folder.join(name);
    if moved.exists() {
        // As Finder's Replace: the copy already there goes to the Trash.
        crate::commands::move_to_trash(&moved).map_err(|e| {
            format!("The Offrecord already in Applications can't go to the Trash ({e})")
        })?;
    }
    let copied = Command::new("/usr/bin/ditto")
        .arg(bundle)
        .arg(&moved)
        .stdin(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if !copied {
        let _ = std::fs::remove_dir_all(&moved);
        return Err("It can't be copied into Applications".into());
    }
    // The user has opened this very app already; the quarantine flag would
    // only make macOS ask about it a second time.
    let _ = Command::new("/usr/bin/xattr")
        .args(["-d", "-r", "com.apple.quarantine"])
        .arg(&moved)
        .stderr(Stdio::null())
        .status();
    Ok(moved)
}

/// Quits, then opens the moved copy and ejects the disk image once this
/// process (which keeps the image busy) is gone.
fn relaunch(app: &AppHandle, moved: &Path, old: &Path) {
    let image =
        if old.starts_with(DISK_IMAGE) || Path::new(DISK_IMAGE).join("Offrecord.app").exists() {
            DISK_IMAGE
        } else {
            ""
        };
    let spawned = Command::new("/bin/sh")
        .args([
            "-c",
            r#"sleep 1; /usr/bin/open -n "$1"; [ -n "$2" ] && /usr/bin/hdiutil detach "$2" -quiet"#,
            "sh",
        ])
        .arg(moved)
        .arg(image)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    match spawned {
        Ok(_) => app.exit(0),
        Err(e) => tracing::warn!("couldn't open the moved Offrecord: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offers_a_move_from_a_disk_image_or_a_translocated_copy_only() {
        assert!(should_offer(
            Path::new("/Volumes/Offrecord/Offrecord.app"),
            false
        ));
        assert!(should_offer(
            Path::new("/private/var/folders/xy/T/AppTranslocation/0A1B-2C3D/d/Offrecord.app"),
            false
        ));
        // Installed, even where this user can't write.
        assert!(!should_offer(
            Path::new("/Applications/Offrecord.app"),
            false
        ));
        assert!(!should_offer(
            Path::new("/Users/me/Applications/Offrecord.app"),
            true
        ));
        // Kept on another disk on purpose.
        assert!(!should_offer(
            Path::new("/Volumes/Work/Apps/Offrecord.app"),
            true
        ));
        // A build from source.
        assert!(!should_offer(
            Path::new("/Users/me/offrecord/target/release/bundle/macos/Offrecord.app"),
            true
        ));
    }
}
