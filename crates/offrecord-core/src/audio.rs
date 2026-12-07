//! Audio preparation for speech-to-text and loudness analysis.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::ffmpeg::{Ffmpeg, FfmpegError};

/// Frame length of loudness envelopes.
pub const FRAME_MS: u64 = 50;
const ENVELOPE_RATE: u32 = 8000;
const SAMPLES_PER_FRAME: usize = (ENVELOPE_RATE as u64 * FRAME_MS / 1000) as usize;

/// Speech-optimized upload file: mono, 16 kHz, Opus in Ogg when available
/// (about 7–11 MB per hour), otherwise MP3 or AAC.
pub fn prepare_upload(
    ff: &Ffmpeg,
    input: &Path,
    out_dir: &Path,
    stem: &str,
    kbps: u32,
) -> Result<PathBuf, FfmpegError> {
    std::fs::create_dir_all(out_dir).map_err(|source| FfmpegError::Spawn {
        program: "mkdir".into(),
        source,
    })?;
    let (ext, codec) = if ff.has_encoder("libopus") {
        ("ogg", "libopus")
    } else if ff.has_encoder("libmp3lame") {
        ("mp3", "libmp3lame")
    } else {
        ("m4a", "aac")
    };
    let out = out_dir.join(format!("{stem}.{ext}"));
    ff.run([
        "-i".to_string(),
        input.display().to_string(),
        "-vn".into(),
        "-ac".into(),
        "1".into(),
        "-ar".into(),
        "16000".into(),
        "-c:a".into(),
        codec.into(),
        "-b:a".into(),
        format!("{kbps}k"),
        out.display().to_string(),
    ])?;
    Ok(out)
}

/// Splits `input` into consecutive parts of at most `max_bytes` (by time),
/// returning `(path, offset_ms)` pairs. Returns the input itself if it fits.
pub fn split_for_upload(
    ff: &Ffmpeg,
    input: &Path,
    duration_ms: u64,
    max_bytes: u64,
) -> Result<Vec<(PathBuf, u64)>, FfmpegError> {
    let size = std::fs::metadata(input).map(|m| m.len()).unwrap_or(0);
    if size <= max_bytes || duration_ms == 0 {
        return Ok(vec![(input.to_path_buf(), 0)]);
    }
    // 10% headroom for uneven bitrate.
    let parts = (size as f64 / (max_bytes as f64 * 0.9)).ceil() as u64;
    let part_ms = duration_ms.div_ceil(parts);
    let ext = input
        .extension()
        .map(|e| e.to_string_lossy().to_string())
        .unwrap_or_else(|| "ogg".into());
    let dir = input.parent().unwrap_or(Path::new("."));
    let mut out = Vec::new();
    for i in 0..parts {
        let offset = i * part_ms;
        let path = dir.join(format!("part-{i:03}.{ext}"));
        ff.run([
            "-ss".to_string(),
            format!("{:.3}", offset as f64 / 1000.0),
            "-t".into(),
            format!("{:.3}", part_ms as f64 / 1000.0),
            "-i".into(),
            input.display().to_string(),
            "-c".into(),
            "copy".into(),
            path.display().to_string(),
        ])?;
        out.push((path, offset));
    }
    Ok(out)
}

/// RMS loudness per 50 ms frame (linear, 0..1) of the first audio stream.
pub fn loudness_envelope(ff: &Ffmpeg, input: &Path) -> Result<Vec<f32>, FfmpegError> {
    let mut child = Command::new(&ff.ffmpeg)
        .args(["-hide_banner", "-nostdin", "-loglevel", "error", "-i"])
        .arg(input)
        .args([
            "-map",
            "0:a:0",
            "-ac",
            "1",
            "-ar",
            &ENVELOPE_RATE.to_string(),
            "-f",
            "f32le",
            "-",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|source| FfmpegError::Spawn {
            program: "ffmpeg".into(),
            source,
        })?;
    let mut stdout = child.stdout.take().expect("piped");
    let mut frames = Vec::new();
    let mut buf = vec![0u8; SAMPLES_PER_FRAME * 4 * 64];
    let mut sum = 0f64;
    let mut count = 0usize;
    let mut carry: Vec<u8> = Vec::new();
    loop {
        let n = stdout.read(&mut buf).map_err(|source| FfmpegError::Spawn {
            program: "ffmpeg".into(),
            source,
        })?;
        if n == 0 {
            break;
        }
        carry.extend_from_slice(&buf[..n]);
        let usable = carry.len() / 4 * 4;
        for chunk in carry[..usable].as_chunks::<4>().0 {
            let s = f32::from_le_bytes(*chunk) as f64;
            sum += s * s;
            count += 1;
            if count == SAMPLES_PER_FRAME {
                frames.push((sum / count as f64).sqrt() as f32);
                sum = 0.0;
                count = 0;
            }
        }
        carry.drain(..usable);
    }
    if count > 0 {
        frames.push((sum / count as f64).sqrt() as f32);
    }
    let status = child.wait().map_err(|source| FfmpegError::Spawn {
        program: "ffmpeg".into(),
        source,
    })?;
    if !status.success() {
        return Err(FfmpegError::Failed {
            program: "ffmpeg".into(),
            stderr: format!("could not decode {}", input.display()),
        });
    }
    Ok(frames)
}

/// Mean of an envelope between two timestamps.
pub fn mean_between(envelope: &[f32], start_ms: u64, end_ms: u64) -> f32 {
    let a = (start_ms / FRAME_MS) as usize;
    let b = (end_ms.div_ceil(FRAME_MS) as usize).min(envelope.len());
    if a >= b {
        return 0.0;
    }
    envelope[a..b].iter().sum::<f32>() / (b - a) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mean_between_handles_bounds() {
        let env = vec![0.0, 1.0, 1.0, 0.0];
        assert_eq!(mean_between(&env, 50, 150), 1.0);
        assert_eq!(mean_between(&env, 0, 200), 0.5);
        assert_eq!(mean_between(&env, 500, 900), 0.0);
    }
}
