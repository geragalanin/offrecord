//! Connects AI apps to the Offrecord MCP server.
//!
//! Claude Desktop installs an extension (`claude_extension.rs`). ChatGPT and
//! Codex (one shared config) and Cursor read their MCP servers from a config
//! file at startup, so Offrecord adds itself to that file when the user
//! clicks Connect; for Claude Desktop its config file is the fallback. These
//! files also hold the apps' own settings: the edit changes only the
//! `offrecord` entry, keeps every other key in its place and byte for byte,
//! and refuses to touch a file it can't parse. Claude Code rewrites
//! `~/.claude.json` all the time, so for it the app only reads the file and
//! gives the `claude mcp add` command, which goes through Claude Code's own
//! locking.

use std::cmp::Reverse;
use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use chrono::Utc;
use indexmap::IndexMap;
use offrecord_core::{fsutil, mcp_clients};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use toml_edit::{DocumentMut, Item, Table};

use crate::claude_extension;

/// The name agents list the server under.
pub const SERVER_NAME: &str = "offrecord";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClientId {
    ClaudeDesktop,
    ClaudeCode,
    Codex,
    Cursor,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Format {
    Json,
    Toml,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Connection {
    Connected,
    /// Listed, but with another command (an older install, a dev build).
    Outdated,
    NotConnected,
}

#[derive(Debug, Serialize)]
pub struct AgentClient {
    id: ClientId,
    name: &'static str,
    config_path: String,
    /// Offrecord can edit the config itself; otherwise the UI gives a command.
    can_connect: bool,
    /// The app has run on this computer (its config folder exists).
    found: bool,
    connection: Connection,
    /// The config exists but couldn't be read; Offrecord leaves it alone.
    error: Option<String>,
    /// When the app last started this server (`offrecord_core::mcp_clients`).
    last_seen_ms: Option<i64>,
    /// Connect opens the app's own install window instead of editing the
    /// config (Claude Desktop's extension).
    installer: bool,
    /// Claude Desktop has the extension.
    extension: bool,
    /// The config file lists Offrecord, with any command.
    in_config: bool,
    /// Switched off in the app: Claude's extension page or the MCPs page of
    /// ChatGPT, which keep the entry.
    off: bool,
}

/// Offrecord as an app's config lists it.
#[derive(Debug, PartialEq, Eq)]
struct Entry {
    /// Empty when the entry has none.
    command: String,
    enabled: bool,
}

const CLIENTS: [ClientId; 4] = [
    ClientId::ClaudeDesktop,
    ClientId::ClaudeCode,
    ClientId::Codex,
    ClientId::Cursor,
];

impl ClientId {
    fn name(self) -> &'static str {
        match self {
            Self::ClaudeDesktop => "Claude Desktop",
            Self::ClaudeCode => "Claude Code",
            // The ChatGPT desktop app, the Codex CLI and the IDE extension
            // share `~/.codex/config.toml`.
            Self::Codex => "ChatGPT and Codex",
            Self::Cursor => "Cursor",
        }
    }

    fn format(self) -> Format {
        match self {
            Self::Codex => Format::Toml,
            _ => Format::Json,
        }
    }

    fn can_connect(self) -> bool {
        self != Self::ClaudeCode
    }

    /// Without the config folder the app is missing, or keeps its settings
    /// somewhere else now: a new file there would show "Connected" for a
    /// file nothing reads, so Connect refuses and the UI gives manual steps.
    /// `~/.claude.json` sits in the home folder, so for Claude Code only the
    /// file itself counts.
    fn found(self, path: &Path) -> bool {
        path.is_file() || (self != Self::ClaudeCode && path.parent().is_some_and(Path::is_dir))
    }

    fn config_path(self) -> PathBuf {
        let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
        let env_dir = |name: &str| std::env::var_os(name).map(PathBuf::from);
        match self {
            // ~/Library/Application Support, %APPDATA% or ~/.config.
            Self::ClaudeDesktop => dirs::config_dir()
                .unwrap_or_else(|| home.clone())
                .join("Claude")
                .join("claude_desktop_config.json"),
            Self::ClaudeCode => env_dir("CLAUDE_CONFIG_DIR")
                .unwrap_or(home)
                .join(".claude.json"),
            Self::Codex => env_dir("CODEX_HOME")
                .unwrap_or_else(|| home.join(".codex"))
                .join("config.toml"),
            Self::Cursor => home.join(".cursor").join("mcp.json"),
        }
    }
}

/// The row for the name an app sends when it starts the server. Matched by
/// part of the name: apps rename their clients (`claude-ai`, `claude-code`,
/// `codex-mcp-client`, `cursor-vscode`), and the ChatGPT app runs Codex's.
/// Claude Desktop also starts the server as `local-agent-mode-<server>`.
/// Names other apps send: <https://github.com/apify/mcp-client-capabilities>.
pub fn client_for(name: &str) -> Option<ClientId> {
    let name = name.to_lowercase();
    let has = |part: &str| name.contains(part);
    if has("claude-code") || has("claude code") {
        Some(ClientId::ClaudeCode)
    } else if has("claude") || has("local-agent-mode") {
        Some(ClientId::ClaudeDesktop)
    } else if has("codex") || has("chatgpt") || has("openai") {
        Some(ClientId::Codex)
    } else if has("cursor") {
        Some(ClientId::Cursor)
    } else {
        None
    }
}

/// When each app last started the server at `command`; a start of another
/// copy (an older install) doesn't show that the current entry works.
fn last_seen(seen: &[mcp_clients::ClientSeen], id: ClientId, command: &str) -> Option<i64> {
    seen.iter()
        .filter(|s| client_for(&s.name) == Some(id) && s.server == command)
        .map(|s| s.last_seen_ms)
        .max()
}

/// An app without a row of its own that loads Offrecord. Set up by hand or by
/// the app's agent, so its start of the server is all we know about it.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct OtherAgent {
    name: String,
    last_seen_ms: i64,
}

/// How long such an app stays listed: nothing tells us that Offrecord was
/// removed from it, only that it stopped loading it.
const OTHERS_FOR_MS: i64 = 30 * 24 * 3_600_000;

/// Apps without a row that started the server at `command`, the latest first.
pub fn others(command: &str) -> Vec<OtherAgent> {
    let seen = mcp_clients::list(&mcp_clients::dir());
    others_among(seen, command, Utc::now().timestamp_millis())
}

fn others_among(
    mut seen: Vec<mcp_clients::ClientSeen>,
    command: &str,
    now_ms: i64,
) -> Vec<OtherAgent> {
    seen.retain(|s| {
        client_for(&s.name).is_none()
            && s.server == command
            && now_ms - s.last_seen_ms < OTHERS_FOR_MS
    });
    seen.sort_by_key(|s| Reverse(s.last_seen_ms));
    // An app can send several names (`Windsurf`, `windsurf-client`).
    let mut listed = HashSet::new();
    seen.iter()
        .map(|s| OtherAgent {
            name: name_for_people(s),
            last_seen_ms: s.last_seen_ms,
        })
        .filter(|app| !app.name.is_empty() && listed.insert(app.name.to_lowercase()))
        .collect()
}

/// The title the app sends, or its name without the technical ending that
/// many have (`gemini-cli-mcp-client`).
fn name_for_people(seen: &mcp_clients::ClientSeen) -> String {
    let title = seen.title.as_deref().unwrap_or_default().trim();
    if !title.is_empty() {
        return title.to_string();
    }
    let name = seen.name.trim();
    // ASCII only, so the lengths stay the same.
    let lower = name.to_ascii_lowercase();
    ["-mcp-client", "-client"]
        .iter()
        .find_map(|ending| lower.strip_suffix(ending))
        .filter(|rest| !rest.is_empty())
        .map_or(name, |rest| &name[..rest.len()])
        .to_string()
}

/// Every supported app with whether it lists `command` as the Offrecord server.
pub fn clients(command: &str) -> Vec<AgentClient> {
    let seen = mcp_clients::list(&mcp_clients::dir());
    CLIENTS
        .iter()
        .map(|&id| {
            let path = id.config_path();
            let last_seen_ms = last_seen(&seen, id, command);
            client_at(id, &path, command, last_seen_ms)
        })
        .collect()
}

fn client_at(id: ClientId, path: &Path, command: &str, last_seen_ms: Option<i64>) -> AgentClient {
    let listed = read_entry(path, id.format());
    let in_config = matches!(listed, Ok(Some(_)));
    let installed = match id {
        ClientId::ClaudeDesktop => path.parent().and_then(claude_extension::installed),
        _ => None,
    };
    let extension = installed.is_some();
    let (entry, error) = match (installed, listed) {
        // The config file no longer matters, readable or not.
        (Some(e), _) => {
            let entry = Entry {
                command: e.command,
                enabled: e.enabled,
            };
            (Some(entry), None)
        }
        (None, Ok(entry)) => (entry, None),
        (None, Err(e)) => (None, Some(e)),
    };
    AgentClient {
        id,
        name: id.name(),
        config_path: path.display().to_string(),
        can_connect: id.can_connect(),
        found: id.found(path),
        connection: connection(entry.as_ref(), command),
        error,
        last_seen_ms,
        // Claude opens .mcpb files on macOS and Windows.
        installer: id == ClientId::ClaudeDesktop && cfg!(any(target_os = "macos", windows)),
        extension,
        in_config,
        off: entry.is_some_and(|e| !e.enabled),
    }
}

/// Adds Offrecord to the app's config, or points the entry at `command`.
pub fn connect(id: ClientId, command: &str) -> Result<(), String> {
    if !id.can_connect() {
        return Err(format!("{} is connected with a command.", id.name()));
    }
    let path = id.config_path();
    if !id.found(&path) {
        return Err(format!("Can't find {} on this computer.", id.name()));
    }
    connect_at(&path, id.format(), command)?;
    // The app has to load the new entry before "Last loaded" means anything.
    mcp_clients::forget(&mcp_clients::dir(), |name| client_for(name) == Some(id));
    Ok(())
}

fn connect_at(path: &Path, format: Format, command: &str) -> Result<(), String> {
    let wanted = Some(Entry {
        command: command.to_string(),
        enabled: true,
    });
    edit(path, format, &wanted, |text| match format {
        Format::Json => json_connect(text, command).map(Some),
        Format::Toml => toml_connect(text, command).map(Some),
    })
}

/// Removes Offrecord from the app's config; other servers stay.
pub fn disconnect(id: ClientId) -> Result<(), String> {
    if !id.can_connect() {
        return Err(format!("{} is changed with a command.", id.name()));
    }
    disconnect_at(&id.config_path(), id.format())?;
    mcp_clients::forget(&mcp_clients::dir(), |name| client_for(name) == Some(id));
    Ok(())
}

fn disconnect_at(path: &Path, format: Format) -> Result<(), String> {
    edit(path, format, &None, |text| match format {
        Format::Json => json_disconnect(text),
        Format::Toml => toml_disconnect(text),
    })
}

/// Cursor's own install link: Cursor shows the server and asks to add it,
/// which keeps working however Cursor stores its settings.
pub fn cursor_install_link(command: &str) -> String {
    use base64::Engine;
    let config = serde_json::json!({ "command": command }).to_string();
    let encoded: String = base64::engine::general_purpose::STANDARD
        .encode(config)
        .chars()
        .map(|c| match c {
            '+' => "%2B".to_string(),
            '/' => "%2F".to_string(),
            '=' => "%3D".to_string(),
            c => c.to_string(),
        })
        .collect();
    format!("cursor://anysphere.cursor-deeplink/mcp/install?name={SERVER_NAME}&config={encoded}")
}

fn connection(entry: Option<&Entry>, command: &str) -> Connection {
    match entry {
        None => Connection::NotConnected,
        Some(e) if e.command == command => Connection::Connected,
        Some(_) => Connection::Outdated,
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// The file's text, or `None` when it doesn't exist yet.
fn read_text(path: &Path) -> Result<Option<String>, String> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("Can't read {}: {e}", file_name(path))),
    }
}

fn parse_entry(text: &str, format: Format) -> Result<Option<Entry>, String> {
    match format {
        Format::Json => json_entry(text),
        Format::Toml => toml_entry(text),
    }
}

fn read_entry(path: &Path, format: Format) -> Result<Option<Entry>, String> {
    match read_text(path)? {
        Some(text) => parse_entry(&text, format).map_err(|e| format!("{} {e}", file_name(path))),
        None => Ok(None),
    }
}

/// Rewrites the config through `change`, which returns `None` for no change.
/// Checks that it lists `wanted` twice: before replacing the user's file, and
/// on disk afterwards, because that is what the app will read.
fn edit(
    path: &Path,
    format: Format,
    wanted: &Option<Entry>,
    change: impl FnOnce(&str) -> Result<Option<String>, String>,
) -> Result<(), String> {
    // Write through a symlink (dotfiles setups link these files) so the link stays.
    let target = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let text = read_text(&target)?.unwrap_or_default();
    let Some(new) = change(&text).map_err(|e| format!("{} {e}", file_name(path)))? else {
        return Ok(());
    };
    if parse_entry(&new, format).as_ref() != Ok(wanted) {
        return Err(format!("Can't change {} safely.", file_name(path)));
    }
    fsutil::write_atomic_keeping_mode(&target, new.as_bytes())
        .map_err(|e| format!("Can't write {}: {e}", file_name(path)))?;
    if read_entry(path, format).as_ref() != Ok(wanted) {
        return Err(format!("{} didn't keep the change.", file_name(path)));
    }
    Ok(())
}

// ---------- JSON: `{"mcpServers": {"offrecord": {"command": ...}}}` ----------

const JSON_KEY: &str = "mcpServers";

/// A JSON object whose values stay as written, so rewriting the file keeps
/// the keys in order and everything but the edited entry as it was.
type RawObject = IndexMap<String, Box<RawValue>>;

#[derive(Serialize)]
#[serde(untagged)]
enum Node {
    Raw(Box<RawValue>),
    Object(IndexMap<String, Node>),
}

fn json_object(text: &str) -> Result<RawObject, String> {
    if text.trim().is_empty() {
        return Ok(RawObject::new());
    }
    serde_json::from_str(text).map_err(|e| format!("isn't a JSON object: {e}"))
}

fn json_servers(root: &RawObject) -> Result<RawObject, String> {
    match root.get(JSON_KEY) {
        Some(raw) => serde_json::from_str(raw.get())
            .map_err(|_| format!("has a \"{JSON_KEY}\" that isn't an object")),
        None => Ok(RawObject::new()),
    }
}

fn json_render(
    original: &str,
    root: RawObject,
    servers: IndexMap<String, Node>,
) -> Result<String, String> {
    let mut out: IndexMap<String, Node> =
        root.into_iter().map(|(k, v)| (k, Node::Raw(v))).collect();
    // `insert` keeps the key's position when it is already there.
    out.insert(JSON_KEY.to_string(), Node::Object(servers));
    let mut text = serde_json::to_string_pretty(&out).map_err(|e| e.to_string())?;
    // Keep the file's ending: Claude Desktop writes its config without one.
    if original.trim().is_empty() || original.ends_with('\n') {
        text.push('\n');
    }
    Ok(text)
}

fn raw_servers(servers: RawObject) -> IndexMap<String, Node> {
    servers
        .into_iter()
        .map(|(k, v)| (k, Node::Raw(v)))
        .collect()
}

fn json_entry(text: &str) -> Result<Option<Entry>, String> {
    if text.trim().is_empty() {
        return Ok(None);
    }
    let value: serde_json::Value =
        serde_json::from_str(text).map_err(|e| format!("isn't valid JSON: {e}"))?;
    Ok(value
        .get(JSON_KEY)
        .and_then(|s| s.get(SERVER_NAME))
        .map(|entry| Entry {
            command: entry
                .get("command")
                .and_then(|c| c.as_str())
                .unwrap_or_default()
                .to_string(),
            enabled: true,
        }))
}

fn json_connect(text: &str, command: &str) -> Result<String, String> {
    let root = json_object(text)?;
    let mut servers = raw_servers(json_servers(&root)?);
    let command = RawValue::from_string(serde_json::to_string(command).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    let entry = IndexMap::from([("command".to_string(), Node::Raw(command))]);
    servers.insert(SERVER_NAME.to_string(), Node::Object(entry));
    json_render(text, root, servers)
}

fn json_disconnect(text: &str) -> Result<Option<String>, String> {
    let root = json_object(text)?;
    let mut servers = json_servers(&root)?;
    if servers.shift_remove(SERVER_NAME).is_none() {
        return Ok(None);
    }
    json_render(text, root, raw_servers(servers)).map(Some)
}

// ---------- TOML (Codex): `[mcp_servers.offrecord] command = ...` ----------

const TOML_KEY: &str = "mcp_servers";

fn toml_doc(text: &str) -> Result<DocumentMut, String> {
    text.parse()
        .map_err(|e: toml_edit::TomlError| format!("isn't valid TOML: {}", e.message()))
}

fn toml_entry(text: &str) -> Result<Option<Entry>, String> {
    let doc = toml_doc(text)?;
    Ok(doc
        .get(TOML_KEY)
        .and_then(|s| s.get(SERVER_NAME))
        .map(|entry| Entry {
            command: entry
                .get("command")
                .and_then(|c| c.as_str())
                .unwrap_or_default()
                .to_string(),
            enabled: entry
                .get("enabled")
                .and_then(|e| e.as_bool())
                .unwrap_or(true),
        }))
}

fn toml_connect(text: &str, command: &str) -> Result<String, String> {
    let mut doc = toml_doc(text)?;
    let servers = doc.entry(TOML_KEY).or_insert_with(|| {
        // Only `[mcp_servers.offrecord]` is written, not an empty `[mcp_servers]`.
        let mut t = Table::new();
        t.set_implicit(true);
        Item::Table(t)
    });
    let servers = servers
        .as_table_like_mut()
        .ok_or_else(|| format!("has a \"{TOML_KEY}\" that isn't a table"))?;
    match servers.get_mut(SERVER_NAME) {
        // Keep the entry where it is; drop the args and env of another command,
        // and a switch that is off.
        Some(Item::Table(entry)) => {
            entry.clear();
            entry.insert("command", toml_edit::value(command));
        }
        _ => {
            let mut entry = Table::new();
            entry.insert("command", toml_edit::value(command));
            servers.insert(SERVER_NAME, Item::Table(entry));
        }
    }
    Ok(doc.to_string())
}

fn toml_disconnect(text: &str) -> Result<Option<String>, String> {
    let mut doc = toml_doc(text)?;
    let removed = doc
        .get_mut(TOML_KEY)
        .and_then(|s| s.as_table_like_mut())
        .and_then(|s| s.remove(SERVER_NAME));
    Ok(removed.map(|_| doc.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn json_command(text: &str) -> Result<Option<String>, String> {
        Ok(json_entry(text)?.map(|e| e.command))
    }

    fn toml_command(text: &str) -> Result<Option<String>, String> {
        Ok(toml_entry(text)?.map(|e| e.command))
    }

    fn read_command(path: &Path, format: Format) -> Result<Option<String>, String> {
        Ok(read_entry(path, format)?.map(|e| e.command))
    }

    const CMD: &str = "/Users/me/Library/Application Support/Offrecord/bin/offrecord-mcp";

    const CLAUDE: &str = r#"{
  "mcpServers": {
    "files": {
      "command": "npx",
      "args": ["-y", "files-mcp"]
    }
  },
  "coworkUserFilesPath": "/Users/me/Claude",
  "preferences": {
    "menuBarEnabled": false,
    "allowed": [
      "https://b.example",
      "https://a.example"
    ]
  }
}
"#;

    #[test]
    fn json_connect_changes_only_the_entry() {
        let out = json_connect(CLAUDE, CMD).unwrap();
        let expected = CLAUDE.replace(
            "      \"args\": [\"-y\", \"files-mcp\"]\n    }\n",
            &format!(
                "      \"args\": [\"-y\", \"files-mcp\"]\n    }},\n    \"offrecord\": {{\n      \"command\": \"{CMD}\"\n    }}\n"
            ),
        );
        assert_eq!(out, expected);
        assert_eq!(json_command(&out).unwrap().as_deref(), Some(CMD));
    }

    #[test]
    fn json_connect_twice_is_the_same_file() {
        let once = json_connect(CLAUDE, CMD).unwrap();
        assert_eq!(json_connect(&once, CMD).unwrap(), once);
    }

    #[test]
    fn json_connect_replaces_another_command_in_place() {
        let old = json_connect(CLAUDE, "/old/offrecord-mcp").unwrap();
        assert_eq!(
            json_command(&old).unwrap().as_deref(),
            Some("/old/offrecord-mcp")
        );
        assert_eq!(
            json_connect(&old, CMD).unwrap(),
            json_connect(CLAUDE, CMD).unwrap()
        );
    }

    #[test]
    fn json_connect_creates_the_file_and_the_servers_key() {
        let out = json_connect("", CMD).unwrap();
        assert_eq!(
            out,
            format!(
                "{{\n  \"mcpServers\": {{\n    \"offrecord\": {{\n      \"command\": \"{CMD}\"\n    }}\n  }}\n}}\n"
            )
        );
        let out = json_connect("{\"theme\": \"dark\"}", CMD).unwrap();
        assert!(out.starts_with("{\n  \"theme\": \"dark\",\n  \"mcpServers\": {"));
    }

    #[test]
    fn json_keeps_a_missing_final_newline() {
        let bare = CLAUDE.trim_end();
        let out = json_connect(bare, CMD).unwrap();
        assert!(out.ends_with('}'));
        assert_eq!(json_disconnect(&out).unwrap().as_deref(), Some(bare));
    }

    #[test]
    fn json_escapes_the_command() {
        let out = json_connect("", r#"C:\Users\me\offrecord-mcp.exe"#).unwrap();
        assert_eq!(
            json_command(&out).unwrap().as_deref(),
            Some(r#"C:\Users\me\offrecord-mcp.exe"#)
        );
    }

    #[test]
    fn json_disconnect_restores_the_file() {
        let connected = json_connect(CLAUDE, CMD).unwrap();
        assert_eq!(
            json_disconnect(&connected).unwrap().as_deref(),
            Some(CLAUDE)
        );
        assert_eq!(json_disconnect(CLAUDE).unwrap(), None);
        assert_eq!(json_disconnect("").unwrap(), None);
    }

    #[test]
    fn json_refuses_what_it_cannot_parse() {
        assert!(json_connect("{\"mcpServers\": ", CMD).is_err());
        assert!(json_connect("[1, 2]", CMD).is_err());
        assert!(json_connect("{\"mcpServers\": []}", CMD).is_err());
        assert!(json_command("{oops").is_err());
    }

    #[test]
    fn json_command_reads_entries_without_a_command() {
        assert_eq!(json_command(CLAUDE).unwrap(), None);
        assert_eq!(json_command("").unwrap(), None);
        let url = r#"{"mcpServers": {"offrecord": {"url": "http://127.0.0.1:1/mcp"}}}"#;
        assert_eq!(json_command(url).unwrap().as_deref(), Some(""));
    }

    const CODEX: &str = r#"model = "gpt-5"

[projects."/Users/me/code"]
trust_level = "trusted"

[mcp_servers.files]
command = "npx"
args = ["-y", "files-mcp"]
"#;

    #[test]
    fn toml_connect_appends_the_entry() {
        let out = toml_connect(CODEX, CMD).unwrap();
        assert_eq!(
            out,
            format!("{CODEX}\n[mcp_servers.offrecord]\ncommand = \"{CMD}\"\n")
        );
        assert_eq!(toml_command(&out).unwrap().as_deref(), Some(CMD));
        assert_eq!(toml_connect(&out, CMD).unwrap(), out);
    }

    #[test]
    fn toml_connect_creates_the_file() {
        let out = toml_connect("", CMD).unwrap();
        assert_eq!(
            out,
            format!("[mcp_servers.offrecord]\ncommand = \"{CMD}\"\n")
        );
    }

    #[test]
    fn toml_connect_replaces_another_command_in_place() {
        let old = "[mcp_servers.offrecord]\ncommand = \"/old\"\nargs = [\"x\"]\n\n[other]\na = 1\n";
        let out = toml_connect(old, CMD).unwrap();
        assert_eq!(
            out,
            format!("[mcp_servers.offrecord]\ncommand = \"{CMD}\"\n\n[other]\na = 1\n")
        );
    }

    #[test]
    fn toml_disconnect_restores_the_file() {
        let connected = toml_connect(CODEX, CMD).unwrap();
        let back = toml_disconnect(&connected).unwrap().unwrap();
        assert_eq!(back.trim_end(), CODEX.trim_end());
        assert_eq!(toml_disconnect(CODEX).unwrap(), None);
    }

    #[test]
    fn toml_refuses_what_it_cannot_parse() {
        assert!(toml_connect("model = ", CMD).is_err());
        assert!(toml_connect("mcp_servers = 3", CMD).is_err());
        assert!(toml_command("[oops").is_err());
    }

    #[test]
    fn a_server_switched_off_in_codex_is_off_until_connected_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let off = format!("[mcp_servers.offrecord]\ncommand = \"{CMD}\"\nenabled = false\n");
        fs::write(&path, off).unwrap();
        let row = || client_at(ClientId::Codex, &path, CMD, None);
        assert_eq!((row().connection, row().off), (Connection::Connected, true));
        connect_at(&path, Format::Toml, CMD).unwrap();
        assert_eq!(
            (row().connection, row().off),
            (Connection::Connected, false)
        );
    }

    #[test]
    fn toml_connect_keeps_other_servers_in_unusual_files() {
        for text in [
            "mcp_servers = { files = { command = \"npx\" } }\nmodel = \"x\"\n",
            "[mcp_servers]\nfiles = { command = \"npx\" }\noffrecord = { command = \"/old\" }\n\n[a]\nb = 1\n",
            "mcp_servers.files.command = \"npx\"\nmcp_servers.offrecord.command = \"/old\"\nmodel = \"x\"\n\n[a]\nb = 1\n",
            "mcp_servers.files.command = \"npx\"\nmodel = \"x\"\n\n[a]\nb = 1\n",
            "[a]\r\nb = 1\r\n\r\n[mcp_servers.files]\r\ncommand = \"npx\"\r\n",
        ] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("config.toml");
            fs::write(&path, text).unwrap();
            let others = |text: &str| {
                let mut doc = toml_doc(text).unwrap();
                if let Some(s) = doc.get_mut(TOML_KEY).and_then(|s| s.as_table_like_mut()) {
                    s.remove(SERVER_NAME);
                }
                let files = doc[TOML_KEY]["files"]["command"].as_str().map(String::from);
                let rest = |k: &str| doc.get(k).map(|i| i.to_string().trim().to_string());
                (files, rest("model"), rest("a"))
            };
            connect_at(&path, Format::Toml, CMD).unwrap();
            let new = fs::read_to_string(&path).unwrap();
            assert_eq!(toml_command(&new).unwrap().as_deref(), Some(CMD), "{new}");
            assert_eq!(others(&new), others(text), "{new}");
            disconnect_at(&path, Format::Toml).unwrap();
        }
    }

    #[test]
    fn edit_checks_the_new_text_before_replacing_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(&path, CODEX).unwrap();
        let err = edit(&path, Format::Toml, &None, |_| Ok(Some("[oops".into()))).unwrap_err();
        assert_eq!(err, "Can't change config.toml safely.");
        assert_eq!(fs::read_to_string(&path).unwrap(), CODEX);
    }

    #[test]
    fn client_names_map_to_rows() {
        assert_eq!(client_for("claude-ai"), Some(ClientId::ClaudeDesktop));
        assert_eq!(
            client_for("local-agent-mode-Offrecord"),
            Some(ClientId::ClaudeDesktop)
        );
        assert_eq!(client_for("claude-code"), Some(ClientId::ClaudeCode));
        assert_eq!(client_for("Claude Code"), Some(ClientId::ClaudeCode));
        assert_eq!(client_for("codex-mcp-client"), Some(ClientId::Codex));
        assert_eq!(client_for("codex_app"), Some(ClientId::Codex));
        assert_eq!(client_for("ChatGPT"), Some(ClientId::Codex));
        assert_eq!(client_for("cursor-vscode"), Some(ClientId::Cursor));
        for other in ["Visual Studio Code", "gemini-cli-mcp-client", "Windsurf"] {
            assert_eq!(client_for(other), None, "{other}");
        }
    }

    fn seen(name: &str, server: &str, at: i64) -> mcp_clients::ClientSeen {
        mcp_clients::ClientSeen {
            name: name.into(),
            title: None,
            version: "1".into(),
            server: server.into(),
            last_seen_ms: at,
        }
    }

    #[test]
    fn others_are_the_apps_without_a_row_that_load_this_server() {
        let day = 24 * 3_600_000;
        let now = 100 * day;
        let all = vec![
            seen("claude-ai", CMD, now),
            seen("codex-mcp-client", CMD, now),
            seen("Windsurf", CMD, now - 3 * day),
            seen("Visual Studio Code", CMD, now - 29 * day),
            seen("windsurf-client", CMD, now - day),
            seen("goose", CMD, now - 31 * day),
            seen(" ", CMD, now),
            seen("zed", "/old/offrecord-mcp", now),
        ];
        let listed: Vec<_> = others_among(all, CMD, now)
            .into_iter()
            .map(|app| (app.name, (now - app.last_seen_ms) / day))
            .collect();
        assert_eq!(
            listed,
            [
                ("windsurf".to_string(), 1),
                ("Visual Studio Code".to_string(), 29)
            ]
        );
    }

    #[test]
    fn apps_are_called_what_people_call_them() {
        let name = |name: &str, title: Option<&str>| {
            name_for_people(&mcp_clients::ClientSeen {
                title: title.map(String::from),
                ..seen(name, CMD, 0)
            })
        };
        assert_eq!(name("gemini-cli-mcp-client", None), "gemini-cli");
        assert_eq!(name("Postman-Client", None), "Postman");
        assert_eq!(name("Zed", None), "Zed");
        assert_eq!(
            name("gemini-cli-mcp-client", Some("Gemini CLI")),
            "Gemini CLI"
        );
        assert_eq!(name("Zed", Some(" ")), "Zed");
        assert_eq!(name("-client", None), "-client");
    }

    #[test]
    fn last_seen_counts_only_the_current_server() {
        let all = [
            seen("claude-ai", CMD, 5),
            seen("claude-ai-beta", CMD, 9),
            seen("claude-ai", "/old/offrecord-mcp", 20),
            seen("cursor-vscode", CMD, 7),
        ];
        assert_eq!(last_seen(&all, ClientId::ClaudeDesktop, CMD), Some(9));
        assert_eq!(last_seen(&all, ClientId::Cursor, CMD), Some(7));
        assert_eq!(last_seen(&all, ClientId::Codex, CMD), None);
    }

    #[test]
    fn claude_is_connected_by_the_extension_or_the_config() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("claude_desktop_config.json");
        let row = || client_at(ClientId::ClaudeDesktop, &config, CMD, None);
        assert_eq!(row().connection, Connection::NotConnected);

        connect_at(&config, Format::Json, CMD).unwrap();
        assert_eq!(row().connection, Connection::Connected);
        assert_eq!((row().extension, row().in_config), (false, true));

        // Both: the app can offer to remove the config entry.
        let ext = dir
            .path()
            .join("Claude Extensions/local.mcpb.offrecord.offrecord");
        fs::create_dir_all(&ext).unwrap();
        let manifest = |command: &str| {
            let json = serde_json::json!({ "server": { "mcp_config": { "command": command } } });
            fs::write(ext.join("manifest.json"), json.to_string()).unwrap();
        };
        manifest(CMD);
        assert_eq!((row().extension, row().in_config), (true, true));

        disconnect_at(&config, Format::Json).unwrap();
        assert_eq!(row().connection, Connection::Connected);
        assert!(!row().in_config);
        manifest("/old/offrecord-mcp");
        assert_eq!(row().connection, Connection::Outdated);

        // An unreadable config doesn't matter next to the extension.
        fs::write(&config, "{oops").unwrap();
        assert_eq!(row().error, None);
        fs::remove_dir_all(&ext).unwrap();
        assert!(row().error.is_some());
    }

    #[test]
    fn connection_compares_the_command() {
        let entry = |command: &str| Entry {
            command: command.into(),
            enabled: true,
        };
        assert_eq!(connection(None, CMD), Connection::NotConnected);
        assert_eq!(connection(Some(&entry(CMD)), CMD), Connection::Connected);
        assert_eq!(connection(Some(&entry("/old")), CMD), Connection::Outdated);
    }

    #[test]
    fn edit_writes_through_a_symlink_and_keeps_it() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("dotfiles-mcp.json");
        fs::write(&real, CLAUDE).unwrap();
        let link = dir.path().join("mcp.json");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&real, &link).unwrap();
        #[cfg(not(unix))]
        fs::copy(&real, &link).unwrap();
        connect_at(&link, Format::Json, CMD).unwrap();
        assert_eq!(
            json_command(&fs::read_to_string(&link).unwrap())
                .unwrap()
                .as_deref(),
            Some(CMD)
        );
        #[cfg(unix)]
        {
            assert!(
                fs::symlink_metadata(&link)
                    .unwrap()
                    .file_type()
                    .is_symlink()
            );
            assert!(fs::read_to_string(&real).unwrap().contains("offrecord"));
        }
    }

    #[test]
    fn edit_leaves_an_unreadable_file_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("claude_desktop_config.json");
        fs::write(&path, "{ broken").unwrap();
        let err = connect_at(&path, Format::Json, CMD).unwrap_err();
        assert!(
            err.starts_with("claude_desktop_config.json isn't a JSON object"),
            "{err}"
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), "{ broken");
    }

    #[test]
    fn connect_creates_a_missing_file_and_reads_it_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mcp.json");
        connect_at(&path, Format::Json, CMD).unwrap();
        assert_eq!(
            read_command(&path, Format::Json).unwrap().as_deref(),
            Some(CMD)
        );
        disconnect_at(&path, Format::Json).unwrap();
        assert_eq!(read_command(&path, Format::Json).unwrap(), None);
        let toml = dir.path().join("config.toml");
        connect_at(&toml, Format::Toml, CMD).unwrap();
        assert_eq!(
            read_command(&toml, Format::Toml).unwrap().as_deref(),
            Some(CMD)
        );
    }

    #[test]
    fn an_app_without_its_config_folder_is_not_found() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join(".cursor").join("mcp.json");
        assert!(!ClientId::Cursor.found(&missing));
        fs::create_dir(dir.path().join(".cursor")).unwrap();
        assert!(ClientId::Cursor.found(&missing));
        // ~/.claude.json lives in the home folder, which always exists.
        let claude = dir.path().join(".claude.json");
        assert!(!ClientId::ClaudeCode.found(&claude));
        fs::write(&claude, "{}").unwrap();
        assert!(ClientId::ClaudeCode.found(&claude));
    }

    #[test]
    fn cursor_link_carries_the_command() {
        use base64::Engine;
        let link = cursor_install_link(CMD);
        let config = link
            .strip_prefix("cursor://anysphere.cursor-deeplink/mcp/install?name=offrecord&config=")
            .unwrap();
        assert!(!config.contains(['+', '/', '=']));
        let config = config
            .replace("%2B", "+")
            .replace("%2F", "/")
            .replace("%3D", "=");
        let json = base64::engine::general_purpose::STANDARD
            .decode(config)
            .unwrap();
        let value: serde_json::Value = serde_json::from_slice(&json).unwrap();
        assert_eq!(value, serde_json::json!({ "command": CMD }));
    }
}
