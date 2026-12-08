//! Registration of `offrecord-host` as a Chrome native messaging host.
//!
//! The binary is copied to a stable location in the app data folder (so moving
//! or updating the app never breaks the browser registration). On macOS and
//! Linux a host manifest is written into the folder of every Chromium-based
//! browser found on the system; on Windows browsers find hosts through the
//! registry instead, so one manifest in the app data folder is registered
//! under each browser's key.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::{fsutil, paths};

/// Host name used by release builds of the extension.
pub const HOST_NAME: &str = "app.offrecord.host";
/// Host name used by development builds of the extension.
pub const HOST_NAME_DEV: &str = "app.offrecord.host.dev";

/// ID of the extension built from this repository (fixed by the manifest `key`).
pub const EXTENSION_ID: &str = "dliknlimicbmmofejghbldneclgkofel";

#[derive(Debug, Serialize)]
struct HostManifest<'a> {
    name: &'a str,
    description: &'a str,
    path: String,
    #[serde(rename = "type")]
    kind: &'a str,
    allowed_origins: Vec<String>,
}

/// Per-browser "user data" directories whose `NativeMessagingHosts` folder
/// Chrome-compatible browsers read (none on Windows, which uses the registry).
fn browser_data_dirs() -> Vec<PathBuf> {
    #[cfg_attr(windows, allow(unused_mut))]
    let mut out = Vec::new();
    #[cfg(target_os = "macos")]
    if let Some(support) = dirs::data_dir() {
        for rel in [
            "Google/Chrome",
            "Google/Chrome Beta",
            "Google/Chrome Canary",
            "Google/Chrome Dev",
            "Chromium",
            "BraveSoftware/Brave-Browser",
            "Microsoft Edge",
            "Arc/User Data",
            "Vivaldi",
        ] {
            out.push(support.join(rel));
        }
    }
    #[cfg(target_os = "linux")]
    if let Some(config) = dirs::config_dir() {
        for rel in [
            "google-chrome",
            "google-chrome-beta",
            "google-chrome-unstable",
            "chromium",
            "BraveSoftware/Brave-Browser",
            "microsoft-edge",
            "vivaldi",
        ] {
            out.push(config.join(rel));
        }
    }
    out
}

/// Registry keys (under `HKEY_CURRENT_USER`) where Chromium-based browsers on
/// Windows look up native messaging hosts: the default value of
/// `<key>\<host name>` is the path of the host's manifest. Brave and Edge
/// read only their own key, so each browser gets one.
pub const WINDOWS_BROWSER_KEYS: [&str; 4] = [
    r"Software\Google\Chrome\NativeMessagingHosts",
    r"Software\Microsoft\Edge\NativeMessagingHosts",
    r"Software\BraveSoftware\Brave-Browser\NativeMessagingHosts",
    r"Software\Chromium\NativeMessagingHosts",
];

/// Folder of the manifest that the Windows registry keys point at.
fn windows_manifest_dir() -> PathBuf {
    paths::app_data_dir().join("NativeMessagingHosts")
}

/// File name of the host binary for the current platform.
pub fn host_binary_name(dev: bool) -> String {
    let base = if dev {
        "offrecord-host-dev"
    } else {
        "offrecord-host"
    };
    if cfg!(windows) {
        format!("{base}.exe")
    } else {
        base.to_string()
    }
}

/// Copies a helper binary into `<app data>/bin/<name>` (atomically) and
/// clears the macOS quarantine flag. Returns the installed path.
///
/// The copy there may be running (Chrome keeps the host open while the
/// extension is connected, an agent keeps the MCP server open), so an
/// unchanged binary is left alone, and on Windows, which can't replace a
/// running executable, the old copy is moved aside first.
pub fn install_binary(source: &Path, name: &str) -> io::Result<PathBuf> {
    let bin_dir = paths::bin_dir();
    fs::create_dir_all(&bin_dir)?;
    let file = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    };
    let dest = bin_dir.join(&file);
    #[cfg(windows)]
    remove_moved_aside(&bin_dir, &file);
    if source != dest && !same_contents(source, &dest) {
        let tmp = bin_dir.join(format!(".{file}.tmp"));
        fs::copy(source, &tmp)?;
        replace_file(&tmp, &dest)?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&dest, fs::Permissions::from_mode(0o755))?;
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("xattr")
            .args(["-d", "com.apple.quarantine"])
            .arg(&dest)
            .stderr(std::process::Stdio::null())
            .status();
    }
    Ok(dest)
}

/// Whether two files have the same bytes (false if either can't be read).
fn same_contents(a: &Path, b: &Path) -> bool {
    match (fs::metadata(a), fs::metadata(b)) {
        (Ok(ma), Ok(mb)) if ma.len() == mb.len() => {}
        _ => return false,
    }
    matches!((fs::read(a), fs::read(b)), (Ok(x), Ok(y)) if x == y)
}

/// Moves `from` over `to`. Windows refuses to replace an executable that is
/// running but lets it be renamed: the running copy is moved aside and
/// deleted on a later launch, once nothing runs it.
fn replace_file(from: &Path, to: &Path) -> io::Result<()> {
    match fs::rename(from, to) {
        Ok(()) => Ok(()),
        #[cfg(windows)]
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied && to.exists() => {
            let name = to.file_name().unwrap_or_default().to_string_lossy();
            let aside = to.with_file_name(format!(
                ".{name}.{}.{}.old",
                std::process::id(),
                chrono::Utc::now().timestamp_millis()
            ));
            fs::rename(to, &aside)?;
            fs::rename(from, to)
        }
        Err(e) => {
            let _ = fs::remove_file(from);
            Err(e)
        }
    }
}

/// Deletes the copies `replace_file` moved aside; one still running stays.
#[cfg(windows)]
fn remove_moved_aside(dir: &Path, file: &str) {
    let prefix = format!(".{file}.");
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with(&prefix) && name.ends_with(".old") {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// Result of an installation.
#[derive(Debug)]
pub struct Installed {
    pub binary: PathBuf,
    pub manifests: Vec<PathBuf>,
}

/// Copies `source_binary` into `<app data>/bin` and writes host manifests for
/// all installed browsers that allow `extension_ids`.
pub fn install(source_binary: &Path, extension_ids: &[&str], dev: bool) -> io::Result<Installed> {
    let file = host_binary_name(dev);
    let binary = install_binary(source_binary, file.trim_end_matches(".exe"))?;

    let name = if dev { HOST_NAME_DEV } else { HOST_NAME };
    let manifest = HostManifest {
        name,
        description: "Offrecord: saves meeting recordings from the browser extension",
        path: binary.display().to_string(),
        kind: "stdio",
        allowed_origins: extension_ids
            .iter()
            .map(|id| format!("chrome-extension://{id}/"))
            .collect(),
    };

    let mut manifests = Vec::new();
    for data_dir in browser_data_dirs() {
        if !data_dir.is_dir() {
            continue;
        }
        let path = data_dir
            .join("NativeMessagingHosts")
            .join(format!("{name}.json"));
        fsutil::write_json_atomic(&path, &manifest)?;
        manifests.push(path);
    }
    if cfg!(windows) {
        let path = windows_manifest_dir().join(format!("{name}.json"));
        fsutil::write_json_atomic(&path, &manifest)?;
        register_windows(name, &path)?;
        manifests.push(path);
    }
    Ok(Installed { binary, manifests })
}

/// Points every browser's registry key for `name` at the manifest. Keys
/// are written whether or not the browser is installed: a browser installed
/// later finds the host too.
#[cfg(windows)]
fn register_windows(name: &str, manifest: &Path) -> io::Result<()> {
    register_windows_under(&WINDOWS_BROWSER_KEYS, name, manifest)
}

#[cfg(not(windows))]
fn register_windows(_name: &str, _manifest: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(windows)]
fn register_windows_under(parents: &[&str], name: &str, manifest: &Path) -> io::Result<()> {
    let value = manifest.to_string_lossy();
    for parent in parents {
        let key = windows_registry::CURRENT_USER.create(format!(r"{parent}\{name}"))?;
        key.set_string("", &*value)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_names_follow_chrome_rules() {
        for name in [HOST_NAME, HOST_NAME_DEV] {
            assert!(
                name.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.' || c == '_')
            );
        }
        assert_eq!(EXTENSION_ID.len(), 32);
        assert!(EXTENSION_ID.chars().all(|c| ('a'..='p').contains(&c)));
    }

    #[test]
    fn same_contents_compares_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b, c) = (
            dir.path().join("a"),
            dir.path().join("b"),
            dir.path().join("c"),
        );
        fs::write(&a, b"host v1").unwrap();
        fs::write(&b, b"host v1").unwrap();
        fs::write(&c, b"host v2").unwrap();
        assert!(same_contents(&a, &b));
        assert!(!same_contents(&a, &c));
        assert!(!same_contents(&a, &dir.path().join("missing")));
    }

    #[test]
    fn windows_keys_are_per_browser_host_folders() {
        for key in WINDOWS_BROWSER_KEYS {
            assert!(key.starts_with(r"Software\"), "{key}");
            assert!(key.ends_with(r"\NativeMessagingHosts"), "{key}");
        }
    }

    /// Writes the keys under a scratch parent instead of the browsers' own.
    #[cfg(windows)]
    #[test]
    fn registers_the_manifest_in_the_registry() {
        let parent = format!(r"Software\OffrecordTest\{}", std::process::id());
        let manifest = Path::new(r"C:\Offrecord test\app.offrecord.host.json");
        register_windows_under(&[parent.as_str()], HOST_NAME, manifest).unwrap();
        let key = windows_registry::CURRENT_USER
            .open(format!(r"{parent}\{HOST_NAME}"))
            .unwrap();
        let value = key.get_string("").unwrap();
        let _ = windows_registry::CURRENT_USER.remove_tree(r"Software\OffrecordTest");
        assert_eq!(value, manifest.to_string_lossy());
    }

    #[test]
    fn manifest_json_shape() {
        let m = HostManifest {
            name: HOST_NAME,
            description: "d",
            path: "/x/offrecord-host".into(),
            kind: "stdio",
            allowed_origins: vec![format!("chrome-extension://{EXTENSION_ID}/")],
        };
        let v = serde_json::to_value(&m).unwrap();
        assert_eq!(v["type"], "stdio");
        assert_eq!(
            v["allowed_origins"][0],
            "chrome-extension://dliknlimicbmmofejghbldneclgkofel/"
        );
    }
}
