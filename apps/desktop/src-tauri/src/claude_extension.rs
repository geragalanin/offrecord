//! The Claude Desktop extension (`.mcpb`) that connects Claude to Offrecord.
//!
//! A server listed in `claude_desktop_config.json` shows up in Claude as an
//! unnamed "Local dev" entry and needs a restart. An extension has our name
//! and icon, is confirmed in Claude's own window and starts at once, and
//! Offrecord doesn't touch Claude's settings. The package has no copy of the
//! server: it starts the one the app installs and keeps up to date.

use std::fs;
use std::io::{self, Cursor, Write};
use std::path::{Path, PathBuf};

use offrecord_core::{fsutil, mcp_tools, paths};
use serde_json::{Value, json};
use zip::write::SimpleFileOptions;

const NAME: &str = "offrecord";
const AUTHOR: &str = "Offrecord";
/// Claude builds this from the package type, author and name, so changing
/// either would install a second extension next to the old one.
const ID: &str = "local.mcpb.offrecord.offrecord";
const REPOSITORY: &str = "https://github.com/geragalanin/offrecord";
/// Fills its square like other apps' icons; the app icon has a margin.
const ICON: &[u8] = include_bytes!("../../../extension/public/icon/128.png");
/// The manifest format needs a file here; Claude starts `mcp_config.command`.
const ENTRY_POINT: &str = "server/offrecord-mcp.txt";

#[derive(Debug, PartialEq, Eq)]
pub struct Installed {
    /// The server the extension starts.
    pub command: String,
    /// The switch on the extension's page in Claude.
    pub enabled: bool,
}

fn manifest(command: &str, version: &str) -> Value {
    let platform = match std::env::consts::OS {
        "macos" => "darwin",
        "windows" => "win32",
        other => other,
    };
    let tools: Vec<Value> = mcp_tools::TOOLS
        .iter()
        .map(|(name, description)| json!({ "name": name, "description": description }))
        .collect();
    json!({
        "manifest_version": "0.3",
        "name": NAME,
        "display_name": "Offrecord",
        "version": version,
        "description": "Search, read and tag the meetings you recorded with Offrecord. Runs on this computer and changes nothing but tags.",
        "author": { "name": AUTHOR, "url": REPOSITORY },
        "repository": { "type": "git", "url": REPOSITORY },
        "icon": "icon.png",
        "server": {
            "type": "binary",
            "entry_point": ENTRY_POINT,
            "mcp_config": { "command": command, "args": [], "env": {} }
        },
        "tools": tools,
        "compatibility": { "platforms": [platform] }
    })
}

/// The `.mcpb` file: a zip with the manifest and the icon.
fn package(command: &str, version: &str) -> io::Result<Vec<u8>> {
    let manifest = serde_json::to_vec_pretty(&manifest(command, version))?;
    let note = format!(
        "Claude starts the server the Offrecord app installs and updates:\n{command}\n\
         This extension has no copy of it.\n"
    );
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let stored = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (name, bytes) in [
        ("manifest.json", manifest.as_slice()),
        ("icon.png", ICON),
        (ENTRY_POINT, note.as_bytes()),
    ] {
        zip.start_file(name, stored)?;
        zip.write_all(bytes)?;
    }
    Ok(zip.finish()?.into_inner())
}

/// Writes the extension for the server at `command` and returns its path.
pub fn write(command: &str) -> Result<PathBuf, String> {
    let file = paths::app_data_dir().join("Offrecord.mcpb");
    package(command, env!("CARGO_PKG_VERSION"))
        .and_then(|bytes| fsutil::write_atomic(&file, &bytes))
        .map_err(|e| format!("Can't write the Claude extension: {e}"))?;
    Ok(file)
}

/// Opens the extension in Claude, which asks whether to install it.
pub fn open(file: &Path) -> Result<(), String> {
    // By bundle id: another app may have claimed .mcpb files.
    #[cfg(target_os = "macos")]
    let opened = std::process::Command::new("/usr/bin/open")
        .args(["-b", "com.anthropic.claudefordesktop"])
        .arg(file)
        .output()
        .is_ok_and(|o| o.status.success());
    #[cfg(not(target_os = "macos"))]
    let opened = tauri_plugin_opener::open_path(file, None::<&str>).is_ok();
    if opened {
        Ok(())
    } else {
        Err("Claude didn't open the extension.".into())
    }
}

/// The installed extension, read from Claude's data folder.
pub fn installed(claude_dir: &Path) -> Option<Installed> {
    let file = claude_dir
        .join("Claude Extensions")
        .join(ID)
        .join("manifest.json");
    let manifest: Value = serde_json::from_slice(&fs::read(file).ok()?).ok()?;
    let command = manifest
        .pointer("/server/mcp_config/command")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let settings = claude_dir
        .join("Claude Extensions Settings")
        .join(format!("{ID}.json"));
    let enabled = fs::read(settings)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .and_then(|v| v.get("isEnabled").and_then(Value::as_bool))
        .unwrap_or(true);
    Some(Installed {
        command: command.to_string(),
        enabled,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    const CMD: &str = "/Users/me/Library/Application Support/Offrecord/bin/offrecord-mcp";

    /// Unpacks the extension the way Claude does.
    fn install(claude_dir: &Path, command: &str) -> PathBuf {
        let mut zip =
            zip::ZipArchive::new(Cursor::new(package(command, "1.2.3").unwrap())).unwrap();
        let dir = claude_dir.join("Claude Extensions").join(ID);
        zip.extract(&dir).unwrap();
        dir
    }

    #[test]
    fn package_has_the_files_the_manifest_names() {
        let mut zip = zip::ZipArchive::new(Cursor::new(package(CMD, "1.2.3").unwrap())).unwrap();
        let mut text = String::new();
        zip.by_name("manifest.json")
            .unwrap()
            .read_to_string(&mut text)
            .unwrap();
        let manifest: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(manifest["version"], "1.2.3");
        assert_eq!(manifest["server"]["mcp_config"]["command"], CMD);
        assert_eq!(
            manifest["tools"].as_array().unwrap().len(),
            mcp_tools::TOOLS.len()
        );
        for file in [&manifest["icon"], &manifest["server"]["entry_point"]] {
            assert!(zip.by_name(file.as_str().unwrap()).is_ok(), "{file}");
        }
    }

    #[test]
    fn id_follows_the_author_and_name() {
        assert_eq!(ID, format!("local.mcpb.{}.{NAME}", AUTHOR.to_lowercase()));
    }

    #[test]
    fn installed_reads_the_command_and_the_switch() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(installed(dir.path()), None);
        // A Windows path checks that the manifest escapes it.
        let command = r"C:\Users\me\AppData\Roaming\Offrecord\bin\offrecord-mcp.exe";
        install(dir.path(), command);
        let on = Installed {
            command: command.into(),
            enabled: true,
        };
        assert_eq!(installed(dir.path()), Some(on));
        let settings = dir.path().join("Claude Extensions Settings");
        fs::create_dir(&settings).unwrap();
        fs::write(
            settings.join(format!("{ID}.json")),
            r#"{"isEnabled":false}"#,
        )
        .unwrap();
        assert!(!installed(dir.path()).unwrap().enabled);
    }

    #[test]
    fn a_broken_manifest_is_not_an_extension() {
        let dir = tempfile::tempdir().unwrap();
        let ext = install(dir.path(), CMD);
        fs::write(ext.join("manifest.json"), "{oops").unwrap();
        assert_eq!(installed(dir.path()), None);
    }
}
