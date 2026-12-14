//! Processing stages run on a meeting folder. Stage status is stored in
//! `meeting.json`, so it survives restarts and index rebuilds.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use chrono::Utc;
use futures_util::{StreamExt, stream};

use crate::attribution::{self, ME, REMOTE, Tracks};
use crate::audio::{self, PartRange, UploadLimits, UploadPart};
use crate::config::Config;
use crate::ffmpeg::{Ffmpeg, FfmpegError};
use crate::fsutil;
use crate::meeting::{FailedAttempt, Meeting, ProviderInfo, Stage, StageStatus};
use crate::pricing;
use crate::providers::{ResolveError, stt_candidates};
use crate::stitch::{PartTranscript, stitch};
use crate::stt::{SttError, SttRequest, SttResult, Transcriber};
use crate::transcript::{self, Segment, Transcript};
use crate::usage::{UsageKind, UsageRecord};
use crate::{secrets, speakers};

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
    secrets::has_api_key(provider)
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
/// Parts in flight at once, each encoded and then sent. Some providers take
/// a third of the audio's length to answer (OpenAI's speaker-labeling
/// model), others need short parts (OpenRouter), so parts go out together.
const PARALLEL_PARTS: usize = 8;

/// What every part of one file needs to be encoded.
struct PartJob {
    ff: Ffmpeg,
    source: PathBuf,
    dir: PathBuf,
    stem: String,
    kbps: u32,
    /// Loudness of the whole recording, for cutting in pauses.
    envelope: Arc<Vec<f32>>,
}

impl PartJob {
    /// Encodes a stretch off the async threads (ffmpeg takes seconds).
    async fn encode(&self, range: PartRange) -> Result<UploadPart, PipelineError> {
        let (ff, source, dir, stem, kbps) = (
            self.ff.clone(),
            self.source.clone(),
            self.dir.clone(),
            self.stem.clone(),
            self.kbps,
        );
        tokio::task::spawn_blocking(move || {
            audio::encode_part(&ff, &source, &dir, &stem, kbps, range)
        })
        .await
        .map_err(|e| PipelineError::Io(std::io::Error::other(e)))?
        .map_err(Into::into)
    }
}

/// Runs `run` on every item, several at a time, and returns the results in
/// order. After an error no further item is started: the results are lost
/// anyway, and each request costs money and time. Those under way finish, so
/// nothing still writes to the work folder when the next provider starts.
async fn until_error<T, R, E, F>(
    items: Vec<T>,
    at_once: usize,
    run: impl Fn(T) -> F,
) -> Result<Vec<R>, E>
where
    F: Future<Output = Result<R, E>>,
{
    let failed = AtomicBool::new(false);
    let results: Vec<Option<Result<R, E>>> = stream::iter(items)
        .map(|item| {
            let (failed, run) = (&failed, &run);
            async move {
                if failed.load(Ordering::Relaxed) {
                    return None;
                }
                let result = run(item).await;
                if result.is_err() {
                    failed.store(true, Ordering::Relaxed);
                }
                Some(result)
            }
        })
        .buffered(at_once)
        .collect()
        .await;
    results.into_iter().flatten().collect()
}

/// Transcribes one file. Audio longer or larger than the provider takes in
/// one request goes in overlapping parts cut in pauses; each part is sent
/// as soon as it is encoded, several at a time, and their transcripts are
/// joined so that a speaker keeps one id throughout (`tracks` lets the user
/// be recognized in every part by their microphone).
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
    let duration = ff.probe(input)?.duration_ms.unwrap_or(0);
    let limits = UploadLimits {
        max_bytes: caps.max_upload_bytes,
        max_duration_ms: caps.max_duration_ms,
    };
    let count = audio::part_count(audio::upload_size(duration, kbps), duration, limits);
    // Where the pauses are: the recorded tracks already tell; otherwise the
    // source is decoded once (seconds for an hour).
    let envelope = match tracks {
        Some(t) => audio::mix_envelope(t.mic, t.remote),
        None if count > 1 => audio::loudness_envelope(ff, input).unwrap_or_default(),
        None => Vec::new(),
    };
    let planned = audio::plan_parts(&envelope, duration, count);
    let job = PartJob {
        ff: ff.clone(),
        source: input.to_path_buf(),
        dir: work.to_path_buf(),
        stem: stem.to_string(),
        kbps,
        envelope: Arc::new(envelope),
    };
    let planned: Vec<_> = planned.into_iter().enumerate().collect();
    let results = until_error(planned, PARALLEL_PARTS, |(i, range)| {
        tracing::info!(
            part = i + 1,
            of = count,
            from_ms = range.start_ms,
            to_ms = range.end_ms,
            "transcribing"
        );
        transcribe_part(stt, req, &job, range, 0)
    })
    .await?;

    let mut parts: Vec<PartTranscript> = Vec::new();
    let mut language = None;
    let mut raws = Vec::new();
    for result in results {
        for (part, r) in result {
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

/// Encodes and transcribes one stretch; a stretch the provider turns down as
/// too long or too large is halved and its halves sent in turn (the result
/// keeps the order).
async fn transcribe_part(
    stt: &Transcriber,
    req: &SttRequest,
    job: &PartJob,
    range: PartRange,
    halvings: u32,
) -> Result<Vec<(UploadPart, SttResult)>, PipelineError> {
    let part = job.encode(range).await?;
    match stt.transcribe(&part.path, req).await {
        Ok(r) => Ok(vec![(part, r)]),
        Err(e)
            if e.is_too_long()
                && halvings < MAX_HALVINGS
                && range.end_ms.saturating_sub(range.start_ms) >= 120_000 =>
        {
            tracing::warn!("the provider turned down a part, halving it: {e}");
            let [a, b] = audio::halve(&job.envelope, range);
            let mut out = Box::pin(transcribe_part(stt, req, job, a, halvings + 1)).await?;
            out.extend(Box::pin(transcribe_part(stt, req, job, b, halvings + 1)).await?);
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
    let (mut meeting, ()) = Meeting::update(dir, |m| {
        m.stages.transcribe.set(StageStatus::Running, None);
    })?;

    let result = run_transcription(dir, cfg, ff, &mut meeting).await;
    if let Err(e) = &result {
        Meeting::update_or(dir, meeting, |m| {
            m.stages
                .transcribe
                .set(StageStatus::Failed, Some(e.to_string()));
        })?;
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

/// The total the provider charged, when every answer says what it cost
/// (`usage.cost`, as OpenRouter reports it); `None` otherwise.
fn reported_cost(raws: &[serde_json::Value]) -> Option<f64> {
    if raws.is_empty() {
        return None;
    }
    raws.iter()
        .map(|r| r.pointer("/usage/cost").and_then(|c| c.as_f64()))
        .sum()
}

impl PipelineError {
    /// Errors where another provider may succeed (key, balance, outage,
    /// refusal, unexpected answer). Local problems (files, ffmpeg) are not
    /// retried.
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
    // The language picked for this recording, until it has a transcript: from
    // then on the meeting holds what the provider heard, which may be wrong,
    // and only Settings tell what to ask for.
    let language = meeting
        .language
        .clone()
        .filter(|_| meeting.transcription.is_none())
        .or(cfg.transcription.language.clone());
    let work = dir.join(".work");
    // Loudness of the two tracks: tells the user's voice from the others in
    // every part of a long recording and when naming speakers.
    let envelopes = match &tracks {
        // Both tracks at once: each takes seconds for an hour.
        Some((mic, remote)) => {
            let (mic, remote) = std::thread::scope(|scope| {
                let mic = scope.spawn(|| audio::loudness_envelope(ff, mic));
                let remote = scope.spawn(|| audio::loudness_envelope(ff, remote));
                (mic.join(), remote.join())
            });
            let gone = |_| PipelineError::Io(std::io::Error::other("loudness thread failed"));
            Some((mic.map_err(gone)??, remote.map_err(gone)??))
        }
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
    // What the provider says it charged (before the answers are stored).
    let reported = reported_cost(&raws);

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
    // Read before it is replaced: the names the user typed follow its voices.
    let previous = Transcript::load(dir).ok();
    transcript.save(dir)?;

    // What this cost: what the provider charged when it says (OpenRouter
    // does, overlaps between parts included), else an estimate from the
    // audio sent (both tracks in split mode).
    let duration = |p: &Path| ff.probe(p).ok().and_then(|i| i.duration_ms).unwrap_or(0);
    let audio_ms = match (&strategy, &tracks) {
        (Strategy::Split, Some((mic, remote))) => duration(mic) + duration(remote),
        _ => duration(&media_path),
    };
    // Applied to the meeting as it is now: the title, speakers or tags may
    // have been edited during the run.
    let (latest, (record, had_review)) = Meeting::update_or(dir, meeting.clone(), |m| {
        // The new transcript numbers speakers its own way, so speakers start
        // over from attribution (automatic names, who is "me"); names read
        // from the video and merges were about the old voices. Names the
        // user typed go to whoever talks at the same moments now.
        let carried = previous
            .as_ref()
            .map(|p| {
                speakers::carry_typed_names(
                    &p.segments,
                    &m.speakers,
                    &m.participants,
                    &transcript.segments,
                )
            })
            .unwrap_or_default();
        let mut fresh = speakers;
        for (id, typed) in carried {
            if let Some(s) = fresh.get_mut(&id) {
                s.name = typed.name;
                s.named_by = typed.named_by;
            }
        }
        m.speakers = fresh;
        m.merges.clear();
        m.kept_apart.clear();
        let had_review = m.names_review.take().is_some();
        m.stages.speakers = Stage::default();
        m.naming = None;
        if m.participants.is_empty() {
            m.participants = participants;
        }
        if m.language.is_none() || m.transcription.is_some() {
            m.language = detected.or(m.language.take());
        }
        let record = UsageRecord {
            at: Utc::now(),
            kind: UsageKind::Transcription,
            provider: resolved.provider.id.to_string(),
            model: resolved.model.clone(),
            meeting_id: Some(m.id.clone()),
            meeting_title: Some(m.title.clone()),
            audio_ms: Some(audio_ms),
            input_tokens: None,
            output_tokens: None,
            cache_read_tokens: None,
            cache_write_tokens: None,
            cost_usd: reported
                .or_else(|| pricing::stt_cost(resolved.provider.id, &resolved.model, audio_ms)),
            cost_reported: reported.is_some(),
        };
        m.usage.push(record.clone());
        m.transcription = Some(ProviderInfo {
            provider: resolved.provider.id.to_string(),
            model: resolved.model,
            at: Utc::now(),
            template: None,
            failed,
        });
        m.stages.transcribe.set(StageStatus::Done, None);
        (record, had_review)
    })?;
    if had_review {
        let _ = std::fs::remove_dir_all(crate::naming::review_frames_dir(&latest.id));
    }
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

    #[tokio::test]
    async fn no_part_is_started_after_one_failed() {
        let started = std::sync::Mutex::new(Vec::new());
        let result: Result<Vec<u32>, String> = until_error((0..10).collect(), 2, |i: u32| {
            started.lock().unwrap().push(i);
            async move {
                tokio::task::yield_now().await;
                if i == 2 {
                    Err(format!("part {i}"))
                } else {
                    Ok(i)
                }
            }
        })
        .await;
        assert_eq!(result, Err("part 2".into()));
        let started = started.into_inner().unwrap();
        assert!(started.len() <= 4, "{started:?}");

        let all: Result<Vec<u32>, String> =
            until_error((0..5).collect(), 2, |i: u32| async move { Ok(i * 2) }).await;
        assert_eq!(all, Ok(vec![0, 2, 4, 6, 8]));
    }

    #[test]
    fn cost_estimates() {
        let c = estimate_stt_cost("xai", 3_600_000, Strategy::Mixed).unwrap();
        assert!((c - 0.10).abs() < 1e-9);
        assert!(estimate_stt_cost("anthropic", 1, Strategy::Mixed).is_none());
        assert_eq!(upload_kbps(24 * 1024 * 1024), 16);
    }

    #[test]
    fn provider_reported_costs_add_up() {
        let part = |cost: f64| serde_json::json!({"usage": {"seconds": 450.0, "cost": cost}});
        let total = reported_cost(&[part(0.03), part(0.0275)]).unwrap();
        assert!((total - 0.0575).abs() < 1e-12);
        // One answer without a cost: estimate instead.
        assert_eq!(
            reported_cost(&[part(0.03), serde_json::json!({"segments": []})]),
            None
        );
        assert_eq!(reported_cost(&[]), None);
    }
}
