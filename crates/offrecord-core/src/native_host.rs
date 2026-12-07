//! Registration of `offrecord-host` as a Chrome native messaging host.
//!
//! The binary is copied to a stable location in the app data folder (so moving
//! or updating the app never breaks the browser registration), and a host
//! manifest is written for every Chromium-based browser found on the system.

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
/// Chrome-compatible browsers read.
fn browser_data_dirs() -> Vec<PathBuf> {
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
pub fn install_binary(source: &Path, name: &str) -> io::Result<PathBuf> {
    let bin_dir = paths::bin_dir();
    fs::create_dir_all(&bin_dir)?;
    let file = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    };
    let dest = bin_dir.join(&file);
    if source != dest {
        let tmp = bin_dir.join(format!(".{file}.tmp"));
        fs::copy(source, &tmp)?;
        fs::rename(&tmp, &dest)?;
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
    Ok(Installed { binary, manifests })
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
