//! Which AI apps started the MCP server, and when.
//!
//! An app can lose its connection without saying so: an update may move or
//! reformat its config, and Offrecord's entry stays in a file nothing reads.
//! So `offrecord-mcp` records the name each app sends when it starts, and
//! Settings → Agents shows when the app last loaded Offrecord. One small file
//! per app name, so apps starting the server at once don't overwrite each
//! other. Local only: a name, a version, the server's path and a time, never
//! what the agent asked.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{fsutil, paths};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientSeen {
    /// The client name the app sends, such as `claude-ai`.
    pub name: String,
    /// The name for people, if the app sends one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub version: String,
    /// The server binary that was started, to tell an old install from the
    /// one the app's config points at now.
    pub server: String,
    pub last_seen_ms: i64,
}

pub fn dir() -> PathBuf {
    paths::app_data_dir().join("mcp-clients")
}

/// Records one start of the server by `seen.name`.
pub fn record(dir: &Path, seen: &ClientSeen) -> io::Result<()> {
    let file = dir.join(format!(
        "{}.json",
        fsutil::sanitize_file_name(&seen.name, 60)
    ));
    fsutil::write_json_atomic(&file, seen)
}

/// Every app that started the server; unreadable files are skipped.
pub fn list(dir: &Path) -> Vec<ClientSeen> {
    files(dir).into_iter().map(|(_, seen)| seen).collect()
}

/// Forgets the apps whose name matches, because their connection changed and
/// an earlier start says nothing about the new one.
pub fn forget(dir: &Path, matches: impl Fn(&str) -> bool) {
    for (file, seen) in files(dir) {
        if matches(&seen.name) {
            let _ = fs::remove_file(file);
        }
    }
}

fn files(dir: &Path) -> Vec<(PathBuf, ClientSeen)> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .filter_map(|p| Some((p.clone(), fsutil::read_json(&p).ok()?)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(name: &str, at: i64) -> ClientSeen {
        ClientSeen {
            name: name.into(),
            title: None,
            version: "1.0".into(),
            server: "/bin/offrecord-mcp".into(),
            last_seen_ms: at,
        }
    }

    #[test]
    fn records_one_file_per_app_and_keeps_the_latest() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("mcp-clients");
        record(&dir, &seen("claude-ai", 1)).unwrap();
        record(&dir, &seen("codex-mcp-client", 2)).unwrap();
        record(&dir, &seen("claude-ai", 3)).unwrap();
        let mut all = list(&dir);
        all.sort_by_key(|s| s.last_seen_ms);
        assert_eq!(all, vec![seen("codex-mcp-client", 2), seen("claude-ai", 3)]);
    }

    #[test]
    fn forget_removes_only_the_matching_app() {
        let tmp = tempfile::tempdir().unwrap();
        record(tmp.path(), &seen("claude-ai", 1)).unwrap();
        record(tmp.path(), &seen("cursor-vscode", 2)).unwrap();
        forget(tmp.path(), |name| name.contains("cursor"));
        assert_eq!(list(tmp.path()), vec![seen("claude-ai", 1)]);
    }

    #[test]
    fn odd_names_stay_inside_the_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("mcp-clients");
        record(&dir, &seen("../../evil/name", 1)).unwrap();
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        assert_eq!(list(&dir)[0].name, "../../evil/name");
    }

    #[test]
    fn a_missing_folder_or_bad_file_is_empty() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(list(&tmp.path().join("none")).is_empty());
        fs::write(tmp.path().join("x.json"), "{oops").unwrap();
        assert!(list(tmp.path()).is_empty());
    }
}
