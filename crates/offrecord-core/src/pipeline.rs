//! Processing stages run on a meeting folder. Stage status is stored in
//! `meeting.json`, so it survives restarts and index rebuilds.

use std::path::{Path, PathBuf};

use chrono::Utc;
use futures_util::{StreamExt, stream};

use crate::attribution::{self, ME, REMOTE, Tracks};
use crate::audio::{self, UploadLimits, UploadPart};
use crate::config::Config;
use crate::ffmpeg::{Ffmpeg, FfmpegError};
use crate::fsutil;
use crate::meeting::{FailedAttempt, Meeting, ProviderInfo, StageStatus};
use crate::pricing;
use crate::providers::{ResolveError, stt_candidates};
use crate::secrets;
use crate::stitch::{PartTranscript, stitch};
use crate::stt::{SttError, SttRequest, SttResult, Transcriber};
use crate::transcript::{self, Segment, Transcript};
use crate::usage::{UsageKind, UsageRecord};

#[derive(Debug, thiserror::Error)]
pub enum PipelineError {
    #[error(transparent)]
    Provider(#[from] ResolveError),
    #[error(transparent)]
    Stt(#[from] SttError),
    #[error(transparent)]
    Ffmpeg(#[from] FfmpegError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("credential store: {0}")]
    Secrets(String),
    #[error("meeting has no media file")]
    NoMedia,
    #[error("every transcription provider failed: {0}")]
    AllFailed(String),
}

/// How the audio is sent to the provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Strategy {
    /// One mono mix; the provider separates speakers.
    Mixed,
    /// Microphone and meeting tracks transcribed separately (providers
    /// without diarization, recorded meetings only).
    Split,
}

fn has_key(provider: &str) -> bool {
    secrets::get_api_key(provider).ok().flatten().is_some()
}

/// Upload bitrate: lower for providers with small upload limits.
fn upload_kbps(max_upload_bytes: u64) -> u32 {
    if max_upload_bytes < 100 * 1024 * 1024 {
        16
    } else {
        24
    }
}

/// How many times a part the provider turns down as too long is halved
/// again (its limits may be lower than we know, or change).
const MAX_HALVINGS: u32 = 2;
/// Parts sent at the same time. Some providers take a third of the audio's
/// length to answer (OpenAI's speaker-labeling model does), so an hour in
/// three parts takes as long as one part instead of three.
const PARALLEL_PARTS: usize = 4;

/// Transcribes one file. Audio longer or larger than the provider takes in
/// one request goes in overlapping parts cut in pauses, sent in parallel;
/// their transcripts are joined so that a speaker keeps one id throughout
/// (`tracks` lets the user be recognized in every part by their microphone).
async fn transcribe_file(
    ff: &Ffmpeg,
    stt: &Transcriber,
    input: &Path,
    work: &Path,
    stem: &str,
    req: &SttRequest,
    tracks: Option<&Tracks<'_>>,
) -> Result<(Vec<Segment>, Option<String>, Vec<serde_json::Value>), PipelineError> {
    let caps = stt.capabilities();
    let kbps = upload_kbps(caps.max_upload_bytes);
    let upload = audio::prepare_upload(ff, input, work, stem, kbps)?;
    let duration = ff.probe(&upload)?.duration_ms.unwrap_or(0);
    let limits = UploadLimits {
        max_bytes: caps.max_upload_bytes,
        max_duration_ms: caps.max_duration_ms,
    };
    let planned = audio::split_for_upload(ff, input, &upload, duration, limits, kbps)?;
    let count = planned.len();
    let results: Vec<Result<Vec<(UploadPart, SttResult)>, PipelineError>> =
        stream::iter(planned.into_iter().enumerate())
            .map(|(i, part)| {
                tracing::info!(
                    part = i + 1,
                    of = count,
                    from_ms = part.start_ms,
                    to_ms = part.end_ms,
                    "transcribing"
                );
                transcribe_part(ff, stt, input, req, kbps, part, 0)
            })
            .buffered(PARALLEL_PARTS)
            .collect()
            .await;

    let mut parts: Vec<PartTranscript> = Vec::new();
    let mut language = None;
    let mut raws = Vec::new();
    for result in results {
        for (part, r) in result? {
            language = language.or(r.language);
            raws.push(r.raw);
            let mut segments = r.segments;
            for s in &mut segments {
                s.start_ms += part.start_ms;
                s.end_ms += part.start_ms;
                for w in &mut s.words {
                    w.start_ms += part.start_ms;
                    w.end_ms += part.start_ms;
                }
            }
            parts.push(PartTranscript {
                start_ms: part.start_ms,
                end_ms: part.end_ms,
                segments,
            });
        }
    }
    let segments = match parts.len() {
        1 => parts.pop().map(|p| p.segments).unwrap_or_default(),
        _ => stitch(&parts, tracks),
    };
    Ok((segments, language, raws))
}

/// Transcribes one part; a part the provider turns down as too long or too
/// large is halved and its halves sent in turn (the result keeps the order).
async fn transcribe_part(
    ff: &Ffmpeg,
    stt: &Transcriber,
    input: &Path,
    req: &SttRequest,
    kbps: u32,
    part: UploadPart,
    halvings: u32,
) -> Result<Vec<(UploadPart, SttResult)>, PipelineError> {
    match stt.transcribe(&part.path, req).await {
        Ok(r) => Ok(vec![(part, r)]),
        Err(e)
            if e.is_too_long()
                && halvings < MAX_HALVINGS
                && part.end_ms.saturating_sub(part.start_ms) >= 120_000 =>
        {
            tracing::warn!("the provider turned down a part, halving it: {e}");
            let [a, b] = audio::halve_part(ff, input, &part, kbps)?;
            let mut out =
                Box::pin(transcribe_part(ff, stt, input, req, kbps, a, halvings + 1)).await?;
            out.extend(
                Box::pin(transcribe_part(ff, stt, input, req, kbps, b, halvings + 1)).await?,
            );
            Ok(out)
        }
        Err(e) => Err(e.into()),
    }
}

/// Runs speech-to-text and speaker attribution for a meeting folder.
pub async fn transcribe_meeting(
    dir: &Path,
    cfg: &Config,
    ff: &Ffmpeg,
) -> Result<UsageRecord, PipelineError> {
    let mut meeting = Meeting::load(dir)?;
    meeting.stages.transcribe.set(StageStatus::Running, None);
    meeting.save(dir)?;

    let result = run_transcription(dir, cfg, ff, &mut meeting).await;
    if let Err(e) = &result {
        // Reload: the run may have changed nothing, but keep any user edits.
        let mut latest = Meeting::load(dir).unwrap_or(meeting);
        latest
            .stages
            .transcribe
            .set(StageStatus::Failed, Some(e.to_string()));
        latest.save(dir)?;
    }
    let _ = std::fs::remove_dir_all(dir.join(".work"));
    result
}

/// One provider's attempt: returns the merged segments, detected language,
/// raw responses and the strategy used.
async fn attempt(
    ff: &Ffmpeg,
    stt: &Transcriber,
    media_path: &Path,
    tracks: Option<&(PathBuf, PathBuf)>,
    envelopes: Option<&Tracks<'_>>,
    work: &Path,
    language: Option<String>,
) -> Result<
    (
        Vec<Segment>,
        Option<String>,
        Vec<serde_json::Value>,
        Strategy,
    ),
    PipelineError,
> {
    let caps = stt.capabilities();
    let strategy = if tracks.is_some() && !caps.diarization {
        Strategy::Split
    } else {
        Strategy::Mixed
    };
    let req = SttRequest {
        language,
        diarize: caps.diarization,
    };
    let (mut segments, detected, raws) = match (strategy, tracks) {
        (Strategy::Split, Some((mic, remote))) => {
            let (mut mine, lang_a, mut raw_a) =
                transcribe_file(ff, stt, mic, work, "mic", &req, None).await?;
            let (mut theirs, lang_b, raw_b) =
                transcribe_file(ff, stt, remote, work, "remote", &req, None).await?;
            for s in &mut mine {
                s.speaker = Some(ME.into());
            }
            for s in &mut theirs {
                s.speaker = Some(s.speaker.take().unwrap_or_else(|| REMOTE.into()));
            }
            raw_a.extend(raw_b);
            mine.extend(theirs);
            (mine, lang_a.or(lang_b), raw_a)
        }
        _ => transcribe_file(ff, stt, media_path, work, "mix", &req, envelopes).await?,
    };
    segments.sort_by_key(|s| (s.start_ms, s.end_ms));
    Ok((segments, detected, raws, strategy))
}

impl PipelineError {
    /// Errors where another provider may succeed (key, balance, outage,
    /// unexpected answer). Local problems (files, ffmpeg) are not retried.
    pub fn should_failover(&self) -> bool {
        match self {
            Self::Stt(e) => e.should_failover(),
            Self::Secrets(_) => true,
            _ => false,
        }
    }
}

async fn run_transcription(
    dir: &Path,
    cfg: &Config,
    ff: &Ffmpeg,
    meeting: &mut Meeting,
) -> Result<UsageRecord, PipelineError> {
    let candidates = stt_candidates(cfg, &has_key)?;
    let media = meeting.media.as_ref().ok_or(PipelineError::NoMedia)?;
    let media_path = dir.join(&media.file);
    let tracks: Option<(PathBuf, PathBuf)> = meeting
        .tracks
        .as_ref()
        .map(|t| (dir.join(&t.mic), dir.join(&t.remote)))
        .filter(|(m, r)| m.is_file() && r.is_file());
    let language = meeting
        .language
        .clone()
        .or(cfg.transcription.language.clone());
    let work = dir.join(".work");
    // Loudness of the two tracks: tells the user's voice from the others in
    // every part of a long recording and when naming speakers.
    let envelopes = match &tracks {
        Some((mic, remote)) => Some((
            audio::loudness_envelope(ff, mic)?,
            audio::loudness_envelope(ff, remote)?,
        )),
        None => None,
    };
    let track_levels = envelopes
        .as_ref()
        .map(|(m, r)| Tracks { mic: m, remote: r });

    let mut failed: Vec<FailedAttempt> = Vec::new();
    let mut outcome = None;
    let last = candidates.len() - 1;
    for (i, resolved) in candidates.into_iter().enumerate() {
        let _ = std::fs::remove_dir_all(&work);
        std::fs::create_dir_all(&work)?;
        let run = async {
            let key = secrets::get_api_key(resolved.provider.id)
                .map_err(|e| PipelineError::Secrets(e.to_string()))?
                .unwrap_or_default();
            let stt = Transcriber::new(
                resolved.provider.id,
                &resolved.model,
                &resolved.base_url,
                &key,
            )?;
            attempt(
                ff,
                &stt,
                &media_path,
                tracks.as_ref(),
                track_levels.as_ref(),
                &work,
                language.clone(),
            )
            .await
        };
        match run.await {
            Ok(result) => {
                outcome = Some((resolved, result));
                break;
            }
            Err(e) if i < last && e.should_failover() => {
                tracing::warn!(
                    provider = resolved.provider.id,
                    "transcription failed, trying the next provider: {e}"
                );
                failed.push(FailedAttempt {
                    provider: resolved.provider.id.to_string(),
                    model: resolved.model.clone(),
                    error: e.to_string(),
                });
            }
            Err(e) => {
                if failed.is_empty() {
                    return Err(e);
                }
                let mut msg = String::new();
                for f in &failed {
                    msg.push_str(&format!("{}: {}; ", f.provider, f.error));
                }
                return Err(PipelineError::AllFailed(format!(
                    "{msg}{}: {e}",
                    resolved.provider.id
                )));
            }
        }
    }
    let (resolved, (segments, detected, raws, strategy)) =
        outcome.expect("loop returns on the last candidate");

    // Keep the provider's raw output so attribution can be redone for free.
    let raw_dir = dir.join("raw");
    fsutil::write_json_atomic(
        &raw_dir.join(format!("stt-{}.json", resolved.provider.id)),
        &serde_json::json!({
            "provider": resolved.provider.id,
            "model": resolved.model,
            "strategy": format!("{strategy:?}").to_lowercase(),
            "responses": raws,
        }),
    )?;

    let participants = attribution::read_participants(dir);
    let speakers = attribution::attribute(&segments, track_levels, &participants);

    let transcript = Transcript {
        schema_version: transcript::SCHEMA_VERSION,
        language: detected.clone(),
        provider: resolved.provider.id.to_string(),
        model: resolved.model.clone(),
        segments,
    };
    transcript.save(dir)?;

    // Re-read so concurrent title/speaker edits from the UI are not lost.
    let mut latest = Meeting::load(dir)?;
    for (id, speaker) in speakers {
        latest.speakers.entry(id).or_insert(speaker);
    }
    if latest.participants.is_empty() {
        latest.participants = participants;
    }
    if latest.language.is_none() {
        latest.language = detected;
    }
    // What this cost: the audio actually sent (both tracks in split mode).
    let duration = |p: &Path| ff.probe(p).ok().and_then(|i| i.duration_ms).unwrap_or(0);
    let audio_ms = match (&strategy, &tracks) {
        (Strategy::Split, Some((mic, remote))) => duration(mic) + duration(remote),
        _ => duration(&media_path),
    };
    let record = UsageRecord {
        at: Utc::now(),
        kind: UsageKind::Transcription,
        provider: resolved.provider.id.to_string(),
        model: resolved.model.clone(),
        meeting_id: Some(latest.id.clone()),
        meeting_title: Some(latest.title.clone()),
        audio_ms: Some(audio_ms),
        input_tokens: None,
        output_tokens: None,
        cache_read_tokens: None,
        cache_write_tokens: None,
        cost_usd: pricing::stt_cost(resolved.provider.id, &resolved.model, audio_ms),
        cost_reported: false,
    };
    latest.usage.push(record.clone());
    latest.transcription = Some(ProviderInfo {
        provider: resolved.provider.id.to_string(),
        model: resolved.model,
        at: Utc::now(),
        template: None,
        failed,
    });
    latest.stages.transcribe.set(StageStatus::Done, None);
    latest.save(dir)?;
    transcript::write_markdown(dir, &latest, &transcript)?;
    *meeting = latest;
    Ok(record)
}

/// Re-renders `transcript.md` after speakers were renamed.
pub fn rerender_transcript(dir: &Path) -> std::io::Result<()> {
    let meeting = Meeting::load(dir)?;
    let transcript = Transcript::load(dir)?;
    transcript::write_markdown(dir, &meeting, &transcript)
}

/// Estimated speech-to-text cost in USD for a meeting of `duration_ms`.
pub fn estimate_stt_cost(provider: &str, duration_ms: u64, strategy: Strategy) -> Option<f64> {
    let per_hour = crate::providers::spec(provider)?.stt_usd_per_hour?;
    let hours = duration_ms as f64 / 3_600_000.0;
    let factor = if strategy == Strategy::Split {
        2.0
    } else {
        1.0
    };
    Some(per_hour * hours * factor)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cost_estimates() {
        let c = estimate_stt_cost("xai", 3_600_000, Strategy::Mixed).unwrap();
        assert!((c - 0.10).abs() < 1e-9);
        assert!(estimate_stt_cost("anthropic", 1, Strategy::Mixed).is_none());
        assert_eq!(upload_kbps(24 * 1024 * 1024), 16);
    }
}
