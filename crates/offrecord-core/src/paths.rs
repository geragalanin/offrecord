//! Filesystem locations shared by every Offrecord binary.
//!
//! These are resolved here instead of through Tauri's path resolver so that the
//! app, the native messaging host, the MCP server and the CLI always agree.

use std::path::PathBuf;

/// Environment variable that overrides the app data directory (tests, dev builds).
pub const HOME_ENV: &str = "OFFRECORD_HOME";

/// Directory name used under the platform data directory.
#[cfg(target_os = "linux")]
const APP_DIR_NAME: &str = "offrecord";
#[cfg(not(target_os = "linux"))]
const APP_DIR_NAME: &str = "Offrecord";

/// Root of Offrecord's private data (config, index, staging, helper binaries).
///
/// macOS: `~/Library/Application Support/Offrecord`
/// Linux: `$XDG_DATA_HOME/offrecord`
/// Windows: `%APPDATA%\Offrecord`
pub fn app_data_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os(HOME_ENV) {
        return PathBuf::from(dir);
    }
    dirs::data_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(APP_DIR_NAME)
}

/// `config.json` with user settings (never contains API keys).
pub fn config_file() -> PathBuf {
    app_data_dir().join("config.json")
}

/// SQLite index of the library (a rebuildable cache).
pub fn index_db() -> PathBuf {
    app_data_dir().join("index.db")
}

/// In-progress recordings written by the native messaging host.
pub fn staging_dir() -> PathBuf {
    app_data_dir().join("staging")
}

/// Stable copies of helper binaries referenced by browser and agent configs.
pub fn bin_dir() -> PathBuf {
    app_data_dir().join("bin")
}

/// Log files of the helper processes.
pub fn logs_dir() -> PathBuf {
    app_data_dir().join("logs")
}

/// Suggested library location shown in onboarding (the user picks the real one).
pub fn suggested_library_dir() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Offrecord")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_paths_live_under_app_data_dir() {
        let root = app_data_dir();
        for p in [
            config_file(),
            index_db(),
            staging_dir(),
            bin_dir(),
            logs_dir(),
        ] {
            assert!(
                p.starts_with(&root),
                "{} is outside {}",
                p.display(),
                root.display()
            );
        }
    }
}
