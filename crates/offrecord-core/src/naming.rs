//! Names speakers from the video of a meeting.
//!
//! Call apps mark who is talking: a colored outline around their tile, a
//! speaking indicator next to their name, or the main tile of a layout that
//! follows whoever talks. A frame taken while one voice talks alone shows
//! that voice's name. A few such frames per speaker go, in one request, to
//! the notes provider (a model that sees images), which reads in each frame
//! the name marked as talking. It is never told which voice a frame belongs
//! to: the answers are tallied per speaker here, so a voice is named only
//! when its frames agree, and a frame the model misread is outvoted.
//!
//! Voices these frames leave open, because nobody could be read in them or
//! because they show different people, get one second look at other moments
//! ([`crate::voices`]): one more request, never a third. A voice that turns
//! out to be several people (some diarizers glue two together, and a model
//! that doesn't tell voices apart leaves everyone but the user under one
//! speaker, [`REMOTE`]) is split line by line.
//!
//! Two speakers whose frames show the same person are one person the
//! transcript split in two (a long recording is transcribed in parts, and
//! someone silent where two parts meet gets a new id; diarizers split
//! voices too). They are merged, marked as merged from the video, and can
//! be separated again ([`crate::speakers`]).
//!
//! Left alone: the user's own voice (found by the microphone, see
//! [`crate::attribution`]) and names the user typed.
//!
//! Right after transcription the changes go in at once ([`Mode::Apply`]):
//! every name is automatic then, and the notes wait for them. A meeting that
//! already had speakers gets a review instead ([`Mode::Review`]): the
//! changes, with the frames that show them, wait in `meeting.json` until the
//! user applies the ones they agree with ([`apply_review`]).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::attribution::{self, ME, REMOTE};
use crate::config::Config;
use crate::ffmpeg::{Ffmpeg, FfmpegError};
use crate::llm::{Image, JsonRequest, LlmClient, LlmError};
use crate::meeting::{
    ChosenBy, FailedAttempt, MediaKind, Meeting, NameChange, NamesReview, Participant,
    ProviderInfo, ReviewFrame, Speaker, StageStatus, Unclear, VoiceSplit, Why,
};
use crate::pricing::{self, TokenUsage};
use crate::providers::{ResolveError, Resolved, llm_candidates};
use crate::transcript::{self, Segment, Transcript, format_timestamp};
use crate::usage::{UsageKind, UsageRecord};
use crate::voices::{self, Found, Frames, Known};
use crate::{fsutil, paths, secrets, speakers};

/// The model's answers, with the moments they were asked about.
pub const RAW_FILE: &str = "raw/names-video.json";

/// A voice must talk alone this long for a frame to be taken in the middle of
/// it.
const MIN_SOLO_MS: u64 = 2_500;
/// A voice that never does is looked at as its longest lines end, if they are
/// this long: by then the mark has come (in a real call it was right for 34
/// of 35 such lines, and for 6 of 10 shorter ones).
const MIN_LINE_MS: u64 = 1_000;
/// Apps mark a speaker after a moment of speech, and keep the mark a moment
/// after; frames are taken at least this far into a stretch.
const LEAD_MS: u64 = 1_500;
/// Nobody else may talk this close to a stretch.
const GUARD_MS: u64 = 1_000;
/// Frames per speaker: three, and with more talk one for every minute of it, up
/// to eight. Whoever talks much under one name may be two people, and three
/// frames miss the second one too often. (A frame costs about 1,200 tokens.)
const PER_SPEAKER: usize = 3;
const PER_TALKER: usize = 8;
const A_FRAME_MS: u64 = 60_000;
/// Frames of the first look in all.
const MAX_FRAMES: usize = 24;
/// Everyone but the user as one speaker gets two frames from each of this
/// many equal parts of the call, enough to notice a second person.
const LONE_PARTS: usize = 6;
/// Frames of the user talking, to learn the name on their own tile.
pub(crate) const OWN_FRAMES: usize = 5;
/// Wide enough to read names on small tiles.
const FRAME_WIDTH: u32 = 1280;
/// Reading one frame takes a moment; a video with few keyframes makes
/// ffmpeg decode from far before each point, and then the rest are skipped.
const FRAME_TIME_LIMIT: Duration = Duration::from_secs(30);
/// Two speakers who talk at the same moments this long are two people,
/// whatever the frames say.
const MAX_SHARED_MS: u64 = 1_500;
/// Frames shown per change in a review.
const REVIEW_FRAMES: usize = 3;

/// What naming does with what the frames show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mode {
    /// Change the speakers at once: a meeting just transcribed, whose names
    /// are all automatic.
    Apply,
    /// Keep the changes for the user to look at (`Meeting::names_review`),
    /// with the frames that show them in `frames_dir`.
    Review { frames_dir: PathBuf },
}

/// Where the frames of a meeting's review are kept: the app data cache, so
/// the library holds only the meeting's own files. A lost cache costs only
/// the pictures in the review.
pub fn review_frames_dir(meeting_id: &str) -> PathBuf {
    paths::app_data_dir()
        .join("cache")
        .join("names-review")
        .join(meeting_id)
}

#[derive(Debug, thiserror::Error)]
pub enum NamingError {
    #[error(transparent)]
    Provider(#[from] ResolveError),
    #[error(transparent)]
    Llm(#[from] LlmError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("could not read frames from the video: {0}")]
    Ffmpeg(#[from] FfmpegError),
    #[error("the meeting has no video")]
    NoVideo,
    #[error("the meeting has no transcript yet")]
    NoTranscript,
    #[error("credential store: {0}")]
    Secrets(String),
    #[error("the model's answer did not have the expected shape: {0}")]
    Shape(String),
    #[error("every provider failed to read the video: {0}")]
    AllFailed(String),
}

impl NamingError {
    /// Whether another provider might succeed where this one failed. A
    /// model that can't see images answers with an error of its own (often
    /// 400), so any answer that is an error hands over.
    pub fn should_failover(&self) -> bool {
        match self {
            Self::Llm(LlmError::Api { .. }) => true,
            Self::Llm(e) => e.should_failover(),
            Self::Shape(_) | Self::Secrets(_) => true,
            _ => false,
        }
    }
}

/// A moment to look at: `speaker` talks alone around `at_ms`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Moment {
    pub speaker: String,
    pub at_ms: u64,
}

/// What the model read in one frame.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sighting {
    /// The name shown for whoever is marked as talking; empty when nobody
    /// clearly is.
    #[serde(default)]
    pub speaker: String,
    /// The one marked as talking is the person who recorded the call.
    #[serde(default)]
    pub is_self: bool,
    /// Every participant name readable in the frame.
    #[serde(default)]
    pub names: Vec<String>,
    /// What can be read of the name of whoever is marked, when something
    /// covers the rest and nothing tells what it is (`speaker` is empty then).
    #[serde(skip)]
    pub cut: String,
}

impl Sighting {
    /// Whether somebody is marked whose name can't be read whole, and who is
    /// not the one called `name`.
    pub(crate) fn marks_other_than(&self, name: &str) -> bool {
        !self.cut.is_empty() && !fits(&self.cut, name)
    }
}

/// What a speaker's frames agree on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verdict {
    pub name: Option<String>,
    pub is_self: bool,
}

/// What naming changed, or (in a review) suggests.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Outcome {
    pub frames: usize,
    pub named: usize,
    pub merged: usize,
    /// Parts of speakers that are somebody else.
    pub split: usize,
    /// Changes waiting for the user's review.
    pub review: usize,
}

/// Every stretch where one voice talks alone, by voice: its length and when
/// to look at it. `skip` leaves voices out.
pub(crate) fn solo_stretches<'a>(
    segments: &'a [Segment],
    skip: &dyn Fn(&str) -> bool,
) -> BTreeMap<&'a str, Vec<(u64, u64)>> {
    let mut stretches: BTreeMap<&str, Vec<(u64, u64)>> = BTreeMap::new();
    for s in segments {
        let Some(id) = s.speaker.as_deref() else {
            continue;
        };
        if skip(id) {
            continue;
        }
        let mut free = vec![(s.start_ms, s.end_ms)];
        for o in segments {
            if o.speaker.as_deref() == Some(id)
                || o.end_ms + GUARD_MS <= s.start_ms
                || o.start_ms >= s.end_ms + GUARD_MS
            {
                continue;
            }
            free = subtract(
                &free,
                o.start_ms.saturating_sub(GUARD_MS),
                o.end_ms + GUARD_MS,
            );
        }
        for (a, b) in free {
            let len = b.saturating_sub(a);
            if len >= MIN_LINE_MS {
                let at = if len >= MIN_SOLO_MS {
                    sample_time(s, a, b)
                } else {
                    b
                };
                stretches.entry(id).or_default().push((len, at));
            }
        }
    }
    for all in stretches.values_mut() {
        if all.iter().any(|(len, _)| *len >= MIN_SOLO_MS) {
            all.retain(|(len, _)| *len >= MIN_SOLO_MS);
        }
    }
    stretches
}

/// The moments to look at first: [`MAX_FRAMES`] at most. With everyone but the
/// user as one speaker, some show the user talking: whose of the names in the
/// frames is theirs shows then.
fn first_look(segments: &[Segment], skip: &dyn Fn(&str) -> bool) -> Vec<Moment> {
    let of_remote = |s: &Segment| s.speaker.as_deref() == Some(REMOTE);
    let own = if segments.iter().any(of_remote) && !skip(REMOTE) {
        OWN_FRAMES
    } else {
        0
    };
    let mut out = pick_moments(segments, skip, MAX_FRAMES - own);
    if out.iter().any(|m| m.speaker == REMOTE) {
        out.extend(pick_moments(segments, &|id| id != ME, own));
        out.sort_by_key(|m| m.at_ms);
    }
    out
}

/// Speakers to name, and when each talks alone: `most` moments in all, more
/// for those who talk more (see [`PER_SPEAKER`]), in time order. `skip` leaves
/// speakers out.
pub fn pick_moments(segments: &[Segment], skip: &dyn Fn(&str) -> bool, most: usize) -> Vec<Moment> {
    let stretches = solo_stretches(segments, skip);
    let mut talk: HashMap<&str, u64> = HashMap::new();
    for s in segments {
        if let Some(id) = s.speaker.as_deref() {
            *talk.entry(id).or_insert(0) += s.end_ms.saturating_sub(s.start_ms);
        }
    }

    let talk = |id: &str| talk.get(id).copied().unwrap_or(0);
    let mut ids: Vec<&str> = stretches.keys().copied().collect();
    ids.sort_by_key(|id| std::cmp::Reverse(talk(id)));
    ids.truncate(most);
    // Everybody's share first, the rest to those who talk most.
    let share = (most / ids.len().max(1)).min(PER_SPEAKER);
    let mut room = most - share * ids.len();
    let mut out: Vec<Moment> = Vec::new();
    for id in ids {
        let all = &stretches[id];
        let wanted = match id {
            REMOTE => 2 * LONE_PARTS,
            ME => OWN_FRAMES,
            _ => ((talk(id) / A_FRAME_MS) as usize).clamp(PER_SPEAKER, PER_TALKER),
        };
        let more = wanted.saturating_sub(share).min(room);
        let mut chosen = match id {
            REMOTE if share + more >= 2 * LONE_PARTS => spread(all, LONE_PARTS),
            _ => voices::evenly(all, share + more),
        };
        chosen.truncate(share + more);
        room -= more.min(chosen.len().saturating_sub(share));
        // Somebody whose lines a diarizer gave to this voice may only have
        // short ones.
        let middle = chosen.len() / 2;
        if chosen.len() >= PER_SPEAKER
            && id != REMOTE
            && id != ME
            && let Some((_, at)) = all.iter().min()
            && !chosen.contains(at)
        {
            chosen[middle] = *at;
        }
        out.extend(chosen.into_iter().map(|at_ms| Moment {
            speaker: id.to_string(),
            at_ms,
        }));
    }
    out.sort_by_key(|m| m.at_ms);
    out
}

/// Moments all over the call: in each of `parts` equal parts of it the
/// longest stretch and the shortest. Someone who only puts in a sentence now
/// and then is never in the longest ones.
fn spread(stretches: &[(u64, u64)], parts: usize) -> Vec<u64> {
    let times = || stretches.iter().map(|(_, at)| *at);
    let (Some(first), Some(last)) = (times().min(), times().max()) else {
        return Vec::new();
    };
    let part = (last - first) / parts as u64 + 1;
    let mut by_part: BTreeMap<u64, Vec<(u64, u64)>> = BTreeMap::new();
    for &(len, at) in stretches {
        by_part
            .entry((at - first) / part)
            .or_default()
            .push((len, at));
    }
    let mut out: Vec<u64> = by_part
        .into_values()
        .flat_map(|mut all| {
            all.sort();
            [all[0].1, all[all.len() - 1].1]
        })
        .collect();
    out.sort();
    out.dedup();
    out
}

/// The user's names: on the call page or given to the speaker found by the
/// microphone.
fn user_names(meeting: &Meeting) -> impl Iterator<Item = &str> {
    let mine = meeting.speakers.values().filter(|s| s.is_me);
    let listed = meeting.participants.iter().filter(|p| p.is_self);
    mine.map(|s| s.name.as_str())
        .filter(|name| *name != "Me")
        .chain(listed.map(|p| p.name.as_str()))
}

/// The names known without the frames.
#[derive(Debug, Clone, Default)]
struct Listed {
    /// The user's, and the other participants' from the call page.
    user: Vec<String>,
    others: Vec<String>,
}

impl Listed {
    fn new(call_page: &[Participant], meeting: &Meeting) -> Self {
        let others = call_page.iter().filter(|p| !p.is_self);
        Self {
            user: user_names(meeting).map(String::from).collect(),
            others: others.map(|p| p.name.clone()).collect(),
        }
    }

    fn all(&self) -> impl Iterator<Item = &String> {
        self.others.iter().chain(&self.user)
    }

    fn known<'a>(&self, meeting: &'a Meeting) -> Known<'a> {
        let me = meeting.speakers.iter().find(|(_, s)| s.is_me);
        Known {
            me: me.map(|(id, _)| id.as_str()),
            user: self.user.iter().map(|n| name_key(n)).collect(),
            others: self.others.iter().map(|n| name_key(n)).collect(),
        }
    }
}

/// Whether the call page told who [`REMOTE`] is: it listed exactly one other
/// person. (The meeting's own list may also hold names read in frames, the
/// user's among them.)
fn named_by_call_page(call_page: &[Participant]) -> bool {
    call_page.iter().filter(|p| !p.is_self).count() == 1
}

/// `ranges` without `[a, b)`.
fn subtract(ranges: &[(u64, u64)], a: u64, b: u64) -> Vec<(u64, u64)> {
    let mut out = Vec::new();
    for &(s, e) in ranges {
        if b <= s || a >= e {
            out.push((s, e));
            continue;
        }
        if s < a {
            out.push((s, a));
        }
        if b < e {
            out.push((b, e));
        }
    }
    out
}

/// When to look in a stretch `[a, b)` of segment `s`: its middle, but past
/// the lead-in, and inside a word when word times are known (a pause in a
/// long sentence can take the mark away).
fn sample_time(s: &Segment, a: u64, b: u64) -> u64 {
    let at = a + ((b - a) / 2).max(LEAD_MS);
    s.words
        .iter()
        .map(|w| (w.start_ms + w.end_ms) / 2)
        .filter(|m| *m >= a + LEAD_MS && *m < b)
        .min_by_key(|m| m.abs_diff(at))
        .unwrap_or(at)
}

/// How names are compared: case and spacing aside.
pub(crate) fn name_key(name: &str) -> String {
    name.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// What each speaker's frames agree on. A name needs a majority of the
/// frames that named anyone, and two frames when two or more were taken;
/// the same goes for "the person who recorded". Everyone but the user under
/// one speaker ([`REMOTE`]) is left out: a majority says little about who
/// else is in there (see [`crate::voices`]).
pub fn tally(moments: &[Moment], sightings: &[Sighting]) -> BTreeMap<String, Verdict> {
    struct Votes<'a> {
        frames: usize,
        selves: usize,
        names: Vec<(String, &'a str, usize)>,
        answered: usize,
        cut: Vec<&'a Sighting>,
    }
    let mut by_speaker: BTreeMap<&str, Votes<'_>> = BTreeMap::new();
    let pairs = moments.iter().zip(sightings);
    for (m, s) in pairs.filter(|(m, _)| m.speaker != REMOTE) {
        let v = by_speaker.entry(&m.speaker).or_insert(Votes {
            frames: 0,
            selves: 0,
            names: Vec::new(),
            answered: 0,
            cut: Vec::new(),
        });
        v.frames += 1;
        if s.is_self {
            v.selves += 1;
        }
        if !s.cut.is_empty() {
            v.cut.push(s);
        }
        let name = s.speaker.trim();
        if !name.is_empty() {
            v.answered += 1;
            let key = name_key(name);
            match v.names.iter_mut().find(|(k, _, _)| *k == key) {
                Some(entry) => entry.2 += 1,
                None => v.names.push((key, name, 1)),
            }
        }
    }
    let mut out = BTreeMap::new();
    for (id, v) in by_speaker {
        let needed = v.frames.min(2);
        let is_self = v.selves >= needed && v.selves * 2 > v.frames;
        // The first spelling of the name most frames show (first seen wins a tie).
        let top = v
            .names
            .iter()
            .enumerate()
            .max_by_key(|(i, (_, _, n))| (*n, std::cmp::Reverse(*i)))
            .map(|(_, e)| e);
        // A part of a name that isn't theirs is somebody else, whoever it is.
        let others = |name: &str| v.cut.iter().filter(|s| s.marks_other_than(name)).count();
        let name = top
            .filter(|(_, name, n)| *n >= needed && n * 2 > v.answered + others(name))
            .map(|(_, name, _)| name.to_string());
        if name.is_some() || is_self {
            out.insert(id.to_string(), Verdict { name, is_self });
        }
    }
    out
}

/// What to change in a meeting.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    /// (from, into), in order.
    pub merges: Vec<(String, String)>,
    /// Speaker id and the name read for them.
    pub names: Vec<(String, String)>,
    /// The speaker who recorded the call, when the meeting had none.
    pub me: Option<String>,
}

/// Whether the frames may change a speaker: one with lines, who is not the
/// user and has no name that the user typed.
fn is_open(meeting: &Meeting, transcript: &Transcript, id: &str) -> bool {
    let here = |s: &Segment| s.speaker.as_deref() == Some(id);
    transcript.segments.iter().any(here)
        && meeting
            .speakers
            .get(id)
            .is_none_or(|s| !s.is_me && !typed_by_user(s, &meeting.participants))
}

/// The splits the frames tell of, for the meeting as it is now. What is left of
/// a voice may be anybody's, so it loses a name that an earlier reading gave
/// all of it.
fn splits(meeting: &Meeting, found: &Found) -> Vec<VoiceSplit> {
    let names = meeting.speakers.values().map(|s| s.name.clone());
    let mut taken: BTreeSet<String> = names.collect();
    let mut rest: BTreeMap<&String, String> = BTreeMap::new();
    for voice in found.unclear.iter().filter(|u| u.why == Why::Unsure) {
        let speaker = meeting.speakers.get(&voice.speaker);
        if speaker.is_none_or(|s| s.named_by != Some(ChosenBy::Video)) {
            continue;
        }
        let name = if voice.speaker == REMOTE {
            "Others".to_string()
        } else {
            (1..)
                .map(|n| format!("Speaker {n}"))
                .find(|name| taken.insert(name.clone()))
                .expect("there is always a free number")
        };
        rest.insert(&voice.speaker, name);
    }
    let mut splits = found.splits.clone();
    for split in &mut splits {
        split.rest = rest.get(&split.from).cloned();
    }
    splits
}

/// Decides merges and names from the verdicts. Speakers the frames show as
/// the same person become one (the one who talks most keeps their id),
/// unless they talk at the same moments. Speakers the user named or who
/// are the user are left alone.
pub fn plan(
    meeting: &Meeting,
    transcript: &Transcript,
    verdicts: &BTreeMap<String, Verdict>,
) -> Plan {
    let talk = transcript.talk_time_ms();
    let has_me = meeting.speakers.values().any(|s| s.is_me);
    // Someone in the same room talks into the user's microphone, so the call
    // app marks the user's tile: the microphone, not the frames, says who
    // the user is.
    let mut user_names: Vec<String> = user_names(meeting).map(name_key).collect();
    user_names.push(name_key("Me"));
    // Speakers the user separated, or whoever has their lines by now.
    let apart = meeting.kept_apart.iter();
    let apart: Vec<[String; 2]> = apart
        .map(|[a, b]| [speakers::holder(meeting, a), speakers::holder(meeting, b)])
        .collect();
    // People, by name ("" for the person who recorded), with their ids.
    let mut people: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    for (id, v) in verdicts {
        if !is_open(meeting, transcript, id) {
            continue;
        }
        let key = if v.is_self {
            if has_me {
                // The microphone already found the user: frames that say
                // otherwise are not trusted.
                continue;
            }
            String::new()
        } else {
            match &v.name {
                Some(n) if has_me && user_names.contains(&name_key(n)) => continue,
                Some(n) => name_key(n),
                None => continue,
            }
        };
        people.entry(key).or_default().push(id);
    }

    let mut out = Plan::default();
    for (key, mut ids) in people {
        ids.sort_by_key(|id| (std::cmp::Reverse(talk.get(*id).copied().unwrap_or(0)), *id));
        let keeper = ids[0];
        let mut kept = vec![keeper];
        for id in &ids[1..] {
            if kept.iter().any(|k| {
                shared_ms(transcript, k, id) >= MAX_SHARED_MS
                    || apart.iter().any(|pair| speakers::is_pair(pair, k, id))
            }) {
                continue;
            }
            out.merges.push((id.to_string(), keeper.to_string()));
            kept.push(id);
        }
        if key.is_empty() {
            out.me = Some(keeper.to_string());
            if let Some(name) = verdicts[keeper].name.clone() {
                out.names.push((keeper.to_string(), name));
            }
        } else if let Some(name) = verdicts[keeper].name.clone() {
            out.names.push((keeper.to_string(), name));
        }
    }
    out
}

/// How long two speakers talk at the same moments.
fn shared_ms(t: &Transcript, a: &str, b: &str) -> u64 {
    let of = |id: &str| -> Vec<(u64, u64)> {
        t.segments
            .iter()
            .filter(|s| s.speaker.as_deref() == Some(id))
            .map(|s| (s.start_ms, s.end_ms))
            .collect()
    };
    let (xs, ys) = (of(a), of(b));
    let mut total = 0;
    for (a0, a1) in &xs {
        for (b0, b1) in &ys {
            total += (*a1).min(*b1).saturating_sub((*a0).max(*b0));
        }
    }
    total
}

/// Applies a plan; returns how many speakers were named and merged.
pub fn apply(meeting: &mut Meeting, transcript: &mut Transcript, plan: &Plan) -> (usize, usize) {
    let mut merged = 0;
    for (from, into) in &plan.merges {
        if speakers::merge(meeting, transcript, Some(from), into, ChosenBy::Video) > 0 {
            merged += 1;
        }
    }
    if let Some(id) = &plan.me {
        let self_name = meeting
            .participants
            .iter()
            .find(|p| p.is_self)
            .map(|p| p.name.clone());
        let s = meeting
            .speakers
            .entry(id.clone())
            .or_insert_with(|| crate::meeting::Speaker::new("Me", true));
        s.is_me = true;
        // The call page's name, else the one read below, else "Me".
        s.name = self_name.unwrap_or_else(|| "Me".into());
    }
    let mut named = 0;
    for (id, name) in &plan.names {
        if plan.me.as_ref() == Some(id) && meeting.participants.iter().any(|p| p.is_self) {
            // The call page's name for the user wins.
            continue;
        }
        let s = meeting
            .speakers
            .entry(id.clone())
            .or_insert_with(|| crate::meeting::Speaker::new(id.clone(), false));
        if name_key(&s.name) == name_key(name) {
            // Already so (the one participant the call page listed).
            continue;
        }
        s.name = name.clone();
        s.named_by = Some(ChosenBy::Video);
        named += 1;
    }
    (named, merged)
}

/// Participants seen in the frames, most often seen first, for meetings
/// whose call page listed none (desktop calls, imports).
fn participants_seen(sightings: &[Sighting]) -> Vec<crate::meeting::Participant> {
    let mut seen: Vec<(String, String, usize)> = Vec::new();
    for s in sightings {
        let mut in_frame: Vec<String> = Vec::new();
        for n in &s.names {
            let (name, key) = (n.trim(), name_key(n));
            if name.is_empty() || name.contains(CUT) || in_frame.contains(&key) {
                continue;
            }
            in_frame.push(key.clone());
            match seen.iter_mut().find(|(k, _, _)| *k == key) {
                Some(e) => e.2 += 1,
                None => seen.push((key, name.to_string(), 1)),
            }
        }
    }
    seen.sort_by_key(|(_, _, n)| std::cmp::Reverse(*n));
    seen.into_iter()
        .map(|(_, name, _)| crate::meeting::Participant {
            name,
            id: None,
            is_self: false,
        })
        .collect()
}

const SYSTEM: &str = "You read frames of a recorded video call for Offrecord, a meeting \
recorder. In each frame you find the participant the call app marks as talking at that \
moment and read their name as the app shows it. You report only what the frame shows.";

fn instruction() -> String {
    "Each frame was taken while one person was talking. For every frame, answer:\n\
- `frame`: the frame's number.\n\
- `speaker`: the name of the participant the call app marks as talking: a colored outline \
or glow around their tile, an animated sound or microphone indicator next to their name, or \
the main tile of a layout that follows whoever talks. Copy the name exactly as the app shows \
it, without additions such as \"(Host)\", \"(Guest)\", \"(External)\" or pronouns. Leave it \
empty when nobody is clearly marked, when you cannot read any of the marked tile's name, or \
when you are unsure. When something covers a part of the name or the app shortens it, copy the \
letters you can read and put \"…\" for the rest (\"…lena Ivanova\", \"Margaret Th…\"); do not \
complete it, even when you think you know it. Never guess a name from a face, and never take one from the content of a shared \
screen.\n\
- `is_self`: true when the participant marked as talking is the person who recorded the call: \
their own tile, labeled \"You\" or the same in another language. Put their name in `speaker` \
only if the tile shows it.\n\
- `names`: every participant name you can read on tiles or in a participant list, exactly as \
shown and without additions (the `speaker` name too), with \"…\" for a part you cannot read; \
not \"You\". Empty when there are \
none.\n\
Answer for every frame, in order."
        .to_string()
}

fn schema() -> serde_json::Value {
    json!({
        "type": "object",
        "properties": {
            "frames": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "frame": { "type": "integer" },
                        "speaker": { "type": "string", "description": "Name marked as talking; empty if unclear" },
                        "is_self": { "type": "boolean" },
                        "names": { "type": "array", "items": { "type": "string" } }
                    },
                    "required": ["frame", "speaker", "is_self", "names"],
                    "additionalProperties": false
                }
            }
        },
        "required": ["frames"],
        "additionalProperties": false
    })
}

/// What the model is told about the call besides the frames.
fn context(meeting: &Meeting) -> String {
    let app = match meeting.platform.as_deref() {
        Some("google-meet") => Some("Google Meet"),
        Some("microsoft-teams") => Some("Microsoft Teams"),
        Some("zoom") => Some("Zoom"),
        Some("webex") => Some("Webex"),
        Some("slack") => Some("Slack"),
        _ => None,
    };
    let mut out = String::from("Frames of a recorded video call");
    if let Some(app) = app {
        let _ = write!(out, " in {app}");
    }
    out.push_str(", in time order; each caption gives the moment in the recording.");
    if !meeting.participants.is_empty() {
        let names: Vec<&str> = meeting
            .participants
            .iter()
            .map(|p| p.name.as_str())
            .collect();
        let _ = write!(
            out,
            "\nThe call page listed these participants (use their spelling when a name on \
             screen is one of them): {}.",
            names.join(", ")
        );
    }
    out
}

#[derive(Deserialize)]
struct Answer {
    frames: Vec<FrameAnswer>,
}

#[derive(Deserialize)]
struct FrameAnswer {
    frame: i64,
    #[serde(flatten)]
    sighting: Sighting,
}

/// What stands for the covered part of a name.
const CUT: char = '…';
/// A part of a name needs this many letters to tell whose it is. (Our own
/// recording pill used to leave no more of the name on Meet's bottom left tile;
/// three, like "ova", end half the surnames of some languages.)
const PART_LETTERS: usize = 4;

/// A word this long may be misread, by this many letters.
const MISREAD_WORD: usize = 6;
const MISREAD_LETTERS: usize = 2;
/// A spelling is rare next to one that this many times as many frames show.
const RARE: usize = 4;

/// A name as the model gives it, with one sign for what is covered.
fn cut_name(name: &str) -> String {
    name.trim().replace("...", "…")
}

/// What a partly covered name ("…lena", "Margaret Th…") begins and ends with,
/// as compared.
fn ends_of(part: &str) -> Option<(String, String)> {
    let key = name_key(part);
    let (start, end) = key.split_once(CUT)?;
    let end = end.trim_start_matches(CUT).trim();
    Some((start.trim().to_string(), end.to_string()))
}

/// Whether a partly covered name may be this one.
fn fits(part: &str, name: &str) -> bool {
    let name = name_key(name);
    ends_of(part).is_some_and(|(start, end)| {
        name.len() > start.len() + end.len() && name.starts_with(&start) && name.ends_with(&end)
    })
}

/// The one of `known` a partly covered name must be. `None` when none or
/// several fit.
fn whole_name<'a>(part: &str, known: &'a [String]) -> Option<&'a String> {
    let (start, end) = ends_of(part)?;
    let letters = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).count();
    if letters(&start) + letters(&end) < PART_LETTERS {
        return None;
    }
    let mut fit = known.iter().filter(|name| fits(part, name));
    let one = fit.next()?;
    fit.next().is_none().then_some(one)
}

/// Completes names that something covers in some frames (call apps shorten
/// long ones, and our own recording pill once lay over the bottom left tile)
/// from the frames that show them whole and from the names known otherwise. A
/// speaker whose name stays a part is nobody; a part among the names stays,
/// since somebody is there.
///
/// A part next to a whole name that it fits is either two people ("Anna
/// Petrova" and "…rova", who is Elena Sidorova) or one shown twice (a
/// presenter, whose screen has their name too). It is one if the call page
/// lists the whole name and nobody else whom the part fits, and the whole name
/// is never marked next to it: a screen has no mark, but the list may lack
/// somebody. Otherwise the part is never completed, nor in frames where it is
/// alone. Several such pairs in one frame are the list of participants next to
/// their tiles: one person each.
fn complete_names(sightings: &mut [Sighting], listed: &Listed) {
    let mut known: Vec<String> = Vec::new();
    for name in sightings.iter().flat_map(|s| &s.names).chain(listed.all()) {
        let key = name_key(name);
        if !key.is_empty() && !key.contains(CUT) && !known.iter().any(|k| name_key(k) == key) {
            known.push(name.trim().to_string());
        }
    }
    // The whole name and which side of it is covered.
    let part_of = |name: &String| -> Option<(String, bool)> {
        let whole = name.contains(CUT).then(|| whole_name(name, &known))??;
        Some((whole.clone(), name.trim().starts_with(CUT)))
    };
    let pairs = |names: &[String]| -> BTreeSet<(String, bool)> {
        let next_to = |whole: &String| names.iter().any(|n| name_key(n) == name_key(whole));
        let parts = names.iter().filter_map(part_of);
        parts.filter(|(whole, _)| next_to(whole)).collect()
    };
    // Parts seen next to the whole name, and whether that was marked there.
    let mut beside: HashMap<(String, bool), bool> = HashMap::new();
    for s in sightings.iter() {
        let pairs = pairs(&s.names);
        if pairs.len() == 1 {
            for pair in pairs {
                let marked = name_key(&s.speaker) == name_key(&pair.0);
                *beside.entry(pair).or_insert(false) |= marked;
            }
        }
    }
    let is_listed = |whole: &String| {
        let mut others = listed.others.iter();
        others.any(|n| name_key(n) == name_key(whole))
    };
    for s in sightings {
        let part = s.speaker.contains(CUT);
        let pairs = pairs(&s.names);
        for name in s.names.iter_mut().chain(std::iter::once(&mut s.speaker)) {
            let Some(part) = part_of(name) else {
                continue;
            };
            let one_person = pairs.len() > 1 && pairs.contains(&part)
                || beside
                    .get(&part)
                    .is_none_or(|marked| !marked && is_listed(&part.0));
            if one_person {
                *name = part.0;
            }
        }
        if s.speaker.contains(CUT) {
            s.cut = std::mem::take(&mut s.speaker);
        } else if part && !s.names.contains(&s.speaker) {
            s.names.push(s.speaker.clone());
        }
    }
}

/// Whether two names may be one, misread in some frames: a first name and a
/// surname at least, which differ in one long word, by a letter or two that are
/// not its first. ("Martin" and "Marina", or "Petrov" and "Petrova" next to
/// two first names, are two people.)
fn may_be_misread(a: &str, b: &str) -> bool {
    let (a, b) = (name_key(a), name_key(b));
    let (a, b): (Vec<&str>, Vec<&str>) = (a.split(' ').collect(), b.split(' ').collect());
    if a.len() != b.len() || a.len() < 2 {
        return false;
    }
    let mut other = a.iter().zip(&b).filter(|(a, b)| a != b);
    let (Some((a, b)), None) = (other.next(), other.next()) else {
        return false;
    };
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    a.len().min(b.len()) >= MISREAD_WORD && a[0] == b[0] && letters_apart(&a, &b) <= MISREAD_LETTERS
}

/// How many letters to add, drop or change to get from one word to the other.
fn letters_apart(a: &[char], b: &[char]) -> usize {
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.iter().enumerate() {
        let mut corner = row[0];
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let change = corner + usize::from(x != y);
            corner = row[j + 1];
            row[j + 1] = change.min(corner + 1).min(row[j] + 1);
        }
    }
    row[b.len()]
}

/// Gives a name that was misread in some frames one spelling: the one the call
/// page lists, else the one most frames show. Small letters on small tiles lose
/// some, and one person would come out as two.
///
/// Two people may have names that are as close. They stay two when some frame
/// shows both, and without a sign that it is one person: the same somebody else
/// is in sight next to both spellings, where a second person would be too, or
/// one of them is rare.
fn one_spelling(sightings: &mut [Sighting], listed: &Listed) {
    #[derive(Default)]
    struct Name {
        key: String,
        /// As spelled, and how often.
        spelled: Vec<(String, usize)>,
        frames: Vec<usize>,
        listed: bool,
    }
    let mut names: Vec<Name> = Vec::new();
    for name in &listed.others {
        names.push(Name {
            key: name_key(name),
            spelled: vec![(name.trim().to_string(), usize::MAX)],
            listed: true,
            ..Name::default()
        });
    }
    for (i, s) in sightings.iter().enumerate() {
        let marked = std::iter::once(&s.speaker);
        let marked = marked.filter(|m| s.names.iter().any(|n| name_key(n) == name_key(m)));
        for name in marked.chain(&s.names).filter(|n| !n.contains(CUT)) {
            let (key, name) = (name_key(name), name.trim());
            let known = match names.iter().position(|n| n.key == key) {
                Some(known) => &mut names[known],
                None => {
                    names.push(Name {
                        key,
                        ..Name::default()
                    });
                    names.last_mut().expect("just pushed")
                }
            };
            if known.frames.last() != Some(&i) {
                known.frames.push(i);
            }
            match known.spelled.iter_mut().find(|(n, _)| n == name) {
                Some((_, times)) => *times = times.saturating_add(1),
                None => known.spelled.push((name.to_string(), 1)),
            }
        }
    }
    let user: Vec<String> = listed.user.iter().map(|n| name_key(n)).collect();
    // Everybody but the two and the user who is in sight in these frames.
    let around = |frames: &[usize], a: &str, b: &str| -> Vec<String> {
        let in_sight = frames.iter().flat_map(|i| &sightings[*i].names);
        let keys = in_sight.map(|n| name_key(n));
        keys.filter(|k| k != a && k != b && !k.contains(CUT) && !user.contains(k))
            .collect()
    };
    // Best known first, so that a misread name meets the right one.
    names.sort_by_key(|n| (!n.listed, std::cmp::Reverse(n.frames.len())));
    let mut people: Vec<Name> = Vec::new();
    let mut right: BTreeMap<String, usize> = BTreeMap::new();
    for name in names {
        let same = people.iter().position(|other| {
            let apart = other.frames.iter().any(|f| name.frames.contains(f));
            if name.listed || apart || !may_be_misread(&other.key, &name.key) {
                return false;
            }
            let next_to_other = around(&other.frames, &other.key, &name.key);
            let next_to_name = around(&name.frames, &other.key, &name.key);
            other.listed
                || name.frames.len() * RARE <= other.frames.len()
                || next_to_name.iter().any(|k| next_to_other.contains(k))
        });
        let person = same.unwrap_or(people.len());
        right.insert(name.key.clone(), person);
        match same {
            // Whoever is seen next to this spelling is somebody else too.
            Some(person) => people[person].frames.extend(name.frames),
            None => people.push(name),
        }
    }
    let spelling: Vec<String> = people
        .iter()
        .map(|p| {
            let often = p.spelled.iter().rev().max_by_key(|(_, times)| *times);
            often.map_or(String::new(), |(spelling, _)| spelling.clone())
        })
        .collect();
    for s in sightings {
        for name in s.names.iter_mut().chain(std::iter::once(&mut s.speaker)) {
            if let Some(person) = right.get(&name_key(name)) {
                *name = spelling[*person].clone();
            }
        }
    }
}

/// The answers in frame order (a frame the model skipped saw nothing).
fn answers(value: serde_json::Value, frames: usize) -> Result<Vec<Sighting>, NamingError> {
    let answer: Answer =
        serde_json::from_value(value).map_err(|e| NamingError::Shape(e.to_string()))?;
    let mut out = vec![Sighting::default(); frames];
    for a in answer.frames {
        if let Some(slot) = usize::try_from(a.frame - 1)
            .ok()
            .and_then(|i| out.get_mut(i))
        {
            let mut seen = a.sighting;
            seen.speaker = cut_name(&seen.speaker);
            for name in &mut seen.names {
                *name = cut_name(name);
            }
            *slot = seen;
        }
    }
    Ok(out)
}

/// What the frames show together: misread names get one spelling, those that
/// something covers are completed, and guesses dropped.
fn together(mut seen: Vec<Sighting>, listed: &Listed) -> Vec<Sighting> {
    one_spelling(&mut seen, listed);
    complete_names(&mut seen, listed);
    for seen in &mut seen {
        // A name marked as talking can be read in the frame. One that is not
        // among the frame's names was guessed: a model that can't see the
        // image may answer anyway.
        let key = name_key(&seen.speaker);
        if !key.is_empty() && !seen.names.iter().any(|n| name_key(n) == key) {
            seen.speaker.clear();
        }
    }
    seen
}

/// Takes a frame at each moment, into `dir`. Moments whose frame can't be
/// read are left out; after one that takes too long the rest are too.
fn grab_frames(
    ff: &Ffmpeg,
    video: &Path,
    moments: Vec<Moment>,
    dir: &Path,
) -> std::io::Result<Vec<(Moment, PathBuf)>> {
    std::fs::create_dir_all(dir)?;
    let mut out = Vec::new();
    for (i, m) in moments.into_iter().enumerate() {
        let path = dir.join(format!("frame-{i:02}.jpg"));
        let result = ff.run_within(
            [
                "-ss".to_string(),
                format!("{:.3}", m.at_ms as f64 / 1000.0),
                "-i".into(),
                video.display().to_string(),
                "-frames:v".into(),
                "1".into(),
                "-vf".into(),
                format!("scale=w='min({FRAME_WIDTH},iw)':h=-2"),
                "-q:v".into(),
                "4".into(),
                path.display().to_string(),
            ],
            FRAME_TIME_LIMIT,
        );
        match result {
            Ok(()) if path.is_file() => out.push((m, path)),
            Ok(()) => tracing::warn!(at_ms = m.at_ms, "no frame at this moment"),
            Err(e @ FfmpegError::TimedOut { .. }) => {
                tracing::warn!("reading frames is too slow, using the ones read: {e}");
                break;
            }
            Err(e) => tracing::warn!(at_ms = m.at_ms, "could not read a frame: {e}"),
        }
    }
    Ok(out)
}

/// The same off the async threads.
async fn take_frames(
    ff: &Ffmpeg,
    video: &Path,
    moments: Vec<Moment>,
    dir: PathBuf,
) -> std::io::Result<Vec<(Moment, PathBuf)>> {
    let (ff, video) = (ff.clone(), video.to_path_buf());
    tokio::task::spawn_blocking(move || grab_frames(&ff, &video, moments, &dir))
        .await
        .map_err(std::io::Error::other)?
}

/// The request that asks who talks in each frame.
fn request(meeting: &Meeting, frames: &[(Moment, PathBuf)]) -> std::io::Result<JsonRequest> {
    let mut images = Vec::with_capacity(frames.len());
    for (n, (moment, path)) in frames.iter().enumerate() {
        images.push(Image {
            caption: format!("Frame {} at {}", n + 1, format_timestamp(moment.at_ms)),
            jpeg: std::fs::read(path)?,
        });
    }
    Ok(JsonRequest {
        system: SYSTEM.to_string(),
        document: context(meeting),
        images,
        instruction: instruction(),
        schema_name: "speakers_in_frames",
        schema: schema(),
        max_tokens: 16_000,
    })
}

/// Sends the frames to one model: what it read in each, and which model
/// answered. What it spent goes to `usage` either way.
async fn read_frames(
    resolved: &Resolved,
    req: &JsonRequest,
    meeting: &Meeting,
    usage: &mut Vec<UsageRecord>,
) -> Result<(Vec<Sighting>, String), NamingError> {
    let key = secrets::get_api_key(resolved.provider.id)
        .map_err(|e| NamingError::Secrets(e.to_string()))?;
    let resp = LlmClient::new(resolved, key)?.complete_json(req).await?;
    if resp.usage != TokenUsage::default() {
        usage.push(naming_usage(
            resolved.provider.id,
            &resolved.model,
            meeting,
            &resp.usage,
        ));
    }
    Ok((answers(resp.value, req.images.len())?, resp.model))
}

fn has_key(provider: &str) -> bool {
    secrets::has_api_key(provider)
}

/// The meeting's video file, if it has one.
pub fn video_path(dir: &Path, meeting: &Meeting) -> Option<PathBuf> {
    meeting
        .media
        .as_ref()
        .filter(|m| m.kind == MediaKind::Video)
        .map(|m| dir.join(&m.file))
        .filter(|p| p.is_file())
}

/// Participant names attribution gives speakers by itself: the user's, and
/// the other person's when the call page listed only one.
fn attributed_names(participants: &[Participant]) -> impl Iterator<Item = &str> {
    let others: Vec<&Participant> = participants.iter().filter(|p| !p.is_self).collect();
    let only_other = (others.len() == 1).then(|| others[0].name.trim());
    participants
        .iter()
        .filter(|p| p.is_self)
        .map(|p| p.name.trim())
        .chain(only_other)
}

/// A transcribed video meeting whose speakers were never named from the
/// video (older meetings, or naming that failed or was off).
pub fn wants_names(dir: &Path, meeting: &Meeting) -> bool {
    matches!(
        meeting.stages.speakers.status,
        StageStatus::Pending | StageStatus::Failed
    ) && meeting.stages.transcribe.status == StageStatus::Done
        && dir.join(transcript::TRANSCRIPT_JSON).is_file()
        && video_path(dir, meeting).is_some()
}

/// Whether the user typed a speaker's name: such a name is never replaced
/// by one read from the video. Names typed before Offrecord marked them
/// carry no mark; one that is not an automatic name ("Speaker 2", "Room 2",
/// "Others", "Me", the user's name from the call page, or the other
/// participant's when the page listed only one) was typed: picking a
/// participant's name for a speaker counts as typing it.
pub fn typed_by_user(speaker: &Speaker, participants: &[Participant]) -> bool {
    match speaker.named_by {
        Some(ChosenBy::User) => true,
        Some(ChosenBy::Video) => false,
        None => {
            let name = speaker.name.trim();
            let numbered = |prefix: &str| {
                name.strip_prefix(prefix)
                    .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
            };
            !(name.is_empty()
                || matches!(name, "Me" | "Others")
                || numbered("Speaker ")
                || numbered("Room ")
                || attributed_names(participants).any(|n| n == name))
        }
    }
}

/// Names a transcribed meeting's speakers from its video, or (in
/// [`Mode::Review`]) suggests the names for the user to review. Returns the
/// outcome with every paid request, for the caller's usage log;
/// `meeting.json` gets them too.
pub async fn name_speakers(
    dir: &Path,
    cfg: &Config,
    ff: &Ffmpeg,
    mode: &Mode,
) -> (Result<Outcome, NamingError>, Vec<UsageRecord>) {
    let mut usage = Vec::new();
    let result = async {
        let (meeting, ()) =
            Meeting::update(dir, |m| m.stages.speakers.set(StageStatus::Running, None))?;
        let work = dir.join(".work-names");
        let result = run(dir, cfg, ff, &meeting, &work, mode, &mut usage).await;
        let _ = std::fs::remove_dir_all(&work);
        // The paid reading is recorded even when meeting.json is unreadable
        // just now (a sync tool replacing it).
        Meeting::update_or(dir, meeting, |m| {
            m.usage.extend(usage.iter().cloned());
            match &result {
                Ok((outcome, info)) => {
                    if let Some(info) = info {
                        m.naming = Some(info.clone());
                    }
                    m.stages.speakers.set(StageStatus::Done, None);
                    tracing::info!(?outcome, "speakers named from the video");
                }
                Err(e) => m
                    .stages
                    .speakers
                    .set(StageStatus::Failed, Some(e.to_string())),
            }
        })?;
        result.map(|(o, _)| o)
    }
    .await;
    (result, usage)
}

async fn run(
    dir: &Path,
    cfg: &Config,
    ff: &Ffmpeg,
    meeting: &Meeting,
    work: &Path,
    mode: &Mode,
    usage: &mut Vec<UsageRecord>,
) -> Result<(Outcome, Option<ProviderInfo>), NamingError> {
    let video = video_path(dir, meeting).ok_or(NamingError::NoVideo)?;
    let transcript = Transcript::load(dir).map_err(|_| NamingError::NoTranscript)?;
    let call_page = attribution::read_participants(dir);
    let listed = Listed::new(&call_page, meeting);
    let skip = |id: &str| {
        (id == REMOTE && named_by_call_page(&call_page))
            || meeting
                .speakers
                .get(id)
                .is_some_and(|s| s.is_me || typed_by_user(s, &meeting.participants))
    };
    let moments = first_look(&transcript.segments, &skip);
    if moments.is_empty() {
        return Ok((Outcome::default(), None));
    }
    let candidates = llm_candidates(cfg, &has_key)?;

    let _ = std::fs::remove_dir_all(work);
    let mut frames = take_frames(ff, &video, moments, work.join("first")).await?;
    if frames.is_empty() {
        return Err(NamingError::Ffmpeg(FfmpegError::Failed {
            program: "ffmpeg".into(),
            stderr: "no frame could be read".into(),
        }));
    }
    let req = request(meeting, &frames)?;
    let mut failed: Vec<FailedAttempt> = Vec::new();
    let last = candidates.len() - 1;
    let mut outcome = None;
    for (i, resolved) in candidates.into_iter().enumerate() {
        match read_frames(&resolved, &req, meeting, usage).await {
            Ok(r) => {
                outcome = Some((resolved, r));
                break;
            }
            Err(e) if i < last && e.should_failover() => {
                tracing::warn!(
                    provider = resolved.provider.id,
                    "reading the video failed, trying the next provider: {e}"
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
                return Err(NamingError::AllFailed(format!(
                    "{msg}{}: {e}",
                    resolved.provider.id
                )));
            }
        }
    }
    let (resolved, (mut read, served_by)) = outcome.expect("loop returns on the last candidate");

    // One more look, at other moments, for the voices these frames leave
    // open. What the first frames showed counts whether or not it works.
    let known = listed.known(meeting);
    let first = frames.len();
    let more = {
        let (asked, sightings) = (moments_of(&frames), together(read.clone(), &listed));
        let seen = Frames::new(&asked, &sightings, &known);
        voices::second_look(&transcript.segments, &seen, &skip)
    };
    if !more.is_empty() {
        let again = async {
            let frames = take_frames(ff, &video, more, work.join("second")).await?;
            if frames.is_empty() {
                return Ok((frames, Vec::new()));
            }
            let req = request(meeting, &frames)?;
            let (read, _) = read_frames(&resolved, &req, meeting, usage).await?;
            Ok::<_, NamingError>((frames, read))
        }
        .await;
        match again {
            Ok((new, seen)) => {
                frames.extend(new);
                read.extend(seen);
            }
            Err(e) => tracing::warn!("the second look at the video failed: {e}"),
        }
    }
    let asked = moments_of(&frames);
    let sightings = together(read, &listed);
    let found = voices::found(&transcript, &Frames::new(&asked, &sightings, &known), &skip);

    fsutil::write_json_atomic(
        &dir.join(RAW_FILE),
        &json!({
            "provider": resolved.provider.id,
            "model": served_by,
            "frames": asked.iter().zip(&sightings).enumerate().map(|(i, (m, s))| json!({
                "speaker": m.speaker,
                "at_ms": m.at_ms,
                "look": if i < first { 1 } else { 2 },
                "seen": s,
            })).collect::<Vec<_>>(),
        }),
    )?;

    let info = ProviderInfo {
        provider: resolved.provider.id.to_string(),
        model: if served_by.is_empty() {
            resolved.model
        } else {
            served_by
        },
        at: Utc::now(),
        template: None,
        failed,
    };
    let seen = Seen {
        frames: &frames,
        sightings: &sightings,
        found: &found,
    };
    let frames_read = asked.len();

    /// What the meeting's turn did.
    enum Step {
        Applied {
            named: usize,
            merged: usize,
            split: usize,
            transcript: Transcript,
        },
        Review(usize),
        Nothing,
    }
    // Planned on the meeting as it is now, in its turn (`Meeting::update`):
    // the user may have renamed or merged while the frames were read. The
    // transcript is saved before the meeting, which changes only if that
    // worked. A meeting.json being replaced just now (a sync tool) doesn't
    // throw the paid reading away: it is applied to the meeting as read at
    // the start.
    let (latest, step) =
        Meeting::update_or(dir, meeting.clone(), |m| -> Result<Step, NamingError> {
            let before = Transcript::load(dir).map_err(|_| NamingError::NoTranscript)?;
            let (mut transcript, mut changed) = (before.clone(), m.clone());
            let mut splits = splits(m, &found);
            splits.retain(|s| {
                is_open(m, &before, &s.from)
                    && speakers::split(&mut changed, &mut transcript, s) > 0
            });
            let plan = plan(&changed, &transcript, &found.verdicts);
            match mode {
                Mode::Apply => {
                    let (named, merged) = apply(&mut changed, &mut transcript, &plan);
                    if changed.participants.is_empty() {
                        changed.participants = participants_seen(&sightings);
                    }
                    if transcript != before {
                        transcript.save(dir)?;
                    }
                    *m = changed;
                    Ok(Step::Applied {
                        named,
                        merged,
                        split: splits.len(),
                        transcript,
                    })
                }
                Mode::Review { frames_dir } => {
                    let changes = review_changes(&changed, &plan, &splits, &seen, frames_dir)?;
                    if changes.is_empty() {
                        // Nothing new: the meeting stays as it is, read all the same.
                        m.names_review = None;
                        return Ok(Step::Nothing);
                    }
                    let n = changes.len();
                    m.names_review = Some(NamesReview {
                        info: info.clone(),
                        frames_read,
                        changes,
                        splits,
                        unclear: seen.unclear(&before, frames_dir)?,
                        participants: if m.participants.is_empty() {
                            participants_seen(&sightings)
                        } else {
                            Vec::new()
                        },
                    });
                    Ok(Step::Review(n))
                }
            }
        })?;
    match step? {
        Step::Applied {
            named,
            merged,
            split,
            transcript,
        } => {
            transcript::write_markdown(dir, &latest, &transcript)?;
            Ok((
                Outcome {
                    frames: frames_read,
                    named,
                    merged,
                    split,
                    review: 0,
                },
                Some(info),
            ))
        }
        Step::Review(review) => Ok((
            Outcome {
                frames: frames_read,
                review,
                ..Outcome::default()
            },
            None,
        )),
        Step::Nothing => {
            if let Mode::Review { frames_dir } = mode {
                let _ = std::fs::remove_dir_all(frames_dir);
            }
            Ok((
                Outcome {
                    frames: frames_read,
                    ..Outcome::default()
                },
                Some(info),
            ))
        }
    }
}

fn moments_of(frames: &[(Moment, PathBuf)]) -> Vec<Moment> {
    frames.iter().map(|(m, _)| m.clone()).collect()
}

/// What the frames showed, for picking the ones a review shows.
struct Seen<'a> {
    frames: &'a [(Moment, PathBuf)],
    /// In the order of `frames`.
    sightings: &'a [Sighting],
    found: &'a Found,
}

impl Seen<'_> {
    /// Up to [`REVIEW_FRAMES`] frames of `speaker` where the model saw what
    /// its verdict says, copied into `dir`.
    fn showing(&self, speaker: &str, dir: &Path) -> std::io::Result<Vec<ReviewFrame>> {
        let Some(verdict) = self.found.verdicts.get(speaker) else {
            return Ok(Vec::new());
        };
        let key = verdict.name.as_deref().map(name_key);
        // The frames of a part were taken for its whole voice.
        let part = self.found.splits.iter().find(|s| s.id == speaker);
        let voice = part.map_or(speaker, |s| &s.from);
        self.keep(dir, voice, |_, s| {
            if verdict.is_self {
                s.is_self
            } else {
                key.as_deref() == Some(name_key(&s.speaker).as_str())
            }
        })
    }

    /// The voices nobody could name, with some of their frames.
    fn unclear(&self, transcript: &Transcript, dir: &Path) -> std::io::Result<Vec<Unclear>> {
        let mut out = self.found.unclear.clone();
        for voice in &mut out {
            // Frames of lines that went to somebody show them.
            let id = &voice.speaker;
            let gone = self.found.splits.iter().filter(|s| s.from == *id);
            let gone: Vec<u64> = gone.flat_map(|s| s.lines.iter().copied()).collect();
            let stays = |at: u64| {
                let mut lines = transcript.segments.iter();
                !lines.any(|s| {
                    s.speaker.as_deref() == Some(id)
                        && (s.start_ms..=s.end_ms).contains(&at)
                        && gone.contains(&s.start_ms)
                })
            };
            voice.frames = self.keep(dir, id, |at, _| stays(at))?;
        }
        Ok(out)
    }

    /// Copies up to [`REVIEW_FRAMES`] frames of `voice` that `fits` into
    /// `dir`, in time order.
    fn keep(
        &self,
        dir: &Path,
        voice: &str,
        fits: impl Fn(u64, &Sighting) -> bool,
    ) -> std::io::Result<Vec<ReviewFrame>> {
        let mut out = Vec::new();
        for (k, ((moment, path), seen)) in self.frames.iter().zip(self.sightings).enumerate() {
            if out.len() >= REVIEW_FRAMES {
                break;
            }
            if moment.speaker != voice || !fits(moment.at_ms, seen) {
                continue;
            }
            let file = format!("frame-{k:02}.jpg");
            std::fs::copy(path, dir.join(&file))?;
            out.push(ReviewFrame {
                file,
                at_ms: moment.at_ms,
            });
        }
        out.sort_by_key(|f| f.at_ms);
        Ok(out)
    }
}

/// A plan as a review: the changes it would make, each with the frames that
/// show it (kept in `dir`, which is emptied first). A name a speaker
/// already has is no change, except for a part of a split voice: it only has
/// its voice's. `meeting` has the `splits`.
fn review_changes(
    meeting: &Meeting,
    plan: &Plan,
    splits: &[VoiceSplit],
    seen: &Seen<'_>,
    dir: &Path,
) -> Result<Vec<NameChange>, NamingError> {
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir)?;
    let mut out = Vec::new();
    if let Some(speaker) = &plan.me {
        let name = plan
            .names
            .iter()
            .find(|(id, _)| id == speaker)
            .map(|(_, n)| n.clone());
        out.push(NameChange::Me {
            speaker: speaker.clone(),
            name,
            frames: seen.showing(speaker, dir)?,
        });
    }
    for (speaker, name) in &plan.names {
        let current = meeting.speakers.get(speaker).map(|s| name_key(&s.name));
        let same = current.as_deref() == Some(name_key(name).as_str());
        let part = splits.iter().any(|s| s.id == *speaker);
        if plan.me.as_ref() == Some(speaker) || same && !part {
            continue;
        }
        out.push(NameChange::Rename {
            speaker: speaker.clone(),
            name: name.clone(),
            frames: seen.showing(speaker, dir)?,
        });
    }
    for (from, into) in &plan.merges {
        out.push(NameChange::Merge {
            from: from.clone(),
            into: into.clone(),
            frames: seen.showing(from, dir)?,
        });
    }
    Ok(out)
}

/// What the user decided in a review, as it ends (the dialog works it out on
/// the meeting as it is then, `lib/review.ts`): nobody is merged into a speaker
/// who is merged too.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Choice {
    /// Parts of voices to split off. The lines of the others stay where they
    /// are.
    #[serde(default)]
    pub splits: Vec<String>,
    /// Speakers who are somebody else in the list, each with who that is.
    /// Merges the review suggests that are not among them are kept apart from
    /// now on: the user said they are two people.
    #[serde(default)]
    pub merges: BTreeMap<String, String>,
    /// Names to give, as read or as the user typed them; one that differs
    /// from what was read counts as typed by the user.
    #[serde(default)]
    pub names: BTreeMap<String, String>,
    /// The speaker who is the user.
    #[serde(default)]
    pub me: Option<String>,
}

/// Applies what the user chose in the meeting's review and clears it.
/// Returns how many speakers were named and merged, or `None` when there is
/// no review (applied or dismissed meanwhile). What no longer fits (a speaker
/// merged or gone since) is left out.
pub fn apply_review(
    meeting: &mut Meeting,
    transcript: &mut Transcript,
    choice: &Choice,
) -> Option<(usize, usize)> {
    let review = meeting.names_review.take()?;
    for split in review
        .splits
        .iter()
        .filter(|s| choice.splits.contains(&s.id))
    {
        speakers::split(meeting, transcript, split);
    }
    // What the review suggests, for whoever has the lines now: the user may
    // have merged speakers while it waited.
    let joins: Vec<(String, String)> = review
        .changes
        .iter()
        .filter_map(|c| match c {
            NameChange::Merge { from, into, .. } => Some((
                speakers::holder(meeting, from),
                speakers::holder(meeting, into),
            )),
            _ => None,
        })
        .collect();
    let read_for = |id: &String| -> Vec<String> {
        let joined = joins.iter().filter(|(from, _)| from == id).map(|j| &j.1);
        let people: Vec<&String> = joined.chain([id]).collect();
        let names = review.changes.iter().filter_map(|c| match c {
            NameChange::Rename { speaker, name, .. } => Some((speaker, name)),
            _ => None,
        });
        names
            .filter(|(speaker, _)| people.contains(&&speakers::holder(meeting, speaker)))
            .map(|(_, name)| name_key(name))
            .collect()
    };
    let read: BTreeMap<&String, Vec<String>> =
        choice.names.keys().map(|id| (id, read_for(id))).collect();

    let present = transcript.speaker_ids();
    let mut merged = 0;
    for (from, into) in &choice.merges {
        if from == into || !present.contains(from) || !present.contains(into) {
            continue;
        }
        let ends = |id: &String| choice.merges.get(id).unwrap_or(id) == into;
        let suggested = joins.iter().any(|(a, b)| a == from && ends(b));
        let by = if suggested {
            ChosenBy::Video
        } else {
            ChosenBy::User
        };
        if speakers::merge(meeting, transcript, Some(from), into, by) > 0 {
            merged += 1;
        }
    }
    for (from, into) in &joins {
        let apart = present.contains(from)
            && present.contains(into)
            && speakers::holder(meeting, from) != speakers::holder(meeting, into);
        let known = |pair: &[String; 2]| speakers::is_pair(pair, from, into);
        if apart && !meeting.kept_apart.iter().any(known) {
            meeting.kept_apart.push([from.clone(), into.clone()]);
        }
    }

    let present = transcript.speaker_ids();
    let mut named = 0;
    if let Some(id) = &choice.me
        && present.contains(id)
        && !meeting.speakers.values().any(|s| s.is_me)
    {
        let own = meeting.participants.iter().find(|p| p.is_self);
        let own = own.map(|p| p.name.clone());
        let read = review.changes.iter().find_map(|c| match c {
            NameChange::Me { name, .. } => name.clone(),
            _ => None,
        });
        let s = meeting
            .speakers
            .entry(id.clone())
            .or_insert_with(|| Speaker::new("Me", true));
        s.is_me = true;
        s.named_by = (own.is_none() && read.is_some()).then_some(ChosenBy::Video);
        s.name = own.or(read).unwrap_or_else(|| "Me".into());
        named += 1;
    }
    for (id, chosen) in &choice.names {
        let chosen = chosen.trim();
        if chosen.is_empty() || !present.contains(id) {
            continue;
        }
        let s = meeting
            .speakers
            .entry(id.clone())
            .or_insert_with(|| Speaker::new(id.clone(), false));
        if s.name == chosen {
            continue;
        }
        s.name = chosen.to_string();
        s.named_by = Some(if read[id].contains(&name_key(chosen)) {
            ChosenBy::Video
        } else {
            ChosenBy::User
        });
        named += 1;
    }
    if meeting.participants.is_empty() {
        meeting.participants = review.participants;
    }
    meeting.naming = Some(ProviderInfo {
        at: Utc::now(),
        ..review.info
    });
    Some((named, merged))
}

fn naming_usage(
    provider: &str,
    model: &str,
    meeting: &Meeting,
    tokens: &TokenUsage,
) -> UsageRecord {
    UsageRecord {
        at: Utc::now(),
        kind: UsageKind::SpeakerNames,
        provider: provider.to_string(),
        model: model.to_string(),
        meeting_id: Some(meeting.id.clone()),
        meeting_title: Some(meeting.title.clone()),
        audio_ms: None,
        input_tokens: Some(tokens.input),
        output_tokens: Some(tokens.output),
        cache_read_tokens: Some(tokens.cache_read),
        cache_write_tokens: Some(tokens.cache_write),
        cost_usd: pricing::llm_cost(provider, model, tokens),
        cost_reported: tokens.reported_cost_usd.is_some(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meeting::{Source, Speaker, Why};
    use crate::transcript::{SCHEMA_VERSION, Word};

    fn seg(start_s: f64, end_s: f64, speaker: &str) -> Segment {
        Segment {
            start_ms: (start_s * 1000.0) as u64,
            end_ms: (end_s * 1000.0) as u64,
            speaker: Some(speaker.into()),
            original_speaker: None,
            text: format!("{speaker} talks"),
            words: vec![],
        }
    }

    fn transcript(segments: Vec<Segment>) -> Transcript {
        Transcript {
            schema_version: SCHEMA_VERSION,
            language: None,
            provider: "test".into(),
            model: "m".into(),
            segments,
        }
    }

    fn pick(segments: &[Segment], skip: &dyn Fn(&str) -> bool) -> Vec<Moment> {
        pick_moments(segments, skip, MAX_FRAMES)
    }

    fn at(moments: &[Moment], speaker: &str) -> Vec<u64> {
        moments
            .iter()
            .filter(|m| m.speaker == speaker)
            .map(|m| m.at_ms)
            .collect()
    }

    fn seen(name: &str) -> Sighting {
        Sighting {
            speaker: name.into(),
            ..Default::default()
        }
    }

    #[test]
    fn moments_are_where_a_voice_talks_alone() {
        let segments = vec![
            seg(0.0, 2.0, "s1"),  // too short
            seg(2.0, 12.0, "s2"), // 10 s, but s1 just stopped and s3 interrupts at 8 s
            seg(8.0, 9.0, "s3"),
            seg(20.0, 26.0, "s1"),
        ];
        let m = pick(&segments, &|_| false);
        // s2 is alone from 3 s (1 s after s1) to 7 s (1 s before s3), and
        // from 10 s to 12 s (too short).
        assert_eq!(at(&m, "s2"), [5_000]);
        // s1: the middle of 20-26 s.
        assert_eq!(at(&m, "s1"), [23_000]);
        assert!(at(&m, "s3").is_empty());
        // In time order.
        assert!(m.windows(2).all(|w| w[0].at_ms <= w[1].at_ms));
    }

    #[test]
    fn moments_land_on_words_past_the_lead_in() {
        let mut s = seg(10.0, 14.0, "s1");
        s.words = vec![
            Word {
                start_ms: 10_000,
                end_ms: 10_400,
                text: "one".into(),
            },
            Word {
                start_ms: 11_200,
                end_ms: 11_600,
                text: "two".into(),
            },
            Word {
                start_ms: 13_400,
                end_ms: 13_800,
                text: "three".into(),
            },
        ];
        // Middle is 12 s, in a pause; "two" (11.4 s) is before the lead-in
        // ends (11.5 s), so "three" it is.
        assert_eq!(at(&pick(&[s], &|_| false), "s1"), [13_600]);
    }

    #[test]
    fn moments_are_spread_and_capped() {
        // s1 talks for 6 s every 30 s for 10 minutes.
        let segments: Vec<Segment> = (0..20)
            .map(|i| seg(i as f64 * 30.0, i as f64 * 30.0 + 6.0, "s1"))
            .collect();
        let m = at(&pick(&segments, &|_| false), "s1");
        assert_eq!(m.len(), PER_SPEAKER);
        // All over the call: two people glued into one voice often talk in
        // different parts of it.
        assert!(m.windows(2).all(|w| w[1] - w[0] >= 150_000), "{m:?}");

        // Many speakers: fewer frames each, never more than the cap.
        let segments: Vec<Segment> = (0..40)
            .map(|i| seg(i as f64 * 10.0, i as f64 * 10.0 + 5.0, &format!("s{i}")))
            .collect();
        let m = pick(&segments, &|_| false);
        assert_eq!(m.len(), MAX_FRAMES);

        let skipped = pick(&[seg(0.0, 10.0, "me")], &|id| id == "me");
        assert!(skipped.is_empty());
    }

    #[test]
    fn a_voice_with_only_short_lines_is_looked_at_as_they_end() {
        let segments = vec![
            seg(0.0, 10.0, "s1"),
            seg(20.0, 21.8, "s2"),
            seg(30.0, 30.8, "s2"), // the mark may not have come yet
            seg(40.0, 50.0, "s1"),
            seg(51.0, 53.0, "s2"), // s1 just stopped: alone from 51.0 on
        ];
        let m = pick(&segments, &|_| false);
        assert_eq!(at(&m, "s2"), [21_800, 53_000]);
        // One long line is better than any of those.
        let mut segments = segments;
        segments.push(seg(60.0, 64.0, "s2"));
        assert_eq!(at(&pick(&segments, &|_| false), "s2"), [62_000]);
    }

    #[test]
    fn a_name_needs_agreeing_frames() {
        let m = |s: &str| Moment {
            speaker: s.into(),
            at_ms: 0,
        };
        let moments = [
            m("s1"),
            m("s1"),
            m("s1"),
            m("s2"),
            m("s2"),
            m("s3"),
            m("s4"),
            m("s4"),
        ];
        let sightings = [
            seen("Anna Petrova"),
            seen("anna  petrova"),
            seen("Boris"),
            seen("Boris"),
            seen(""),
            seen("Clara"),
            Sighting {
                is_self: true,
                ..Default::default()
            },
            Sighting {
                is_self: true,
                ..Default::default()
            },
        ];
        let v = tally(&moments, &sightings);
        assert_eq!(v["s1"].name.as_deref(), Some("Anna Petrova"));
        // One frame of two named him: not enough.
        assert!(!v.contains_key("s2"));
        // The only frame taken.
        assert_eq!(v["s3"].name.as_deref(), Some("Clara"));
        assert!(v["s4"].is_self && v["s4"].name.is_none());

        // A tie is no majority.
        let v = tally(
            &[m("s1"), m("s1"), m("s1"), m("s1")],
            &[seen("A"), seen("A"), seen("B"), seen("B")],
        );
        assert!(v.is_empty());
    }

    #[test]
    fn everyone_else_is_looked_at_all_over_the_call() {
        // 40 minutes: one person talks for 12 s at a time, another puts in
        // 5 s after every fourth of those.
        let mut segments = Vec::new();
        let mut second = Vec::new();
        for i in 0..160 {
            let start = i as f64 * 15.0;
            if i % 5 == 4 {
                segments.push(seg(start, start + 5.0, REMOTE));
                second.push((start * 1000.0) as u64);
            } else {
                segments.push(seg(start, start + 12.0, REMOTE));
            }
        }
        let m = at(&pick(&segments, &|_| false), REMOTE);
        assert_eq!(m.len(), 2 * LONE_PARTS);
        assert!(m.windows(2).all(|w| w[1] > w[0]));
        assert!(m[0] < 400_000 && *m.last().unwrap() > 2_000_000, "{m:?}");
        // The second person is in some of the frames.
        let caught = m
            .iter()
            .filter(|t| second.iter().any(|s| (*s..*s + 5000).contains(t)))
            .count();
        assert!(caught >= 3, "{caught}");

        // A few lines: a frame for each.
        let few = at(&pick(&segments[..2], &|_| false), REMOTE);
        assert_eq!(few.len(), 2);
    }

    #[test]
    fn the_call_page_says_who_the_only_other_person_is() {
        let person = |name: &str, is_self| Participant {
            name: name.into(),
            id: None,
            is_self,
        };
        assert!(named_by_call_page(&[
            person("Georgy", true),
            person("Anna", false)
        ]));
        // Nobody known, or several people: the frames tell.
        assert!(!named_by_call_page(&[]));
        assert!(!named_by_call_page(&[person("Georgy", true)]));
        assert!(!named_by_call_page(&[
            person("Anna", false),
            person("Boris", false)
        ]));
    }

    fn meeting(names: &[(&str, &str)]) -> Meeting {
        let mut m = Meeting::new("Sync", Source::Recorded, Utc::now());
        for (id, name) in names {
            m.speakers
                .insert(id.to_string(), Speaker::new(*name, false));
        }
        m
    }

    fn verdict(name: &str) -> Verdict {
        Verdict {
            name: Some(name.into()),
            is_self: false,
        }
    }

    #[test]
    fn the_same_person_under_two_ids_is_merged_and_named() {
        let m = meeting(&[
            ("s1", "Speaker 1"),
            ("s2", "Speaker 2"),
            ("s3", "Speaker 3"),
        ]);
        // Anna is s1 in the first part and s3 in the last; s3 talks less.
        let t = transcript(vec![
            seg(0.0, 30.0, "s1"),
            seg(30.0, 40.0, "s2"),
            seg(400.0, 410.0, "s3"),
        ]);
        let verdicts = BTreeMap::from([
            ("s1".to_string(), verdict("Anna")),
            ("s2".to_string(), verdict("Boris")),
            ("s3".to_string(), verdict("anna")),
        ]);
        let p = plan(&m, &t, &verdicts);
        assert_eq!(p.merges, [("s3".to_string(), "s1".to_string())]);
        assert_eq!(
            p.names,
            [
                ("s1".to_string(), "Anna".to_string()),
                ("s2".to_string(), "Boris".to_string())
            ]
        );

        let (mut m, mut t) = (m, t);
        assert_eq!(apply(&mut m, &mut t, &p), (2, 1));
        assert_eq!(t.speaker_ids(), ["s1", "s2"]);
        assert_eq!(m.speakers["s1"].name, "Anna");
        assert_eq!(m.speakers["s1"].named_by, Some(ChosenBy::Video));
        assert_eq!(m.merges[0].by, ChosenBy::Video);
        // Separating gives back the automatic name.
        assert!(speakers::separate(&mut m, &mut t, "s3"));
        assert_eq!(m.speakers["s3"].name, "Speaker 3");
    }

    #[test]
    fn speakers_the_user_separated_stay_apart() {
        let mut m = meeting(&[]);
        m.kept_apart = vec![["s3".into(), "s1".into()]];
        let t = transcript(vec![seg(0.0, 30.0, "s1"), seg(400.0, 410.0, "s3")]);
        let verdicts = BTreeMap::from([
            ("s1".to_string(), verdict("Anna")),
            ("s3".to_string(), verdict("Anna")),
        ]);
        let p = plan(&m, &t, &verdicts);
        assert!(p.merges.is_empty());
        assert_eq!(p.names, [("s1".to_string(), "Anna".to_string())]);

        // So do whoever one of them was merged into since.
        let mut m = meeting(&[
            ("s1", "Speaker 1"),
            ("s3", "Speaker 3"),
            ("s4", "Speaker 4"),
        ]);
        m.kept_apart = vec![["s3".into(), "s4".into()]];
        let mut t = transcript(vec![
            seg(0.0, 30.0, "s1"),
            seg(40.0, 50.0, "s4"),
            seg(400.0, 410.0, "s3"),
        ]);
        speakers::merge(&mut m, &mut t, Some("s4"), "s1", ChosenBy::User);
        assert!(plan(&m, &t, &verdicts).merges.is_empty());
    }

    #[test]
    fn a_name_already_given_does_not_count_as_a_change() {
        let mut m = meeting(&[("s1", "Anna Petrova"), ("s2", "Speaker 2")]);
        let mut t = transcript(vec![seg(0.0, 10.0, "s1"), seg(10.0, 20.0, "s2")]);
        let p = Plan {
            names: vec![
                ("s1".into(), "anna petrova".into()),
                ("s2".into(), "Boris".into()),
            ],
            ..Plan::default()
        };
        assert_eq!(apply(&mut m, &mut t, &p), (1, 0));
        assert_eq!(m.speakers["s1"].named_by, None);
    }

    /// What one model read, and what it comes to. `listed` is the call page's
    /// list.
    fn sightings_from(
        value: serde_json::Value,
        frames: usize,
        listed: &[String],
    ) -> Result<Vec<Sighting>, NamingError> {
        let listed = Listed {
            others: listed.to_vec(),
            ..Listed::default()
        };
        Ok(together(answers(value, frames)?, &listed))
    }

    fn review(changes: Vec<NameChange>) -> NamesReview {
        NamesReview {
            info: ProviderInfo {
                provider: "openai".into(),
                model: "m".into(),
                at: Utc::now(),
                template: None,
                failed: vec![],
            },
            frames_read: 6,
            changes,
            splits: vec![],
            unclear: vec![],
            participants: vec![],
        }
    }

    #[test]
    fn a_review_applies_the_chosen_merges_names_and_user() {
        let mut m = meeting(&[
            ("s1", "Speaker 1"),
            ("s2", "Speaker 2"),
            ("s3", "Speaker 3"),
        ]);
        m.participants = vec![Participant {
            name: "Georgy".into(),
            id: None,
            is_self: true,
        }];
        let mut t = transcript(vec![
            seg(0.0, 10.0, "s1"),
            seg(10.0, 20.0, "s3"),
            seg(400.0, 410.0, "s2"),
        ]);
        m.names_review = Some(review(vec![
            NameChange::Me {
                speaker: "s3".into(),
                name: Some("Georgy G.".into()),
                frames: vec![],
            },
            NameChange::Rename {
                speaker: "s1".into(),
                name: "Anna".into(),
                frames: vec![],
            },
            NameChange::Merge {
                from: "s2".into(),
                into: "s1".into(),
                frames: vec![],
            },
        ]));
        let choice = Choice {
            merges: pairs(&[("s2", "s1")]),
            names: pairs(&[("s1", "Anna")]),
            me: Some("s3".into()),
            ..Choice::default()
        };
        assert_eq!(apply_review(&mut m, &mut t, &choice), Some((2, 1)));
        assert_eq!(t.speaker_ids(), ["s1", "s3"]);
        assert_eq!(m.speakers["s1"].name, "Anna");
        assert_eq!(m.merges[0].by, ChosenBy::Video);
        // The call page's name for the user, not the one read.
        assert!(m.speakers["s3"].is_me);
        assert_eq!(m.speakers["s3"].name, "Georgy");
        assert_eq!(m.speakers["s3"].named_by, None);
        assert!(m.kept_apart.is_empty());
    }

    /// Who the speakers are after frames of them: the speaker, the name that
    /// is marked ("*" in front: on the user's own tile) and those in sight.
    /// The speakers are `me`, if there is one, and the ones with frames.
    fn names_after(frames: &[(&str, &str, &[&str])], me: Option<&str>) -> Vec<String> {
        let (m, t) = after(frames, me, &[]);
        let ids = t.speaker_ids();
        ids.iter().map(|id| m.speakers[id].name.clone()).collect()
    }

    /// The same, with the call page's list of the others, as the meeting and
    /// the transcript it comes to.
    fn after(
        frames: &[(&str, &str, &[&str])],
        me: Option<&str>,
        call_page: &[&str],
    ) -> (Meeting, Transcript) {
        let value = frames.iter().enumerate().map(|(i, (_, marked, names))| {
            let name = marked.trim_start_matches('*');
            json!({"frame": i + 1, "speaker": name, "is_self": *marked != name, "names": names})
        });
        let value = json!({"frames": value.collect::<Vec<_>>()});
        let lines = (0..).zip(frames);
        let mut t = transcript(
            lines
                .map(|(i, f)| seg(i as f64 * 10.0, i as f64 * 10.0 + 8.0, f.0))
                .collect(),
        );
        let mut m = meeting(&[]);
        for (i, id) in t.speaker_ids().iter().enumerate() {
            let speaker = match (id.as_str(), me) {
                (ME, Some(me)) => Speaker::new(me, true),
                (REMOTE, _) => Speaker::new("Others", false),
                _ => Speaker::new(format!("Speaker {}", i + 1), false),
            };
            m.speakers.insert(id.clone(), speaker);
        }
        let page = call_page.iter().map(|name| Participant {
            name: name.to_string(),
            id: None,
            is_self: false,
        });
        let listed = Listed::new(&page.collect::<Vec<_>>(), &m);
        let sightings = together(answers(value, frames.len()).unwrap(), &listed);
        let asked: Vec<Moment> = (0..)
            .zip(frames)
            .map(|(i, f)| Moment {
                speaker: f.0.into(),
                at_ms: i * 10_000 + 4_000,
            })
            .collect();
        let before = m.clone();
        let seen = Frames::new(&asked, &sightings, &listed.known(&before));
        let found = voices::found(&t, &seen, &|id| id == ME);
        for split in &found.splits {
            speakers::split(&mut m, &mut t, split);
        }
        let p = plan(&m, &t, &found.verdicts);
        apply(&mut m, &mut t, &p);
        (m, t)
    }

    /// How many lines each name has.
    fn lines_by_name((m, t): (Meeting, Transcript)) -> BTreeMap<String, usize> {
        let mut out = BTreeMap::new();
        for s in &t.segments {
            let name = &m.speakers[s.speaker.as_deref().unwrap()].name;
            *out.entry(name.clone()).or_insert(0) += 1;
        }
        out
    }

    #[test]
    fn nobody_else_is_taken_for_the_user() {
        let sight: &[&str] = &["Anna", "Boris", "Clara"];
        let say = |who: &'static str, n: usize| vec![(REMOTE, who, sight); n];
        let call = |clara: Vec<(&'static str, &'static str, &'static [&'static str])>| {
            [say("Anna", 11), clara, say("Boris", 11)].concat()
        };
        // The user answers Clara, and the main tile keeps showing her.
        let answer = vec![(ME, "Clara", sight); 3];
        let frames = call([say("Clara", 2), answer, say("Clara", 2)].concat());
        let page = ["Anna", "Boris", "Clara"];
        let listed = lines_by_name(after(&frames, Some("Georgy"), &page));
        assert_eq!(listed["Clara"], 4, "{listed:?}");
        // Without the list she may be the user, but nobody else gets her lines.
        let alone = lines_by_name(after(&frames, Some("Me"), &[]));
        assert_eq!((alone["Anna"], alone["Boris"]), (11, 11), "{alone:?}");
        assert_eq!(alone["Others"], 4);
        // One frame in which her tile was misread for the user's.
        let frames = call([say("Clara", 3), say("*Clara", 1)].concat());
        let misread = lines_by_name(after(&frames, Some("Me"), &[]));
        assert!(misread["Clara"] >= 3, "{misread:?}");
        assert_eq!((misread["Anna"], misread["Boris"]), (11, 11));
    }

    #[test]
    fn lines_of_somebody_whose_name_is_always_cut_are_not_given_to_others() {
        let sight: &[&str] = &["Anna", "Vincent Moreau", "Vincent…"];
        let say = |who: &'static str| vec![(REMOTE, who, sight); 10];
        let frames = [say("Anna"), say("Vincent…"), say("Vincent Moreau")].concat();
        let names = lines_by_name(after(&frames, Some("Georgy"), &[]));
        assert_eq!(names["Others"], 10, "{names:?}");
        assert_eq!((names["Anna"], names["Vincent Moreau"]), (10, 10));
    }

    #[test]
    fn a_voice_shared_with_a_cut_name_is_not_all_hers() {
        let sight: &[&str] = &["Anna", "Vincent…", "Vincent Moreau"];
        let say = |id: &'static str, who: &'static str, n: usize| vec![(id, who, sight); n];
        let frames = [
            say("s1", "Anna", 3),
            say("s1", "Vincent…", 9),
            say("s2", "Vincent Moreau", 3),
        ]
        .concat();
        let names = lines_by_name(after(&frames, None, &[]));
        assert_eq!(names["Anna"], 3, "{names:?}");
        assert_eq!((names["Speaker 1"], names["Vincent Moreau"]), (9, 3));
    }

    #[test]
    fn a_part_of_their_own_name_is_nobody_else() {
        // While Vincent shares his screen, his name is on it whole, and his
        // tile has room for a part of it.
        let sight: &[&str] = &["Vincent Moreau", "Anna"];
        let shared: &[&str] = &["Vincent…", "Vincent Moreau", "Anna"];
        let frames = [
            vec![("s1", "Vincent Moreau", sight); 4],
            vec![("s1", "Vincent…", shared); 3],
            vec![("s2", "Anna", sight); 3],
        ]
        .concat();
        let names = lines_by_name(after(&frames, None, &[]));
        assert_eq!(
            (names["Vincent Moreau"], names["Anna"]),
            (7, 3),
            "{names:?}"
        );
    }

    #[test]
    fn what_is_left_of_a_split_voice_loses_a_name_read_for_all_of_it() {
        let mut m = meeting(&[("s1", "Anna"), ("s2", "Speaker 1"), ("s3", "Boris")]);
        for id in ["s1", "s3"] {
            m.speakers.get_mut(id).unwrap().named_by = Some(ChosenBy::Video);
        }
        let mut t = transcript(vec![
            seg(0.0, 10.0, "s1"),
            seg(20.0, 30.0, "s1"),
            seg(40.0, 50.0, "s1"),
            seg(60.0, 70.0, "s2"),
            seg(80.0, 90.0, "s3"),
            seg(100.0, 110.0, "s3"),
        ]);
        let part = |id: &str, at: u64| VoiceSplit {
            from: id[..2].into(),
            id: id.into(),
            lines: vec![at],
            rest: None,
        };
        let unclear = |speaker: &str, why: Why| Unclear {
            speaker: speaker.into(),
            why,
            frames: vec![],
        };
        // Both parts of s1 are somebody's and a line is left. All of s3's are.
        let found = Found {
            splits: vec![part("s1-2", 0), part("s1-3", 20_000), part("s3-2", 80_000)],
            unclear: vec![unclear("s1", Why::Unsure), unclear("s2", Why::Short)],
            ..Found::default()
        };
        let before = t.clone();
        for split in &splits(&m, &found) {
            assert_eq!(speakers::split(&mut m, &mut t, split), 1);
        }
        assert_eq!(m.speakers["s1"].name, "Speaker 2");
        assert_eq!(m.speakers["s1"].named_by, None);
        assert_eq!(m.speakers["s3"].name, "Boris");
        // A name the user typed meanwhile is the voice's all the same.
        let mut typed = meeting(&[("s1", "Max")]);
        typed.speakers.get_mut("s1").unwrap().named_by = Some(ChosenBy::User);
        let rest = VoiceSplit {
            rest: Some("Speaker 2".into()),
            ..part("s1-2", 0)
        };
        assert_eq!(speakers::split(&mut typed, &mut before.clone(), &rest), 1);
        assert_eq!(typed.speakers["s1"].name, "Max");

        // The review shows only frames of the line that is left.
        let tmp = tempfile::tempdir().unwrap();
        let frames: Vec<(Moment, PathBuf)> = [5_000, 25_000, 45_000]
            .map(|at_ms| {
                let path = tmp.path().join(format!("{at_ms}.jpg"));
                std::fs::write(&path, b"jpeg").unwrap();
                let speaker = "s1".into();
                (Moment { speaker, at_ms }, path)
            })
            .into();
        let seen = Seen {
            frames: &frames,
            sightings: &vec![Sighting::default(); 3],
            found: &found,
        };
        let unclear = seen.unclear(&before, tmp.path()).unwrap();
        let at: Vec<u64> = unclear[0].frames.iter().map(|f| f.at_ms).collect();
        assert_eq!(at, [45_000]);
    }

    #[test]
    fn the_first_look_never_takes_more_than_its_frames() {
        // An OpenAI transcript that was split before: "remote", which says
        // little now, and seven parts of it.
        let segments: Vec<Segment> = (0..200)
            .map(|i| {
                let (id, len) = match i % 9 {
                    0 => (REMOTE.to_string(), 3.0),
                    1 => (ME.to_string(), 6.0),
                    n => (format!("{REMOTE}-{n}"), 8.0),
                };
                seg(i as f64 * 10.0, i as f64 * 10.0 + len, &id)
            })
            .collect();
        let moments = first_look(&segments, &|id| id == ME);
        assert!(moments.len() <= MAX_FRAMES, "{}", moments.len());
        assert!(moments.iter().any(|m| m.speaker == ME));
        // The few that are left for the rest are not all from its beginning.
        let end = segments.last().unwrap().end_ms;
        assert!(*at(&moments, REMOTE).last().unwrap() > end / 3);
        // Nobody to tell the user from: no frames of them.
        let diarized = [seg(0.0, 10.0, ME), seg(20.0, 30.0, "s2")];
        let moments = first_look(&diarized, &|id| id == ME);
        assert_eq!(moments.len(), 1);
    }

    #[test]
    fn a_second_person_with_short_lines_is_noticed() {
        // Anna's lines are long, and Boris's under the same voice are short.
        let segments: Vec<Segment> = (0..40)
            .map(|i| {
                let start = i as f64 * 20.0;
                seg(start, start + if i % 4 == 3 { 4.0 } else { 15.0 }, "s2")
            })
            .collect();
        let moments = pick(&segments, &|_| false);
        // Eight minutes of talk: a frame for each.
        assert_eq!(moments.len(), PER_TALKER);
        let boris = |at: u64| (at / 20_000) % 4 == 3;
        assert_eq!(moments.iter().filter(|m| boris(m.at_ms)).count(), 1);
    }

    #[test]
    fn a_name_the_app_shortens_is_never_taken_for_another_persons() {
        let say = |id: &'static str, marked: &'static str, names: &'static [&'static str]| {
            vec![(id, marked, names); 2]
        };
        // Two Vincents; the other one's name never fits its tile.
        let sight: &[&str] = &["Vincent Moreau", "Vincent…", "Boris"];
        let frames = [
            say("s1", "Vincent Moreau", sight),
            say("s2", "Vincent…", sight),
            say("s3", "Boris", sight),
        ];
        assert_eq!(
            names_after(&frames.concat(), None),
            ["Vincent Moreau", "Speaker 2", "Boris"]
        );
        // Elena Sidorova, the beginning of whose name is always covered.
        let sight: &[&str] = &["Anna Fedorova", "…orova", "Boris"];
        let frames = [
            say("s1", "Anna Fedorova", sight),
            say("s2", "…orova", sight),
            say("s3", "Boris", sight),
        ];
        assert_eq!(
            names_after(&frames.concat(), None),
            ["Anna Fedorova", "Speaker 2", "Boris"]
        );
    }

    #[test]
    fn one_on_one_calls_get_the_other_persons_name() {
        let call = |names: &'static [&'static str], own: &'static str| {
            let (anna, me) = ((REMOTE, "Anna", names), (ME, own, names));
            vec![anna, anna, me, anna, me, me, anna, me, anna, me]
        };
        let both: &[&str] = &["Anna", "Georgy"];
        let clear = call(both, "Georgy");
        assert_eq!(names_after(&clear, Some("Me")), ["Anna", "Me"]);
        // One of her frames still marks the user's own tile.
        let mut late = clear.clone();
        late[1].1 = "*Georgy";
        assert_eq!(names_after(&late, Some("Me")), ["Anna", "Me"]);
        // One of the user's frames still marks her.
        let mut late = clear;
        late[9].1 = "Anna";
        assert_eq!(names_after(&late, Some("Me")), ["Anna", "Me"]);
        // The user's tile is too small for the name Offrecord knows.
        let cut = call(&["Anna", "Konstantin Vas…"], "Konstantin Vas…");
        let known = Some("Konstantin Vasiliev");
        assert_eq!(names_after(&cut, known), ["Anna", "Konstantin Vasiliev"]);
        // Unknown, it may be a third person, but the frames show who says what.
        assert_eq!(names_after(&cut, Some("Me")), ["Anna", "Me"]);
    }

    /// s2's first two lines are Anna's (s1), the other one Boris's.
    fn split_review() -> (Meeting, Transcript) {
        let mut m = meeting(&[
            ("s1", "Speaker 1"),
            ("s2", "Speaker 2"),
            ("s3", "Speaker 3"),
        ]);
        let t = transcript(vec![
            seg(0.0, 10.0, "s1"),
            seg(10.0, 20.0, "s2"),
            seg(30.0, 40.0, "s2"),
            seg(50.0, 55.0, "s2"),
            seg(60.0, 61.0, "s3"),
        ]);
        let mut r = review(vec![
            NameChange::Rename {
                speaker: "s1".into(),
                name: "Anna".into(),
                frames: vec![],
            },
            NameChange::Rename {
                speaker: "s2-2".into(),
                name: "Boris".into(),
                frames: vec![],
            },
            NameChange::Merge {
                from: "s2".into(),
                into: "s1".into(),
                frames: vec![],
            },
        ]);
        r.splits = vec![VoiceSplit {
            from: "s2".into(),
            id: "s2-2".into(),
            lines: vec![50_000],
            rest: None,
        }];
        r.unclear = vec![Unclear {
            speaker: "s3".into(),
            why: Why::Short,
            frames: vec![],
        }];
        m.names_review = Some(r);
        (m, t)
    }

    fn pairs(of: &[(&str, &str)]) -> BTreeMap<String, String> {
        of.iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect()
    }

    fn who(t: &Transcript) -> Vec<&str> {
        t.segments
            .iter()
            .filter_map(|s| s.speaker.as_deref())
            .collect()
    }

    #[test]
    fn a_review_splits_a_voice_that_is_two_people() {
        let (mut m, mut t) = split_review();
        let choice = Choice {
            splits: vec!["s2-2".into()],
            // s3 said too little for a frame, but the user knows the voice.
            merges: pairs(&[("s2", "s1"), ("s3", "s2-2")]),
            names: pairs(&[("s1", "Anna"), ("s2-2", "Boris")]),
            ..Choice::default()
        };
        assert_eq!(apply_review(&mut m, &mut t, &choice), Some((2, 2)));
        assert_eq!(who(&t), ["s1", "s1", "s1", "s2-2", "s2-2"]);
        assert_eq!(m.speakers["s2-2"].name, "Boris");
        assert_eq!(m.speakers["s2-2"].named_by, Some(ChosenBy::Video));
        let by: Vec<_> = m.merges.iter().map(|m| (m.from.as_str(), m.by)).collect();
        assert_eq!(by, [("s2", ChosenBy::Video), ("s3", ChosenBy::User)]);
        // Both merges can still be undone.
        assert!(speakers::separate(&mut m, &mut t, "s3"));
        assert!(speakers::separate(&mut m, &mut t, "s2"));
        assert_eq!(who(&t), ["s1", "s2", "s2", "s2-2", "s3"]);
    }

    #[test]
    fn a_review_follows_merges_made_while_it_waited() {
        // Speaker 1 is the same person as Speaker 3, the user says, and the
        // dialog sends what comes of that.
        let (mut m, mut t) = split_review();
        speakers::merge(&mut m, &mut t, Some("s1"), "s3", ChosenBy::User);
        let choice = Choice {
            splits: vec!["s2-2".into()],
            merges: pairs(&[("s2", "s3")]),
            names: pairs(&[("s3", "Anna"), ("s2-2", "Boris")]),
            ..Choice::default()
        };
        assert_eq!(apply_review(&mut m, &mut t, &choice), Some((2, 1)));
        assert_eq!(who(&t), ["s3", "s3", "s3", "s2-2", "s3"]);
        // Still what the video says: s2 is Speaker 1, who is s3 now.
        assert_eq!(m.merges[1].by, ChosenBy::Video);
        assert_eq!(m.speakers["s3"].named_by, Some(ChosenBy::Video));
    }

    #[test]
    fn a_name_read_for_the_speaker_it_was_to_join_is_not_typed() {
        // The user leaves s2-2 with its voice, and s1, whom the video matched
        // with it, gets its name.
        let (mut m, mut t) = split_review();
        m.names_review.as_mut().unwrap().changes[0] = NameChange::Merge {
            from: "s1".into(),
            into: "s2-2".into(),
            frames: vec![],
        };
        let choice = Choice {
            names: pairs(&[("s1", "Boris"), ("s3", "Boris")]),
            ..Choice::default()
        };
        assert_eq!(apply_review(&mut m, &mut t, &choice), Some((2, 0)));
        assert_eq!(m.speakers["s1"].named_by, Some(ChosenBy::Video));
        assert_eq!(m.speakers["s3"].named_by, Some(ChosenBy::User));
    }

    #[test]
    fn a_suggestion_turned_down_keeps_the_two_apart() {
        let (mut m, mut t) = split_review();
        let choice = Choice {
            merges: pairs(&[("s2", "s3")]),
            ..Choice::default()
        };
        assert_eq!(apply_review(&mut m, &mut t, &choice), Some((0, 1)));
        // The user's own match, and not the suggested one.
        assert_eq!(m.merges[0].by, ChosenBy::User);
        assert_eq!(m.kept_apart, [["s2".to_string(), "s1".to_string()]]);
    }

    #[test]
    fn a_split_the_user_turns_down_leaves_the_lines_where_they_are() {
        let (mut m, mut t) = split_review();
        let choice = Choice {
            merges: pairs(&[("s2", "s1"), ("s3", "s1")]),
            names: pairs(&[("s1", "Anna")]),
            ..Choice::default()
        };
        assert_eq!(apply_review(&mut m, &mut t, &choice), Some((1, 2)));
        assert_eq!(who(&t), ["s1"; 5]);
        assert!(!m.speakers.contains_key("s2-2"));
        assert!(m.kept_apart.is_empty(), "{:?}", m.kept_apart);
    }

    #[test]
    fn a_name_typed_for_an_unclear_voice_is_the_users() {
        let (mut m, mut t) = split_review();
        let choice = Choice {
            names: pairs(&[("s3", " Clara "), ("gone", "Nobody"), ("s1", "")]),
            ..Choice::default()
        };
        assert_eq!(apply_review(&mut m, &mut t, &choice), Some((1, 0)));
        assert_eq!(m.speakers["s3"].name, "Clara");
        assert_eq!(m.speakers["s3"].named_by, Some(ChosenBy::User));
        assert!(!m.speakers.contains_key("gone"));
        assert_eq!(m.speakers["s1"].name, "Speaker 1");
    }

    #[test]
    fn a_part_of_a_named_voice_is_a_change_even_under_the_same_name() {
        // An earlier look called the whole voice Boris. Most of it is Anna.
        let tmp = tempfile::tempdir().unwrap();
        let mut m = meeting(&[("s1", "Boris")]);
        m.speakers.get_mut("s1").unwrap().named_by = Some(ChosenBy::Video);
        let mut t = transcript(vec![seg(0.0, 10.0, "s1"), seg(20.0, 25.0, "s1")]);
        let splits = [VoiceSplit {
            from: "s1".into(),
            id: "s1-2".into(),
            lines: vec![20_000],
            rest: None,
        }];
        assert_eq!(speakers::split(&mut m, &mut t, &splits[0]), 1);
        let found = Found {
            verdicts: BTreeMap::from([
                ("s1".to_string(), verdict("Anna")),
                ("s1-2".to_string(), verdict("Boris")),
            ]),
            splits: splits.to_vec(),
            unclear: vec![],
        };
        let seen = Seen {
            frames: &[],
            sightings: &[],
            found: &found,
        };
        let plan = plan(&m, &t, &found.verdicts);
        let dir = tmp.path().join("review");
        let changes = review_changes(&m, &plan, &splits, &seen, &dir).unwrap();
        assert_eq!(changes.len(), 2, "{changes:?}");
    }

    #[test]
    fn review_changes_that_no_longer_fit_are_left_out() {
        // Since the review: the user merged s2 by hand and s9 is gone.
        let mut m = meeting(&[("s1", "Speaker 1")]);
        let mut t = transcript(vec![seg(0.0, 10.0, "s1")]);
        m.names_review = Some(review(vec![
            NameChange::Rename {
                speaker: "s9".into(),
                name: "Anna".into(),
                frames: vec![],
            },
            NameChange::Merge {
                from: "s2".into(),
                into: "s1".into(),
                frames: vec![],
            },
        ]));
        let choice = Choice {
            merges: pairs(&[("s2", "s1")]),
            names: pairs(&[("s9", "Anna")]),
            ..Choice::default()
        };
        assert_eq!(apply_review(&mut m, &mut t, &choice), Some((0, 0)));
        assert!(m.merges.is_empty() && m.kept_apart.is_empty());
        assert!(!m.speakers.contains_key("s9"));
        assert!(m.names_review.is_none());
    }

    #[test]
    fn a_review_shows_only_real_changes_with_their_frames() {
        let tmp = tempfile::tempdir().unwrap();
        let asked = [
            ("s1", 1_000),
            ("s1", 70_000),
            ("s2", 140_000),
            ("s3", 200_000),
        ];
        let frames: Vec<(Moment, PathBuf)> = asked
            .iter()
            .map(|(speaker, at_ms)| {
                let path = tmp.path().join(format!("work-{at_ms}.jpg"));
                std::fs::write(&path, b"jpeg").unwrap();
                let moment = Moment {
                    speaker: speaker.to_string(),
                    at_ms: *at_ms,
                };
                (moment, path)
            })
            .collect();
        let sightings = [seen("Anna"), seen("Bob"), seen("Clara"), seen("")];
        let found = Found {
            verdicts: BTreeMap::from([
                ("s1".to_string(), verdict("Anna")),
                ("s2".to_string(), verdict("Clara")),
            ]),
            splits: vec![],
            unclear: vec![Unclear {
                speaker: "s3".into(),
                why: Why::Unread,
                frames: vec![],
            }],
        };
        let seen = Seen {
            frames: &frames,
            sightings: &sightings,
            found: &found,
        };
        // s2 is already called Clara (the one participant on the page).
        let m = meeting(&[("s1", "Speaker 1"), ("s2", "Clara")]);
        let plan = Plan {
            names: vec![("s1".into(), "Anna".into()), ("s2".into(), "Clara".into())],
            ..Plan::default()
        };
        let dir = tmp.path().join("review");
        let changes = review_changes(&m, &plan, &[], &seen, &dir).unwrap();
        assert_eq!(changes.len(), 1);
        let NameChange::Rename {
            speaker, frames, ..
        } = &changes[0]
        else {
            panic!("{changes:?}");
        };
        assert_eq!(speaker, "s1");
        // Only the frame that showed Anna, not the one that showed Bob.
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].at_ms, 1_000);
        assert!(dir.join(&frames[0].file).is_file());
        // Nobody could be read in s3's: the user may know the face.
        let t = transcript(vec![seg(195.0, 205.0, "s3")]);
        let unclear = seen.unclear(&t, &dir).unwrap();
        assert_eq!(unclear[0].frames[0].at_ms, 200_000);
        assert!(dir.join(&unclear[0].frames[0].file).is_file());
    }

    #[test]
    fn people_talking_at_once_are_not_merged() {
        let m = meeting(&[]);
        let t = transcript(vec![seg(0.0, 30.0, "s1"), seg(10.0, 20.0, "s2")]);
        let verdicts = BTreeMap::from([
            ("s1".to_string(), verdict("Anna")),
            ("s2".to_string(), verdict("Anna")),
        ]);
        let p = plan(&m, &t, &verdicts);
        assert!(p.merges.is_empty());
        assert_eq!(p.names, [("s1".to_string(), "Anna".to_string())]);
    }

    #[test]
    fn the_user_and_names_the_user_typed_are_left_alone() {
        let mut m = meeting(&[]);
        m.speakers.insert("s1".into(), Speaker::new("Georgy", true));
        let mut typed = Speaker::new("Bob", false);
        typed.named_by = Some(ChosenBy::User);
        m.speakers.insert("s2".into(), typed);
        let t = transcript(vec![
            seg(0.0, 10.0, "s1"),
            seg(10.0, 20.0, "s2"),
            seg(20.0, 30.0, "s3"),
        ]);
        let verdicts = BTreeMap::from([
            ("s1".to_string(), verdict("Anna")),
            ("s2".to_string(), verdict("Anna")),
            (
                "s3".to_string(),
                Verdict {
                    name: None,
                    is_self: true,
                },
            ),
        ]);
        // s3 "is the user" by the frames, but the microphone found them already.
        assert_eq!(plan(&m, &t, &verdicts), Plan::default());
    }

    #[test]
    fn names_typed_before_they_were_marked_stay() {
        let participants = [crate::meeting::Participant {
            name: "Anna Petrova".into(),
            id: None,
            is_self: false,
        }];
        let typed = |name: &str| typed_by_user(&Speaker::new(name, false), &participants);
        for automatic in [
            "Speaker 2",
            "Speaker 12",
            "Room 3",
            "Others",
            "Me",
            "Anna Petrova",
        ] {
            assert!(!typed(automatic), "{automatic}");
        }
        for by_hand in ["Boris", "Speaker", "Speaker two", "Room 2b"] {
            assert!(typed(by_hand), "{by_hand}");
        }
        // With several others listed, a participant's name was picked by hand.
        let several = [
            participants[0].clone(),
            crate::meeting::Participant {
                name: "Boris".into(),
                id: None,
                is_self: false,
            },
        ];
        assert!(typed_by_user(&Speaker::new("Boris", false), &several));
        let mut read = Speaker::new("Boris", false);
        read.named_by = Some(ChosenBy::Video);
        assert!(!typed_by_user(&read, &participants));

        // An older meeting: "Boris" was typed by hand, so the video names
        // only the others.
        let m = meeting(&[("s1", "Boris"), ("s2", "Speaker 2")]);
        let t = transcript(vec![seg(0.0, 10.0, "s1"), seg(10.0, 20.0, "s2")]);
        let verdicts = BTreeMap::from([
            ("s1".to_string(), verdict("Clara")),
            ("s2".to_string(), verdict("Dmitry")),
        ]);
        assert_eq!(
            plan(&m, &t, &verdicts).names,
            [("s2".to_string(), "Dmitry".to_string())]
        );
    }

    #[test]
    fn a_voice_shown_as_the_user_is_someone_in_the_same_room() {
        let mut m = meeting(&[("s2", "Room 2")]);
        m.speakers.insert("s1".into(), Speaker::new("Georgy", true));
        let t = transcript(vec![seg(0.0, 10.0, "s1"), seg(10.0, 20.0, "s2")]);
        let verdicts = BTreeMap::from([("s2".to_string(), verdict("georgy"))]);
        assert_eq!(plan(&m, &t, &verdicts), Plan::default());
    }

    #[test]
    fn the_user_is_found_by_frames_when_nothing_else_tells() {
        let mut m = meeting(&[("s1", "Speaker 1"), ("s2", "Speaker 2")]);
        m.participants = vec![crate::meeting::Participant {
            name: "Georgy".into(),
            id: None,
            is_self: true,
        }];
        let mut t = transcript(vec![seg(0.0, 10.0, "s1"), seg(10.0, 20.0, "s2")]);
        let verdicts = BTreeMap::from([(
            "s2".to_string(),
            Verdict {
                name: Some("Georgy G.".into()),
                is_self: true,
            },
        )]);
        let p = plan(&m, &t, &verdicts);
        assert_eq!(p.me.as_deref(), Some("s2"));
        apply(&mut m, &mut t, &p);
        assert!(m.speakers["s2"].is_me);
        assert_eq!(m.speakers["s2"].name, "Georgy");
    }

    #[test]
    fn answers_are_matched_to_frames_by_number() {
        let value = json!({"frames": [
            {"frame": 2, "speaker": "Anna", "is_self": false, "names": ["anna", "Boris"]},
            {"frame": 3, "speaker": "John Smith", "is_self": false, "names": ["Boris"]},
            {"frame": 9, "speaker": "Nobody", "is_self": false, "names": []},
            {"frame": 0, "speaker": "Zero", "is_self": false, "names": []}
        ]});
        let s = sightings_from(value, 3, &[]).unwrap();
        assert_eq!(s[0], Sighting::default());
        assert_eq!(s[1].speaker, "Anna");
        // Not readable in its own frame: a guess.
        assert_eq!(s[2].speaker, "");
        assert_eq!(s[2].names, ["Boris"]);
        assert!(sightings_from(json!({"nope": 1}), 1, &[]).is_err());
    }

    #[test]
    fn a_partly_covered_name_is_completed_from_other_frames() {
        let frame = |n: i64, speaker: &str, names: &[&str]| json!({"frame": n, "speaker": speaker, "is_self": false, "names": names});
        let value = json!({"frames": [
            frame(1, "Milena Ivanova", &["Milena Ivanova", "Boris Petrov"]),
            // Something lies over the beginning; another model spells it "...".
            frame(2, "…lena Ivanova", &["…lena Ivanova", "Boris Petrov"]),
            frame(3, "...nova", &["Boris Petrov", "...nova"]),
            // The call page's name, which no frame shows whole (and the model
            // forgot to list).
            frame(4, "Margaret Th…", &[]),
        ]});
        let listed = ["Margaret Thornfield-Ashworth".to_string()];
        let s = sightings_from(value, 4, &listed).unwrap();
        assert_eq!(s[1].speaker, "Milena Ivanova");
        assert_eq!(s[1].names, ["Milena Ivanova", "Boris Petrov"]);
        assert_eq!(s[2].speaker, "Milena Ivanova");
        assert_eq!(s[3].speaker, "Margaret Thornfield-Ashworth");
    }

    #[test]
    fn a_misread_name_gets_the_spelling_of_the_other_frames() {
        let frame = |n: i64, speaker: &str, others: &[&str]| {
            let names: Vec<&str> = [speaker].iter().chain(others).copied().collect();
            json!({"frame": n, "speaker": speaker, "is_self": false, "names": names})
        };
        let read = |frames: Vec<serde_json::Value>, listed: &[String]| -> Vec<String> {
            let n = frames.len();
            let s = sightings_from(json!({"frames": frames}), n, listed).unwrap();
            s.into_iter().map(|s| s.speaker).collect()
        };
        // A syllable lost on a small tile, and the end of the name in a frame
        // where something covers the rest.
        let frames = vec![
            frame(1, "Milena Sokorova", &["Boris"]),
            frame(2, "Milena Sokorova", &["Boris"]),
            frame(3, "Milena Sokolorova", &["Boris"]),
            frame(4, "milena sokolorova", &["Boris"]),
            frame(5, "Milena Sokolorova", &[]),
            frame(6, "…olorova", &["Boris"]),
        ];
        assert_eq!(read(frames.clone(), &[]), ["Milena Sokolorova"; 6]);
        // The call page knows better than most frames.
        let listed = ["Milena Sokorova".to_string()];
        let known = read(frames[..5].to_vec(), &listed);
        assert_eq!(known, ["Milena Sokorova"; 5]);
        // Next to each other in one frame: two people.
        let mut two = frames.clone();
        two[1] = frame(2, "Milena Sokorova", &["Milena Sokolorova"]);
        let both = read(two, &[]);
        assert_eq!(both[0], "Milena Sokorova");
        assert_eq!(both[2], "Milena Sokolorova");
        // Where one person is in sight at a time, nothing says that it is one,
        // unless one spelling is rare.
        let alone = |n: i64, name: &str| frame(n, name, &[]);
        let names = [
            "Ivan Morozov",
            "Ivan Mironov",
            "Ivan Morozov",
            "Ivan Mironov",
        ];
        let turns = (1..).zip(names).map(|(n, name)| alone(n, name)).collect();
        assert_eq!(read(turns, &[]), names);
        let mut rare: Vec<_> = (1..5).map(|n| alone(n, "Ivan Morozov")).collect();
        rare.push(alone(5, "Ivan Mirozov"));
        assert_eq!(read(rare, &[]), ["Ivan Morozov"; 5]);
    }

    #[test]
    fn names_side_by_side_stay_two_whatever_is_between_them() {
        let one = |names: &[&str]| Sighting {
            speaker: names[0].into(),
            names: names.iter().map(|n| n.to_string()).collect(),
            ..Sighting::default()
        };
        // The middle spelling is close to both others, who are seen together.
        let mut seen = vec![
            one(&["Ivan Morozov", "Boris"]),
            one(&["Ivan Morozov", "Boris"]),
            one(&["Ivan Morozin", "Ivan Merozin", "Boris"]),
            one(&["Ivan Merozin", "Boris"]),
        ];
        one_spelling(&mut seen, &Listed::default());
        assert_ne!(seen[2].names[0], seen[2].names[1]);
    }

    #[test]
    fn nobody_is_corrected_into_a_user_whom_no_frame_shows() {
        let listed = Listed {
            user: vec!["Evgeny Orlovsky".into()],
            ..Listed::default()
        };
        let seen = Sighting {
            speaker: "Evgeny Orlovski".into(),
            names: vec!["Evgeny Orlovski".into()],
            ..Sighting::default()
        };
        let seen = together(vec![seen; 3], &listed);
        assert_eq!(seen[0].speaker, "Evgeny Orlovski");
    }

    #[test]
    fn names_that_are_only_alike_stay_apart() {
        for (a, b) in [
            ("Martin", "Marina"),
            ("Anna Petrova", "Inna Petrova"),
            ("Marina Orlova", "Karina Orlova"),
            ("Maria Orlova", "Marina Orlova"),
            ("Ivan Petrov", "Ivana Petrova"),
            ("Boris Petrov", "Boris Sidorov"),
            ("Petrov", "Boris Petrov"),
            ("Anna Petrova", "anna petrova"),
        ] {
            assert!(!may_be_misread(a, b), "{a}, {b}");
        }
        for (a, b) in [
            ("Boris Petrovsky", "Boris Petrosky"),
            ("Margaret Thornfield", "Margaret Thornfeld"),
            ("Konstantin Orlov", "konstantn Orlov"),
        ] {
            assert!(may_be_misread(a, b) && may_be_misread(b, a), "{a}, {b}");
        }
    }

    #[test]
    fn a_part_that_fits_nobody_or_several_names_nobody() {
        let known = ["Anna Petrova".to_string(), "Inna Petrova".to_string()];
        assert_eq!(whole_name("…nna Petrova", &known), None);
        assert_eq!(whole_name("An… Petrova", &known), Some(&known[0]));
        assert_eq!(whole_name("…ova", &known[..1]), None, "too short");
        assert_eq!(whole_name("…", &known[..1]), None);
        assert_eq!(whole_name("…Sidorova", &known), None);
        assert_eq!(whole_name("Anna Petrova", &known), None, "not a part");

        // Two frames with the same part don't make a name of it, and it is
        // no participant; but somebody is there.
        let value = json!({"frames": [
            {"frame": 1, "speaker": "…orova", "is_self": false, "names": ["…orova", "Boris"]},
            {"frame": 2, "speaker": "…orova", "is_self": false, "names": ["…orova", "Boris"]}
        ]});
        let s = sightings_from(value, 2, &[]).unwrap();
        assert!(s.iter().all(|s| s.speaker.is_empty()));
        let seen: Vec<String> = participants_seen(&s).into_iter().map(|p| p.name).collect();
        assert_eq!(seen, ["Boris"]);
    }

    #[test]
    fn a_part_next_to_the_whole_name_is_somebody_else() {
        let frame = |n: i64, speaker: &str, names: &[&str]| json!({"frame": n, "speaker": speaker, "is_self": false, "names": names});
        let read = |frames: Vec<serde_json::Value>, listed: &[String]| -> Vec<String> {
            let n = frames.len();
            let s = sightings_from(json!({"frames": frames}), n, listed).unwrap();
            s.into_iter().map(|s| s.speaker).collect()
        };
        // Two Vincents, one of whose names never fits its tile, and Elena
        // Sidorova under something that always covers the beginning of hers.
        let all = ["Vincent Moreau", "Vincent…", "Anna Petrova", "…rova"];
        let frames = vec![
            frame(1, "Vincent Moreau", &all[..2]),
            frame(2, "Vincent…", &all[..2]),
            frame(3, "Anna Petrova", &all[2..]),
            frame(4, "…rova", &all[2..]),
            // Next to nobody, but it has been somebody else twice.
            frame(5, "…rova", &["…rova"]),
            // The other side of her name: the app has room for a part of it.
            frame(6, "Anna Pet…", &["Anna Pet…"]),
        ];
        assert_eq!(
            read(frames.clone(), &[]),
            ["Vincent Moreau", "", "Anna Petrova", "", "", "Anna Petrova"]
        );
        // The call page knows of one Vincent only, but its list may lack
        // somebody: the whole name is marked as talking next to the part.
        let listed = ["Vincent Moreau", "Boris"].map(String::from);
        assert_eq!(read(frames, &listed)[1], "");
    }

    #[test]
    fn a_presenter_is_shown_twice_and_is_one_person() {
        let frame = |n: i64, speaker: &str, names: &[&str]| json!({"frame": n, "speaker": speaker, "is_self": false, "names": names});
        let value = json!({"frames": [
            // A presenter: their own tile, and their screen, which has no mark.
            frame(1, "Vincent…", &["Vincent…", "Vincent Moreau", "Boris"]),
            frame(2, "Vincent…", &["Vincent…", "Boris"]),
            // The list of participants is open: every name is there twice.
            frame(3, "Vincent…", &["Vincent…", "Marg…", "Vincent Moreau", "Margaret Thornfield"]),
            frame(4, "Marg…", &["Vincent…", "Marg…", "Vincent Moreau", "Margaret Thornfield"]),
            frame(5, "Marg…", &["Vincent…", "Marg…"]),
        ]});
        let read = |listed: &[String]| -> Vec<String> {
            let s = sightings_from(value.clone(), 5, listed).unwrap();
            s.into_iter().map(|s| s.speaker).collect()
        };
        // Seen next to the whole name, it may be another Vincent, except where
        // everybody is there twice.
        let (vincent, margaret) = ("Vincent Moreau", "Margaret Thornfield");
        assert_eq!(read(&[]), ["", "", vincent, margaret, margaret]);
        // The call page knows of one.
        let listed = [vincent, "Boris", margaret].map(String::from);
        assert_eq!(
            read(&listed),
            [vincent, vincent, vincent, margaret, margaret]
        );
    }

    #[test]
    fn participants_are_collected_from_the_frames() {
        let frames = [
            Sighting {
                names: vec!["Anna".into(), "Boris".into(), "anna".into()],
                ..Default::default()
            },
            Sighting {
                names: vec!["Boris".into(), " ".into()],
                ..Default::default()
            },
        ];
        let p: Vec<String> = participants_seen(&frames)
            .into_iter()
            .map(|p| p.name)
            .collect();
        assert_eq!(p, ["Boris", "Anna"]);
    }

    #[test]
    fn the_request_names_the_app_and_the_participants() {
        let mut m = meeting(&[]);
        m.platform = Some("zoom".into());
        m.participants = vec![crate::meeting::Participant {
            name: "Anna".into(),
            id: None,
            is_self: false,
        }];
        let c = context(&m);
        assert!(c.contains("in Zoom"));
        assert!(c.ends_with("one of them): Anna."));
        assert_eq!(schema()["additionalProperties"], false);
        assert_eq!(
            schema()["properties"]["frames"]["items"]["additionalProperties"],
            false
        );
    }
}
