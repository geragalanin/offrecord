//! `config.json` in the app data directory. Never contains secrets: API keys
//! live in the OS keychain.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::protocol::RecordingMode;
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
    /// Provider id (`openrouter`, `xai`, `openai`); `None` picks the first one
    /// with a key.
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

/// Calls in desktop apps (Zoom, Microsoft Teams...), noticed while Offrecord runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CallsConfig {
    /// Offer to record when a call app starts a call.
    pub detect: bool,
    /// Call app ids the user asked not to be asked about ("Don't ask for Teams").
    pub ignored_apps: Vec<String>,
    /// Record the microphone too (left channel). Off records only the others.
    pub record_mic: bool,
    /// Video or audio only, per service: call app ids (`microsoft-teams`,
    /// `zoom`...), `google-meet`, and `browser-tab` for any other Chrome tab.
    /// Services not listed record video. The app applies it to desktop
    /// calls; `offrecord-host` passes it to the extension. Video of a desktop
    /// app needs Screen Recording.
    pub modes: BTreeMap<String, RecordingMode>,
    /// Shrink an unanswered prompt to a small pill after 20 s. Off: the
    /// prompt stays until the user answers or the call ends.
    pub shrink_prompt: bool,
    /// The first-launch permission setup was finished or put off (it is
    /// shown once; Settings → Calls has the same items).
    pub setup_done: bool,
    /// The single video switch for every desktop app that came before
    /// `modes`. Read so that "off" carries over (see
    /// [`CallsConfig::migrate_legacy_video`]), never written.
    #[serde(rename = "record_video", skip_serializing)]
    legacy_record_video: Option<bool>,
}

impl Default for CallsConfig {
    fn default() -> Self {
        Self {
            detect: true,
            ignored_apps: Vec::new(),
            record_mic: true,
            modes: BTreeMap::new(),
            shrink_prompt: false,
            setup_done: false,
            legacy_record_video: None,
        }
    }
}

impl CallsConfig {
    /// Whether recordings of `service` keep the video or only the audio.
    pub fn mode(&self, service: &str) -> RecordingMode {
        self.modes.get(service).copied().unwrap_or_default()
    }

    /// Carries the old single switch over: "off" recorded every desktop app
    /// as audio. Returns whether the config changed and should be saved.
    pub fn migrate_legacy_video(&mut self, desktop_apps: &[&str]) -> bool {
        match self.legacy_record_video.take() {
            Some(false) => {
                for id in desktop_apps {
                    self.modes
                        .entry((*id).to_string())
                        .or_insert(RecordingMode::Audio);
                }
                true
            }
            // Saving drops the old key.
            Some(true) => true,
            None => false,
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
    /// After transcribing a video meeting, show a few frames to the notes
    /// provider to read who is talking ([`crate::naming`]).
    pub name_speakers_from_video: bool,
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
    pub calls: CallsConfig,
    /// Ask GitHub for a new version at launch and once a day (builds from
    /// GitHub Releases only; see the desktop app's `updates.rs`).
    pub check_for_updates: bool,
    /// Install a downloaded update by restarting once Offrecord is idle (no
    /// call, recording or processing, window closed). Off: the user picks
    /// Restart to Update.
    pub install_updates: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            library_dir: None,
            theme: Theme::default(),
            auto_transcribe: true,
            auto_summarize: true,
            name_speakers_from_video: true,
            auto_audio_only_days: None,
            transcription: TranscriptionConfig::default(),
            summary: SummaryConfig::default(),
            monthly_budget_usd: None,
            pause_when_over_budget: true,
            endpoints: BTreeMap::new(),
            calls: CallsConfig::default(),
            check_for_updates: true,
            install_updates: true,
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
        assert!(c.auto_transcribe && c.name_speakers_from_video);
        assert_eq!(c.transcription.provider, None);
        assert!(c.transcription.fallback && c.summary.fallback);
        assert!(c.calls.detect && c.calls.record_mic && c.calls.ignored_apps.is_empty());
        assert!(c.check_for_updates && c.install_updates);

        std::fs::write(&p, r#"{"calls": {"ignored_apps": ["microsoft-teams"]}}"#).unwrap();
        let c = Config::load_from(&p).unwrap();
        assert_eq!(c.calls.ignored_apps, ["microsoft-teams"]);
        assert!(c.calls.detect);
    }

    #[test]
    fn modes_default_to_video_and_the_old_video_switch_carries_over() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("config.json");
        std::fs::write(
            &p,
            r#"{"calls": {"record_video": false, "modes": {"google-meet": "audio"}}}"#,
        )
        .unwrap();
        let mut c = Config::load_from(&p).unwrap();
        assert_eq!(c.calls.mode("google-meet"), RecordingMode::Audio);
        assert_eq!(c.calls.mode("zoom"), RecordingMode::Video);

        // "Off" made every desktop app audio only; browser services keep theirs.
        assert!(c.calls.migrate_legacy_video(&["microsoft-teams", "zoom"]));
        assert_eq!(c.calls.mode("microsoft-teams"), RecordingMode::Audio);
        assert_eq!(c.calls.mode("zoom"), RecordingMode::Audio);
        assert_eq!(c.calls.mode("browser-tab"), RecordingMode::Video);
        assert!(!c.calls.migrate_legacy_video(&["zoom"]));

        // The old key is not written back; the modes are.
        let json = serde_json::to_string(&c).unwrap();
        assert!(!json.contains("record_video"));
        assert!(json.contains(r#""zoom":"audio""#));

        std::fs::write(&p, r#"{"calls": {"record_video": true}}"#).unwrap();
        let mut c = Config::load_from(&p).unwrap();
        assert!(c.calls.migrate_legacy_video(&["zoom"]));
        assert_eq!(c.calls.mode("zoom"), RecordingMode::Video);
    }
}
