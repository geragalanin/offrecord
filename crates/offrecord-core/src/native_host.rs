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

/// Result of an installation.
#[derive(Debug)]
pub struct Installed {
    pub binary: PathBuf,
    pub manifests: Vec<PathBuf>,
}

/// Copies `source_binary` into `<app data>/bin` and writes host manifests for
/// all installed browsers that allow `extension_ids`.
pub fn install(source_binary: &Path, extension_ids: &[&str], dev: bool) -> io::Result<Installed> {
    let bin_dir = paths::bin_dir();
    fs::create_dir_all(&bin_dir)?;
    let binary = bin_dir.join(host_binary_name(dev));
    if source_binary != binary {
        // Copy to a temp name and rename, so a running host is never truncated.
        let tmp = bin_dir.join(format!(".{}.tmp", host_binary_name(dev)));
        fs::copy(source_binary, &tmp)?;
        fs::rename(&tmp, &binary)?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o755))?;
    }
    #[cfg(target_os = "macos")]
    {
        // A copied download keeps its quarantine flag; Chrome would be blocked
        // from launching it.
        let _ = std::process::Command::new("xattr")
            .args(["-d", "com.apple.quarantine"])
            .arg(&binary)
            .stderr(std::process::Stdio::null())
            .status();
    }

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
