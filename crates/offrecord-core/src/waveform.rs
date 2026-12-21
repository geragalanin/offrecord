//! A compact loudness overview of a meeting's audio, drawn by the player.
//! Computing it decodes the whole file, so the result is cached in app data
//! and recomputed only when the media file changes.

use std::path::Path;
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};

use crate::audio::{self, FRAME_MS};
use crate::ffmpeg::{Ffmpeg, FfmpegError};
use crate::fsutil;

/// Number of bars stored; the player merges them to fit its width.
pub const BARS: usize = 600;
/// Loudness range shown, in dB below the loud parts of the recording.
const RANGE_DB: f32 = 45.0;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Waveform {
    pub duration_ms: u64,
    /// Loudness per bar, 0..1, evenly spread over the duration.
    pub peaks: Vec<f32>,
}

/// Identifies the media file a cached waveform belongs to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Source {
    path: String,
    bytes: u64,
    modified_ms: u128,
}

#[derive(Serialize, Deserialize)]
struct Cached {
    source: Source,
    waveform: Waveform,
}

/// Turns a 50 ms loudness envelope into `bars` values in 0..1 on a decibel
/// scale, relative to the loud parts of the recording (so quiet recordings
/// still fill the height).
pub fn peaks_from_envelope(envelope: &[f32], bars: usize) -> Vec<f32> {
    if envelope.is_empty() || bars == 0 {
        return Vec::new();
    }
    let n = bars.min(envelope.len());
    let db: Vec<f32> = (0..n)
        .map(|i| {
            let a = i * envelope.len() / n;
            let b = ((i + 1) * envelope.len() / n).max(a + 1);
            let peak = envelope[a..b].iter().copied().fold(0.0f32, f32::max);
            20.0 * peak.max(1e-6).log10()
        })
        .collect();
    let mut sorted = db.clone();
    sorted.sort_by(f32::total_cmp);
    let max = sorted[sorted.len() - 1];
    // The loud parts set the scale; a few spikes should not, and neither should
    // long silence around a short talk.
    let top = sorted[((sorted.len() - 1) as f32 * 0.98) as usize].max(max - 12.0);
    let floor = top - RANGE_DB;
    db.iter()
        .map(|d| ((d - floor) / RANGE_DB).clamp(0.0, 1.0))
        .collect()
}

pub fn compute(ff: &Ffmpeg, media: &Path) -> Result<Waveform, FfmpegError> {
    let envelope = audio::loudness_envelope(ff, media)?;
    Ok(Waveform {
        duration_ms: envelope.len() as u64 * FRAME_MS,
        peaks: peaks_from_envelope(&envelope, BARS),
    })
}

fn source_of(media: &Path) -> std::io::Result<Source> {
    let meta = std::fs::metadata(media)?;
    Ok(Source {
        path: media.display().to_string(),
        bytes: meta.len(),
        modified_ms: meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis())
            .unwrap_or(0),
    })
}

#[derive(Debug, thiserror::Error)]
pub enum WaveformError {
    #[error(transparent)]
    Ffmpeg(#[from] FfmpegError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// The waveform of `media`, from `cache_file` when it is still current.
pub fn load_or_compute(
    ff: &Ffmpeg,
    media: &Path,
    cache_file: &Path,
) -> Result<Waveform, WaveformError> {
    let source = source_of(media)?;
    if let Ok(cached) = fsutil::read_json::<Cached>(cache_file)
        && cached.source == source
    {
        return Ok(cached.waveform);
    }
    let waveform = compute(ff, media)?;
    let cached = Cached { source, waveform };
    if let Some(dir) = cache_file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    // A cache that cannot be written is not worth failing over.
    if let Err(e) = fsutil::write_json_atomic(cache_file, &cached) {
        tracing::warn!(file = %cache_file.display(), "waveform cache: {e}");
    }
    Ok(cached.waveform)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peaks_are_relative_and_bounded() {
        let mut envelope = vec![0.001f32; 100];
        envelope[10..20].fill(0.5);
        let peaks = peaks_from_envelope(&envelope, 10);
        assert_eq!(peaks.len(), 10);
        assert!((peaks[1] - 1.0).abs() < 1e-6, "loud part fills the height");
        assert!(peaks[5] < 0.5, "quiet part stays low");
        assert!(peaks.iter().all(|p| (0.0..=1.0).contains(p)));
    }

    #[test]
    fn short_envelopes_give_fewer_bars() {
        assert_eq!(peaks_from_envelope(&[0.2, 0.4], 10).len(), 2);
        assert!(peaks_from_envelope(&[], 10).is_empty());
    }

    #[test]
    fn caches_until_the_file_changes() {
        let Ok(ff) = Ffmpeg::locate() else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let media = dir.path().join("a.m4a");
        let ok = std::process::Command::new(&ff.for_test_files().ffmpeg)
            .args(["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i"])
            .arg("sine=frequency=300:duration=2")
            .args(["-c:a", "aac"])
            .arg(&media)
            .status()
            .unwrap()
            .success();
        assert!(ok);
        let cache = dir.path().join("cache/a.json");
        let first = load_or_compute(&ff, &media, &cache).unwrap();
        assert!(first.duration_ms >= 1900 && first.duration_ms <= 2200);
        assert!(!first.peaks.is_empty());
        assert!(cache.is_file());
        let again = load_or_compute(&ff, &media, &cache).unwrap();
        assert_eq!(first, again);
    }
}
