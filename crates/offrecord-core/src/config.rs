//! `config.json` in the app data directory. Never contains secrets: API keys
//! live in the OS keychain.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{fsutil, paths};

pub const SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TranscriptionConfig {
    /// Provider id (`xai`, `openai`); `None` picks the first one with a key.
    pub provider: Option<String>,
    /// Model override; `None` uses the provider default.
    pub model: Option<String>,
    /// Default language code; `None` = auto-detect.
    pub language: Option<String>,
    /// Custom endpoint (e.g. a self-hosted OpenAI-compatible server).
    pub base_url: Option<String>,
    /// Try other providers with keys when the chosen one fails.
    pub fallback: bool,
}

impl Default for TranscriptionConfig {
    fn default() -> Self {
        Self {
            provider: None,
            model: None,
            language: None,
            base_url: None,
            fallback: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SummaryConfig {
    /// Provider id (`anthropic`, `openai`, `xai`, `gemini`, `openrouter`, `ollama`);
    /// `None` picks one automatically from the keys that are set.
    pub provider: Option<String>,
    pub model: Option<String>,
    /// Base URL for OpenAI-compatible providers (Ollama, LM Studio, custom).
    pub base_url: Option<String>,
    /// Default template id.
    pub template: String,
    /// Output language; `None` = same as the meeting.
    pub language: Option<String>,
    /// Try other providers with keys when the chosen one fails.
    pub fallback: bool,
}

impl Default for SummaryConfig {
    fn default() -> Self {
        Self {
            provider: None,
            model: None,
            base_url: None,
            template: "general-notes".into(),
            language: None,
            fallback: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub schema_version: u32,
    /// Library folder chosen by the user; `None` until onboarding is done.
    pub library_dir: Option<PathBuf>,
    pub theme: Theme,
    pub auto_transcribe: bool,
    pub auto_summarize: bool,
    /// Keep only the audio of recordings older than this many days (their
    /// videos go to the Trash); `None` = never.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_audio_only_days: Option<u32>,
    pub transcription: TranscriptionConfig,
    pub summary: SummaryConfig,
    /// Monthly spending budget in USD (estimates); `None` = no budget.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub monthly_budget_usd: Option<f64>,
    /// Stop automatic transcription and notes once the budget is reached.
    pub pause_when_over_budget: bool,
    /// Custom API base URLs per provider id (proxies, self-hosted servers).
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub endpoints: BTreeMap<String, String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            library_dir: None,
            theme: Theme::default(),
            auto_transcribe: true,
            auto_summarize: true,
            auto_audio_only_days: None,
            transcription: TranscriptionConfig::default(),
            summary: SummaryConfig::default(),
            monthly_budget_usd: None,
            pause_when_over_budget: true,
            endpoints: BTreeMap::new(),
        }
    }
}

impl Config {
    /// Loads the config, returning defaults if the file does not exist yet.
    pub fn load_from(path: &Path) -> std::io::Result<Self> {
        match fsutil::read_json(path) {
            Ok(c) => Ok(c),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e),
        }
    }

    pub fn load() -> std::io::Result<Self> {
        Self::load_from(&paths::config_file())
    }

    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        fsutil::write_json_atomic(path, self)
    }

    pub fn save(&self) -> std::io::Result<()> {
        self.save_to(&paths::config_file())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_file_gives_defaults_and_partial_file_fills_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("config.json");
        assert_eq!(Config::load_from(&p).unwrap(), Config::default());

        std::fs::write(&p, r#"{"library_dir": "/tmp/lib", "theme": "dark"}"#).unwrap();
        let c = Config::load_from(&p).unwrap();
        assert_eq!(c.library_dir.as_deref(), Some(Path::new("/tmp/lib")));
        assert_eq!(c.theme, Theme::Dark);
        assert!(c.auto_transcribe);
        assert_eq!(c.transcription.provider, None);
        assert!(c.transcription.fallback && c.summary.fallback);
    }
}
