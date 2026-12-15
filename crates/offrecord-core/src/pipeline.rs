//! Processing stages run on a meeting folder. Stage status is stored in
//! `meeting.json`, so it survives restarts and index rebuilds.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use futures_util::{StreamExt, stream};
use serde_json::json;

use crate::attribution::{self, ME, REMOTE, Tracks};
use crate::audio::{self, PartRange, UploadLimits, UploadPart};
use crate::config::Config;
use crate::ffmpeg::{Ffmpeg, FfmpegError};
use crate::fsutil;
use crate::meeting::{FailedAttempt, Meeting, ProviderInfo, Stage, StageStatus};
use crate::pricing;
use crate::providers::{ResolveError, stt_candidates};
use crate::speech::{self, Line};
use crate::stitch::{PartTranscript, stitch};
use crate::stt::{Capabilities, SttError, SttRequest, SttResult, Transcriber};
use crate::time::Timestamp;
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
    /// Transcribed and paid for (the record says what), but the meeting was
    /// deleted meanwhile.
    #[error("the meeting's folder was deleted")]
    Gone(Box<UsageRecord>),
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

impl Strategy {
    fn of(caps: &Capabilities, has_tracks: bool) -> Self {
        if has_tracks && !caps.diarization {
            Self::Split
        } else {
            Self::Mixed
        }
    }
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
/// Parts in flight at once, each encoded and then sent. Some providers need
/// short parts (OpenRouter), so an hour is several of them.
const PARALLEL_PARTS: usize = 8;

/// Lines of speech in flight at once, for models that get one line at a
/// time: an hour's call has hundreds, each answered in about a second.
const PARALLEL_LINES: usize = 16;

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
/// nothing still writes to the work folder when the next provider starts;
/// `failed` is set for them, so that they don't ask again.
async fn until_error<T, R, E, F>(
    items: Vec<T>,
    at_once: usize,
    failed: &AtomicBool,
    run: impl Fn(T) -> F,
) -> Result<Vec<R>, E>
where
    F: Future<Output = Result<R, E>>,
{
    let results: Vec<Option<Result<R, E>>> = stream::iter(items)
        .map(|item| {
            let run = &run;
            async move {
                if failed.load(Ordering::Relaxed) {
                    return None;
                }
                let result = run(item).await;
                // The first error says why. Those after it are often only
                // requests that stopped asking.
                if result.is_err() && failed.swap(true, Ordering::Relaxed) {
                    return None;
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
    let failed = AtomicBool::new(false);
    let results = until_error(planned, PARALLEL_PARTS, &failed, |(i, range)| {
        tracing::info!(
            part = i + 1,
            of = count,
            from_ms = range.start_ms,
            to_ms = range.end_ms,
            "transcribing"
        );
        transcribe_part(stt, req, &job, range, 0, &failed)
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
    stop: &AtomicBool,
) -> Result<Vec<(UploadPart, SttResult)>, PipelineError> {
    let part = job.encode(range).await?;
    let can_halve =
        halvings < MAX_HALVINGS && range.end_ms.saturating_sub(range.start_ms) >= 120_000;
    match stt.transcribe(&part.path, req, stop, can_halve).await {
        Ok(r) => Ok(vec![(part, r)]),
        Err(e) if e.is_too_long() && can_halve && !stop.load(Ordering::Relaxed) => {
            tracing::warn!("the provider turned down a part, halving it: {e}");
            let [a, b] = audio::halve(&job.envelope, range);
            let mut out = Box::pin(transcribe_part(stt, req, job, a, halvings + 1, stop)).await?;
            out.extend(Box::pin(transcribe_part(stt, req, job, b, halvings + 1, stop)).await?);
            Ok(out)
        }
        Err(e) => Err(e.into()),
    }
}

/// Lines this long tell their language reliably.
const SURE_MS: u64 = 3_000;
/// A language counts for the rest of the recording from this share of the
/// talk on, in percent.
const LANGUAGE_SHARE: u64 = 10;
/// Stands in for a line the provider would not transcribe, so the user sees
/// that something was said there and can listen to it.
const NOT_TRANSCRIBED: &str = "[not transcribed]";

/// The languages worth expecting in short lines, most spoken first.
fn expected_languages(heard: &BTreeMap<String, u64>) -> Vec<String> {
    let total: u64 = heard.values().sum();
    let mut out: Vec<(&String, u64)> = heard
        .iter()
        .map(|(code, ms)| (code, *ms))
        .filter(|(_, ms)| ms * 100 >= total * LANGUAGE_SHARE)
        .collect();
    out.sort_by_key(|(_, ms)| std::cmp::Reverse(*ms));
    out.into_iter().map(|(code, _)| code.clone()).collect()
}

/// How many of `lines` may fail, after asking again, before the whole
/// recording counts as failed: one odd line must not lose an hour's call.
fn failures_allowed(lines: usize) -> usize {
    if lines < 10 { 0 } else { (lines / 50).max(1) }
}

/// What the provider charges for, when it says (`usage.seconds`: OpenAI
/// rounds every request up to a second).
fn billed_ms(raw: &serde_json::Value) -> Option<u64> {
    let seconds = raw.pointer("/usage/seconds")?.as_f64()?;
    (seconds.is_finite() && seconds >= 0.0).then(|| (seconds * 1000.0).round() as u64)
}

/// Transcribes lines of speech one request each, for models that return
/// text without times: the line's own time is the time of its text. Long
/// lines go first; the languages heard in them are hints for the short ones.
/// Lines that got no answer are asked for once more at the end: a service
/// that was away for a moment loses all the lines under way then, a gap in
/// one place of the call. Only lines lost twice count as failures.
async fn transcribe_lines(
    stt: &Transcriber,
    req: &SttRequest,
    sides: &[Side],
) -> Result<Heard, PipelineError> {
    let mut queue: Vec<(&Side, Line)> = sides
        .iter()
        .flat_map(|side| side.lines.iter().map(move |line| (side, *line)))
        .collect();
    queue.sort_by_key(|(_, line)| line.start_ms);
    tracing::info!(lines = queue.len(), "transcribing line by line");
    let length = |i: &usize| queue[*i].1.end_ms - queue[*i].1.start_ms;
    let (mut first, mut rest): (Vec<usize>, Vec<usize>) =
        (0..queue.len()).partition(|i| length(i) >= SURE_MS);
    if first.is_empty() {
        // Only short lines: the longest third goes first.
        rest.sort_by_key(|i| std::cmp::Reverse(length(i)));
        let others = rest.split_off(rest.len().div_ceil(3));
        (first, rest) = (rest, others);
    }

    let mut answers: Vec<Option<SttResult>> = vec![None; queue.len()];
    let lost = AtomicUsize::new(0);
    let failed = AtomicBool::new(false);
    let allowed = failures_allowed(queue.len());
    let mut refused = None;
    // Every line names its own language: the one spoken longest is the
    // meeting's.
    let mut languages: BTreeMap<String, u64> = BTreeMap::new();
    for round in [Some(first), Some(rest), None] {
        let again = round.is_none();
        let missing = || (0..queue.len()).filter(|i| answers[*i].is_none());
        let round = round.unwrap_or_else(|| missing().collect());
        let req = SttRequest {
            expected: expected_languages(&languages),
            ..req.clone()
        };
        let replies = until_error(round, PARALLEL_LINES, &failed, |i| {
            let (side, line) = queue[i];
            let (req, lost, failed) = (&req, &lost, &failed);
            async move {
                match transcribe_line(stt, req, &side.job, line.audio, failed).await {
                    Ok(answer) => Ok((i, Ok(answer))),
                    Err(PipelineError::Stt(e))
                        if !e.stops_everything()
                            && (again
                                || lost.fetch_add(1, Ordering::Relaxed)
                                    < allowed + PARALLEL_LINES) =>
                    {
                        tracing::warn!(at_ms = line.start_ms, "a line is missing: {e}");
                        Ok((i, Err(e)))
                    }
                    Err(e) => Err(e),
                }
            }
        })
        .await?;
        for (i, answer) in replies {
            match answer {
                Ok(a) => {
                    if let Some(code) = a.language.as_ref().filter(|_| !is_silent(&a)) {
                        *languages.entry(code.clone()).or_insert(0) += length(&i);
                    }
                    answers[i] = Some(a);
                }
                Err(e) => refused = Some(e),
            }
        }
    }
    if answers.iter().filter(|a| a.is_none()).count() > allowed
        && let Some(e) = refused
    {
        return Err(e.into());
    }

    let mut heard = Heard::default();
    let mut sent_ms = 0;
    for ((side, line), answer) in queue.iter().zip(answers) {
        let text = match &answer {
            Some(a) => transcript::join_words(a.segments.iter().map(|s| s.text.as_str())),
            None => NOT_TRANSCRIBED.to_string(),
        };
        if !text.is_empty() {
            heard.segments.push(Segment {
                start_ms: line.start_ms,
                end_ms: line.end_ms,
                speaker: side.speaker.map(String::from),
                original_speaker: None,
                text,
                words: Vec::new(),
            });
        }
        heard.lines.push(json!({
            "speaker": side.speaker,
            "start_ms": line.audio.start_ms,
            "end_ms": line.audio.end_ms,
        }));
        let raw = answer.map_or(serde_json::Value::Null, |a| {
            sent_ms += billed_ms(&a.raw).unwrap_or(line.audio.end_ms - line.audio.start_ms);
            a.raw
        });
        heard.raws.push(raw);
    }
    heard.sent_ms = Some(sent_ms);
    heard.language = expected_languages(&languages).into_iter().next();
    Ok(heard)
}

fn is_silent(answer: &SttResult) -> bool {
    answer.segments.iter().all(|s| s.text.trim().is_empty())
}

/// One side of a call (or a whole recording with one track) to transcribe
/// line by line.
struct Side {
    job: PartJob,
    speaker: Option<&'static str>,
    lines: Vec<Line>,
}

async fn transcribe_line(
    stt: &Transcriber,
    req: &SttRequest,
    job: &PartJob,
    range: PartRange,
    stop: &AtomicBool,
) -> Result<SttResult, PipelineError> {
    let part = job.encode(range).await?;
    match stt.transcribe_line(&part.path, req, stop).await {
        // The hint is ours, not the user's: never lose a line over it.
        Err(e) if e.is_refusal() && !req.expected.is_empty() => {
            let req = SttRequest {
                expected: Vec::new(),
                ..req.clone()
            };
            Ok(stt.transcribe_line(&part.path, &req, stop).await?)
        }
        answer => Ok(answer?),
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
    let _ = std::fs::remove_dir_all(dir.join(".work"));
    Meeting::clear_old_place(dir);
    if let Ok(dir) = Meeting::whereabouts(dir, &meeting.id) {
        // They went along when the folder was renamed.
        let _ = std::fs::remove_dir_all(dir.join(".work"));
        if let Err(e) = &result {
            Meeting::update_or(&dir, meeting, |m| {
                m.stages
                    .transcribe
                    .set(StageStatus::Failed, Some(e.to_string()));
            })?;
        }
    }
    result
}

/// What one provider made of a recording.
#[derive(Debug)]
struct Heard {
    segments: Vec<Segment>,
    language: Option<String>,
    raws: Vec<serde_json::Value>,
    /// What each of `raws` answers, when lines were sent one by one.
    lines: Vec<serde_json::Value>,
    strategy: Strategy,
    /// Audio sent, when it was not the recording as a whole.
    sent_ms: Option<u64>,
}

impl Default for Heard {
    fn default() -> Self {
        Self {
            segments: Vec::new(),
            language: None,
            raws: Vec::new(),
            lines: Vec::new(),
            strategy: Strategy::Mixed,
            sent_ms: None,
        }
    }
}

/// One provider's attempt.
async fn attempt(
    ff: &Ffmpeg,
    stt: &Transcriber,
    media_path: &Path,
    tracks: Option<&(PathBuf, PathBuf)>,
    envelopes: Option<&Tracks<'_>>,
    work: &Path,
    language: Option<String>,
) -> Result<Heard, PipelineError> {
    let caps = stt.capabilities();
    let strategy = Strategy::of(&caps, tracks.is_some());
    let req = SttRequest {
        language,
        expected: Vec::new(),
        diarize: caps.diarization,
    };
    let mut heard = if caps.timestamps {
        attempt_whole(ff, stt, media_path, tracks, envelopes, work, &req, strategy).await?
    } else {
        let side = |source: &Path, stem: &str, speaker, lines| Side {
            job: PartJob {
                ff: ff.clone(),
                source: source.to_path_buf(),
                dir: work.to_path_buf(),
                stem: stem.to_string(),
                kbps: upload_kbps(caps.max_upload_bytes),
                envelope: Arc::default(),
            },
            speaker,
            lines,
        };
        let sides = match (strategy, tracks, envelopes) {
            (Strategy::Split, Some((mic, remote)), Some(levels)) => {
                let (mine, theirs) = speech::call_lines(levels.mic, levels.remote);
                vec![
                    side(mic, "mic", Some(ME), mine),
                    side(remote, "remote", Some(REMOTE), theirs),
                ]
            }
            _ => {
                let levels = audio::loudness_envelope(ff, media_path)?;
                vec![side(media_path, "mix", None, speech::lines(&levels))]
            }
        };
        transcribe_lines(stt, &req, &sides).await?
    };
    heard.strategy = strategy;
    heard.segments.sort_by_key(|s| (s.start_ms, s.end_ms));
    Ok(heard)
}

/// Sends whole files, for models that say when each line was spoken.
#[allow(clippy::too_many_arguments)]
async fn attempt_whole(
    ff: &Ffmpeg,
    stt: &Transcriber,
    media_path: &Path,
    tracks: Option<&(PathBuf, PathBuf)>,
    envelopes: Option<&Tracks<'_>>,
    work: &Path,
    req: &SttRequest,
    strategy: Strategy,
) -> Result<Heard, PipelineError> {
    let (segments, language, raws) = match (strategy, tracks) {
        (Strategy::Split, Some((mic, remote))) => {
            let (mut mine, lang_a, mut raw_a) =
                transcribe_file(ff, stt, mic, work, "mic", req, None).await?;
            let (mut theirs, lang_b, raw_b) =
                transcribe_file(ff, stt, remote, work, "remote", req, None).await?;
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
        _ => transcribe_file(ff, stt, media_path, work, "mix", req, envelopes).await?,
    };
    Ok(Heard {
        segments,
        language,
        raws,
        ..Heard::default()
    })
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
    let (
        resolved,
        Heard {
            segments,
            language: detected,
            raws,
            lines,
            strategy,
            sent_ms,
        },
    ) = outcome.expect("loop returns on the last candidate");
    // What the provider says it charged (before the answers are stored).
    let reported = reported_cost(&raws);

    // What this cost: what the provider charged when it says (OpenRouter
    // does, overlaps between parts included), else an estimate from the
    // audio sent (both tracks in split mode, only the speech when it went
    // line by line).
    let place = Meeting::whereabouts(dir, &meeting.id);
    let duration = |p: &Path| {
        let now = match (&place, p.strip_prefix(dir)) {
            (Ok(place), Ok(file)) => place.join(file),
            _ => p.to_path_buf(),
        };
        let probed = ff.probe(&now).ok().and_then(|i| i.duration_ms);
        probed.or(meeting.duration_ms).unwrap_or(0)
    };
    let audio_ms = match (sent_ms, &strategy, &tracks) {
        (Some(ms), ..) => ms,
        (None, Strategy::Split, Some((mic, remote))) => duration(mic) + duration(remote),
        _ => duration(&media_path),
    };
    let record = UsageRecord {
        at: Timestamp::now(),
        kind: UsageKind::Transcription,
        provider: resolved.provider.id.to_string(),
        model: resolved.model.clone(),
        meeting_id: Some(meeting.id.clone()),
        meeting_title: Some(meeting.title.clone()),
        audio_ms: Some(audio_ms),
        input_tokens: None,
        output_tokens: None,
        cache_read_tokens: None,
        cache_write_tokens: None,
        cost_usd: reported
            .or_else(|| pricing::stt_cost(resolved.provider.id, &resolved.model, audio_ms)),
        cost_reported: reported.is_some(),
    };
    let Ok(place) = place else {
        return Err(PipelineError::Gone(Box::new(record)));
    };
    let dir = place.as_path();

    // Keep the provider's raw output so attribution can be redone for free.
    let raw_dir = dir.join("raw");
    let mut raw = json!({
        "provider": resolved.provider.id,
        "model": resolved.model,
        "strategy": format!("{strategy:?}").to_lowercase(),
        "responses": raws,
    });
    if !lines.is_empty() {
        // The answers have no times of their own.
        raw["lines"] = lines.into();
    }
    fsutil::write_json_atomic(
        &raw_dir.join(format!("stt-{}.json", resolved.provider.id)),
        &raw,
    )?;

    let call_page = attribution::read_call_page(dir);
    let speakers = attribution::attribute(&segments, track_levels, &call_page);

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
                    &speakers,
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
            m.participants = call_page.participants;
        }
        if m.language.is_none() || m.transcription.is_some() {
            m.language = detected.or(m.language.take());
        }
        let record = UsageRecord {
            meeting_title: Some(m.title.clone()),
            ..record
        };
        m.usage.push(record.clone());
        m.transcription = Some(ProviderInfo {
            provider: resolved.provider.id.to_string(),
            model: resolved.model,
            at: Timestamp::now(),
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

/// Estimated speech-to-text cost in USD for a meeting of `duration_ms`,
/// with the microphone and the meeting on separate tracks or not.
pub fn estimate_stt_cost(
    provider: &str,
    model: &str,
    duration_ms: u64,
    has_tracks: bool,
) -> Option<f64> {
    let caps = crate::stt::capabilities(provider, model)?;
    let per_hour = pricing::stt_price_per_hour(provider, model)
        .or_else(|| crate::providers::spec(provider)?.stt_usd_per_hour)?;
    let hours = duration_ms as f64 / 3_600_000.0;
    // Whole tracks cost twice the call. Line by line only the speech is
    // sent, and the two sides mostly take turns.
    let twice = caps.timestamps && Strategy::of(&caps, has_tracks) == Strategy::Split;
    Some(per_hour * hours * if twice { 2.0 } else { 1.0 })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn no_part_is_started_after_one_failed() {
        let started = std::sync::Mutex::new(Vec::new());
        let failed = AtomicBool::new(false);
        let result: Result<Vec<u32>, String> =
            until_error((0..10).collect(), 2, &failed, |i: u32| {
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
        assert!(failed.load(Ordering::Relaxed));

        // The one that failed first is reported, not the first in order.
        let failed = AtomicBool::new(false);
        let result: Result<Vec<u32>, String> =
            until_error((0..3).collect(), 3, &failed, |i: u32| async move {
                for _ in 0..(3 - i) * 10 {
                    tokio::task::yield_now().await;
                }
                Err(format!("part {i}"))
            })
            .await;
        assert_eq!(result, Err("part 2".into()));
        let started = started.into_inner().unwrap();
        assert!(started.len() <= 4, "{started:?}");

        let all: Result<Vec<u32>, String> = until_error(
            (0..5).collect(),
            2,
            &AtomicBool::new(false),
            |i: u32| async move { Ok(i * 2) },
        )
        .await;
        assert_eq!(all, Ok(vec![0, 2, 4, 6, 8]));
    }

    #[test]
    fn cost_estimates() {
        let hour = |provider, model, tracks| {
            estimate_stt_cost(provider, model, 3_600_000, tracks).unwrap()
        };
        let near = |a: f64, b: f64| (a - b).abs() < 1e-9;
        assert!(near(hour("xai", "grok-voice-transcribe-2.0", true), 0.10));
        // Only the speech is sent, so two tracks cost no more than one.
        assert!(near(hour("openai", "gpt-transcribe", true), 0.27));
        assert!(near(hour("openai", "gpt-transcribe", false), 0.27));
        // Two whole tracks.
        assert!(near(
            hour("openrouter", "deepgram/nova-3", true),
            2.0 * 0.258
        ));
        assert!(estimate_stt_cost("anthropic", "claude-opus-5-5", 1, true).is_none());
        assert_eq!(upload_kbps(24 * 1024 * 1024), 16);
    }

    #[test]
    fn short_lines_expect_the_languages_of_the_long_ones() {
        let heard = |list: &[(&str, u64)]| -> BTreeMap<String, u64> {
            list.iter().map(|(c, ms)| (c.to_string(), *ms)).collect()
        };
        // Mostly Russian, some English, and one line taken for Chinese.
        let calls = heard(&[("en", 60_000), ("ru", 500_000), ("zh", 900)]);
        assert_eq!(expected_languages(&calls), ["ru", "en"]);
        assert!(expected_languages(&heard(&[])).is_empty());
    }

    #[test]
    fn a_few_lines_may_fail_in_a_long_recording() {
        assert_eq!(failures_allowed(1), 0);
        assert_eq!(failures_allowed(30), 1);
        assert_eq!(failures_allowed(800), 16);
    }

    #[test]
    fn lines_count_as_billed() {
        assert_eq!(
            billed_ms(&json!({"text": "Hi.", "usage": {"type": "duration", "seconds": 2}})),
            Some(2_000)
        );
        assert_eq!(billed_ms(&json!({"text": "Hi."})), None);
        let tokens = json!({"usage": {"type": "tokens", "input_tokens": 14}});
        assert_eq!(billed_ms(&tokens), None);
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
