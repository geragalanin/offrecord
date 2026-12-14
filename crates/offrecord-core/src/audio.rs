//! Audio preparation for speech-to-text and loudness analysis.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use crate::ffmpeg::{Ffmpeg, FfmpegError};

/// Frame length of loudness envelopes.
pub const FRAME_MS: u64 = 50;
const ENVELOPE_RATE: u32 = 8000;
const SAMPLES_PER_FRAME: usize = (ENVELOPE_RATE as u64 * FRAME_MS / 1000) as usize;

/// What one speech-to-text request may carry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UploadLimits {
    pub max_bytes: u64,
    /// `None`: no limit on length.
    pub max_duration_ms: Option<u64>,
}

/// A piece of the recording sent in one request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UploadPart {
    pub path: PathBuf,
    /// Where the piece starts and ends in the recording.
    pub start_ms: u64,
    pub end_ms: u64,
}

/// How far each part runs into the next one. Speech there is transcribed
/// twice, which tells which speaker label in the next part is which person
/// (see [`crate::stitch`]).
pub const OVERLAP_MS: u64 = 60_000;
/// Share of a limit a planned part may use: cuts move to pauses, and the
/// bitrate is not perfectly even.
const HEADROOM: f64 = 0.9;
/// How far a cut may move to reach a pause.
const MAX_REACH_MS: u64 = 30_000;
/// Loudness is compared over half a second: a pause, not a gap between
/// syllables.
const PAUSE_FRAMES: usize = 10;

/// Opus in Ogg when available (about 7–11 MB per hour of speech), otherwise
/// MP3 or AAC.
fn upload_codec(ff: &Ffmpeg) -> (&'static str, &'static str) {
    if ff.has_encoder("libopus") {
        ("ogg", "libopus")
    } else if ff.has_encoder("libmp3lame") {
        ("mp3", "libmp3lame")
    } else {
        ("m4a", "aac")
    }
}

fn secs(ms: u64) -> String {
    format!("{:.3}", ms as f64 / 1000.0)
}

/// Fills a late start of the sound, and holes in it, with silence.
const FROM_ZERO: &str = "aresample=async=1:first_pts=0";

/// A cut that starts this early is found by reading the file from its
/// beginning. Seeking goes by the picture: when that starts after the sound,
/// it skips the first words.
const READ_FROM_START_MS: u64 = 30_000;

/// Encodes `input`, or the `range_ms` of it, as a speech upload file (mono,
/// 16 kHz) at `base` plus the codec's extension. Cuts are exact: the input
/// is decoded from the cut, not copied from the nearest page.
fn encode_upload(
    ff: &Ffmpeg,
    input: &Path,
    base: &Path,
    kbps: u32,
    range_ms: Option<(u64, u64)>,
) -> Result<PathBuf, FfmpegError> {
    let (ext, codec) = upload_codec(ff);
    let out = base.with_extension(ext);
    let mut args: Vec<String> = Vec::new();
    let seek = range_ms.map(|(start, _)| ["-ss".into(), secs(start)]);
    let early = range_ms.is_some_and(|(start, _)| start < READ_FROM_START_MS);
    if let Some(seek) = seek.clone().filter(|_| !early) {
        args.extend(seek);
    }
    args.extend(["-i".into(), input.display().to_string()]);
    if let Some(seek) = seek.filter(|_| early) {
        args.extend(seek);
    }
    if let Some((start, end)) = range_ms {
        args.extend(["-t".into(), secs(end.saturating_sub(start))]);
    }
    // Services read the sound and not when the file says it starts, so silence
    // stands for a late start: else every line would come too early.
    args.extend(["-af".into(), FROM_ZERO.into()]);
    args.extend(
        ["-vn", "-ac", "1", "-ar", "16000", "-c:a", codec, "-b:a"]
            .into_iter()
            .map(String::from),
    );
    args.extend([format!("{kbps}k"), out.display().to_string()]);
    ff.run(args)?;
    Ok(out)
}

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
    encode_upload(ff, input, &out_dir.join(stem), kbps, None)
}

/// How many parts keep each one within both limits, counting the overlap
/// and the room cuts need to reach a pause.
pub fn part_count(size: u64, duration_ms: u64, limits: UploadLimits) -> u64 {
    if duration_ms == 0 {
        return 1;
    }
    let fits_bytes = size <= limits.max_bytes;
    let fits_length = limits.max_duration_ms.is_none_or(|max| duration_ms <= max);
    if fits_bytes && fits_length {
        return 1;
    }
    let bytes_per_ms = size as f64 / duration_ms as f64;
    let mut longest = limits.max_bytes as f64 / bytes_per_ms.max(f64::MIN_POSITIVE);
    if let Some(max) = limits.max_duration_ms {
        longest = longest.min(max as f64);
    }
    let part_ms = (longest * HEADROOM - OVERLAP_MS as f64).max(60_000.0);
    (duration_ms as f64 / part_ms).ceil().max(1.0) as u64
}

/// Times that split `duration_ms` into `parts` pieces of about equal
/// length, each moved to the quietest half second within reach so that no
/// word is cut in half. `envelope` is [`loudness_envelope`] of the audio.
pub fn quiet_cuts(envelope: &[f32], duration_ms: u64, parts: u64) -> Vec<u64> {
    if parts <= 1 {
        return Vec::new();
    }
    let part_ms = duration_ms / parts;
    // A cut moving by 1/20 of a part keeps parts within `HEADROOM`.
    let reach = (part_ms / 20).min(MAX_REACH_MS);
    // Loudness averaged over the half second starting at each frame.
    let mut prefix = vec![0f32; envelope.len() + 1];
    for (i, v) in envelope.iter().enumerate() {
        prefix[i + 1] = prefix[i] + v;
    }
    let pause = |f: usize| {
        let end = (f + PAUSE_FRAMES).min(envelope.len());
        (prefix[end] - prefix[f]) / (end - f).max(1) as f32
    };
    (1..parts)
        .map(|i| {
            let target = i * part_ms;
            let lo = (target.saturating_sub(reach) / FRAME_MS) as usize;
            let hi = ((target + reach) / FRAME_MS) as usize;
            let hi = hi.min(envelope.len().saturating_sub(PAUSE_FRAMES));
            if lo >= hi {
                return target;
            }
            let target_frame = (target / FRAME_MS) as usize;
            let best = (lo..=hi)
                .min_by(|&a, &b| {
                    pause(a)
                        .total_cmp(&pause(b))
                        .then(a.abs_diff(target_frame).cmp(&b.abs_diff(target_frame)))
                })
                .unwrap_or(target_frame);
            // The middle of the quiet half second.
            best as u64 * FRAME_MS + PAUSE_FRAMES as u64 * FRAME_MS / 2
        })
        .collect()
}

/// A stretch of the recording sent in one request (`end_ms` 0: to the end,
/// when the length is unknown).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PartRange {
    pub start_ms: u64,
    pub end_ms: u64,
}

/// Size of the upload for `duration_ms` at `kbps`. The bitrate decides it,
/// so the recording need not be encoded whole just to find out (for an hour
/// that took longer than everything else).
pub fn upload_size(duration_ms: u64, kbps: u32) -> u64 {
    duration_ms * kbps as u64 / 8
}

/// One envelope for two tracks heard together (the call as a whole).
pub fn mix_envelope(a: &[f32], b: &[f32]) -> Vec<f32> {
    (0..a.len().max(b.len()))
        .map(|i| a.get(i).copied().unwrap_or(0.0) + b.get(i).copied().unwrap_or(0.0))
        .collect()
}

/// The stretches to send for a recording of `duration_ms` in `parts`: all of
/// it for one part, otherwise stretches cut in pauses (`envelope`, see
/// [`loudness_envelope`]), each running [`OVERLAP_MS`] into the next.
pub fn plan_parts(envelope: &[f32], duration_ms: u64, parts: u64) -> Vec<PartRange> {
    if parts <= 1 {
        return vec![PartRange {
            start_ms: 0,
            end_ms: duration_ms,
        }];
    }
    let cuts = quiet_cuts(envelope, duration_ms, parts);
    let mut out = Vec::new();
    let mut start = 0;
    for (i, cut) in cuts.iter().chain(std::iter::once(&duration_ms)).enumerate() {
        let end = if i < cuts.len() {
            (cut + OVERLAP_MS).min(duration_ms)
        } else {
            duration_ms
        };
        out.push(PartRange {
            start_ms: start,
            end_ms: end,
        });
        start = *cut;
    }
    out
}

/// Two halves of a stretch the provider turned down as too long or too
/// large, cut in a pause (`envelope` covers the whole recording) and
/// overlapping by half the usual overlap.
pub fn halve(envelope: &[f32], part: PartRange) -> [PartRange; 2] {
    let length = part.end_ms.saturating_sub(part.start_ms);
    let from = ((part.start_ms / FRAME_MS) as usize).min(envelope.len());
    let to = ((part.end_ms / FRAME_MS) as usize).clamp(from, envelope.len());
    let cut = part.start_ms + quiet_cuts(&envelope[from..to], length, 2)[0];
    [
        PartRange {
            start_ms: part.start_ms,
            end_ms: (cut + OVERLAP_MS / 2).min(part.end_ms),
        },
        PartRange {
            start_ms: cut,
            end_ms: part.end_ms,
        },
    ]
}

/// Encodes one stretch of `source` as an upload file in `dir` (exact cut
/// times; the audio is compressed once).
pub fn encode_part(
    ff: &Ffmpeg,
    source: &Path,
    dir: &Path,
    stem: &str,
    kbps: u32,
    range: PartRange,
) -> Result<UploadPart, FfmpegError> {
    std::fs::create_dir_all(dir).map_err(|source| FfmpegError::Spawn {
        program: "mkdir".into(),
        source,
    })?;
    let base = dir.join(format!("{stem}-{}-{}", range.start_ms, range.end_ms));
    let cut = (range.end_ms > 0).then_some((range.start_ms, range.end_ms));
    let path = encode_upload(ff, source, &base, kbps, cut)?;
    Ok(UploadPart {
        path,
        start_ms: range.start_ms,
        end_ms: range.end_ms,
    })
}

/// RMS loudness per 50 ms frame (linear, 0..1) of the first audio stream,
/// from the start of the file: sound that starts later than the picture, or
/// has a hole in it, gets silence there, so frames and cuts (`-ss`) mean the
/// same moments.
pub fn loudness_envelope(ff: &Ffmpeg, input: &Path) -> Result<Vec<f32>, FfmpegError> {
    let mut child = crate::ffmpeg::command(&ff.ffmpeg)
        .args(["-hide_banner", "-nostdin", "-loglevel", "error", "-i"])
        .arg(input)
        .args([
            "-map",
            "0:a:0",
            "-af",
            FROM_ZERO,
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

    const MB: u64 = 1024 * 1024;

    #[test]
    fn short_audio_is_one_part() {
        let openai = UploadLimits {
            max_bytes: 24 * MB,
            max_duration_ms: Some(1_400_000),
        };
        assert_eq!(part_count(2 * MB, 20 * 60_000, openai), 1);
        assert_eq!(part_count(2 * MB, 0, openai), 1);
    }

    #[test]
    fn long_audio_is_split_by_length_and_by_size() {
        let openai = UploadLimits {
            max_bytes: 24 * MB,
            max_duration_ms: Some(1_400_000),
        };
        // The 56-minute call: 6 MB, but too long for one request.
        let hour_call = 3_373_169;
        let n = part_count(6 * MB, hour_call, openai);
        assert_eq!(n, 3);
        // Every part, with its overlap and the cut's reach, stays within 1400 s.
        let part = hour_call / n;
        assert!(part + OVERLAP_MS + 2 * (part / 20).min(MAX_REACH_MS) <= 1_400_000);

        // No length limit: only size counts (50 MB at most 24 MB per part).
        let xai_like = UploadLimits {
            max_bytes: 24 * MB,
            max_duration_ms: None,
        };
        assert_eq!(part_count(50 * MB, 3 * 3_600_000, xai_like), 3);
        assert_eq!(part_count(20 * MB, 3 * 3_600_000, xai_like), 1);
    }

    #[test]
    fn plans_cover_the_recording_with_overlaps() {
        assert_eq!(upload_size(3_600_000, 16), 7_200_000);
        let env = vec![0.2f32; (600_000 / FRAME_MS) as usize];
        let one = plan_parts(&env, 600_000, 1);
        assert_eq!(
            one,
            [PartRange {
                start_ms: 0,
                end_ms: 600_000
            }]
        );
        let three = plan_parts(&env, 600_000, 3);
        assert_eq!(three.len(), 3);
        assert_eq!(three[0].start_ms, 0);
        assert_eq!(three[2].end_ms, 600_000);
        for pair in three.windows(2) {
            assert_eq!(pair[0].end_ms, pair[1].start_ms + OVERLAP_MS);
        }
        let [a, b] = halve(&env, three[1]);
        assert_eq!((a.start_ms, b.end_ms), (three[1].start_ms, three[1].end_ms));
        assert!(a.end_ms > b.start_ms && b.start_ms > a.start_ms);
        // Without loudness data the halves still split the stretch.
        let [a, b] = halve(&[], three[1]);
        assert!(a.start_ms < b.start_ms && b.start_ms < b.end_ms);
    }

    #[test]
    fn two_tracks_make_one_envelope() {
        assert_eq!(mix_envelope(&[0.1, 0.2], &[0.3]), vec![0.4, 0.2]);
    }

    #[test]
    fn cuts_move_to_pauses() {
        // 10 minutes of speech with a pause at 2:40 and one at 7:05.
        let frames = (600_000 / FRAME_MS) as usize;
        let mut env = vec![0.2f32; frames];
        env[(160_000 / FRAME_MS) as usize..(161_000 / FRAME_MS) as usize].fill(0.0);
        env[(425_000 / FRAME_MS) as usize..(426_000 / FRAME_MS) as usize].fill(0.0);
        // Thirds at 3:20 and 6:40; a cut may move 10 s (1/20 of a part),
        // so both pauses are out of reach and the cuts stay put.
        let cuts = quiet_cuts(&env, 600_000, 3);
        assert_eq!(cuts.len(), 2);
        for (cut, target) in cuts.iter().zip([200_000u64, 400_000]) {
            assert!(cut.abs_diff(target) <= 10_000 + 500, "{cut} vs {target}");
        }

        // With a pause within reach the cut lands in it.
        let mut env = vec![0.2f32; frames];
        env[(205_000 / FRAME_MS) as usize..(206_000 / FRAME_MS) as usize].fill(0.0);
        let cuts = quiet_cuts(&env, 600_000, 3);
        assert!((205_000..=206_000).contains(&cuts[0]), "{}", cuts[0]);

        // No loudness data: plain even cuts.
        assert_eq!(quiet_cuts(&[], 600_000, 3), vec![200_000, 400_000]);
        assert!(quiet_cuts(&env, 600_000, 1).is_empty());
    }
}
