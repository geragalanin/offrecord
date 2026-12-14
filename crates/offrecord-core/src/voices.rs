//! Who each voice of a transcript is, from the frames taken while it talks.
//!
//! A few frames settle most voices. Some they leave open: nobody could be
//! read in them, or they show different people, because the transcript put
//! two people under one speaker (some diarizers do, and a model that doesn't
//! tell voices apart puts everyone but the user under [`REMOTE`]). Those get
//! one second look at other moments, never a third, so the cost has a ceiling.
//!
//! A voice that is several people is split, but only where the frames tell
//! whose a line is. A frame taken in it does. For the lines between two frames
//! it depends on the call: in an interview people talk in long runs, and a
//! frame speaks for the minutes around it; in a lively meeting it says nothing
//! about the next line. How often neighboring frames show the same person tells
//! which it is ([`reach`]). What stays in doubt stays with the voice: a wrong
//! name on somebody's words is worse than none.
//!
//! Pure functions: [`crate::naming`] reads the frames and applies the result.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

use crate::attribution::REMOTE;
use crate::meeting::{Unclear, VoiceSplit, Why};
use crate::naming::{self, Moment, Sighting, Verdict, name_key};
use crate::transcript::{Segment, Transcript};

/// Frames of the second look: for a voice in whose frames nobody could be
/// read, for one that is several people, and in all.
const FOR_A_NAME: usize = 6;
const FOR_A_SPLIT: usize = 16;
const SECOND_LOOK: usize = 36;
/// With fewer frames a diarized voice whose frames show different people
/// doesn't get the name most of them show, unless every stretch of its talk
/// has one.
const FEW: usize = 8;
/// Moments this close show the same.
const NEW_FRAME_MS: u64 = 5_000;
/// Somebody is one of the people in a diarized voice with this many of its
/// frames, and this share (percent) of those that name anybody. Less is a
/// mark that came late.
const PART_FRAMES: usize = 2;
const PART_SHARE: usize = 15;
/// Everyone but the user is one person when this many frames mark them and
/// nobody else is in sight, or, with others in sight, this many.
const LONE_FRAMES: usize = 3;
const SURE_FRAMES: usize = 24;
/// How many of the user's frames must agree on the name on their tile.
const OWN_AGREEING: usize = 3;
/// Frames this far apart, and closer, must show the same person this often
/// (percent) to speak for the lines between them, over this many pairs at
/// least. Chosen on simulated calls of people who take turns of 10 to 60 s,
/// where it leaves 3% of a group's talk with a wrong name at most (the nearest
/// frame alone, up to 50%), and on a real call.
const AGREEING: usize = 80;
const PAIRS: usize = 5;
/// Doubtful lines that are this share (percent) of a voice's talk or less go
/// to the nearest frame's person after all: a speaker with a few lines that are
/// nobody's is more trouble than help.
const LEFTOVER: u64 = 15;

/// What is known about the people on the call; names as compared.
#[derive(Debug, Clone, Default)]
pub(crate) struct Known<'a> {
    /// The user's voice, and their names.
    pub me: Option<&'a str>,
    pub user: Vec<String>,
    /// Everybody else the call page listed.
    pub others: Vec<String>,
}

/// The frames read so far.
pub(crate) struct Frames<'a> {
    asked: &'a [Moment],
    sightings: &'a [Sighting],
    /// The user's voice.
    me: Option<&'a str>,
    /// The user's names, as compared.
    user: Vec<String>,
    /// Whether a mark of those names is the user's: they are known, on a tile,
    /// and seldom marked while the others talk, or else somebody on the call
    /// has the same name.
    sure: bool,
    /// Somebody marked while the user talks who may be the user.
    maybe: Option<String>,
}

/// Whom a frame shows talking.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mark {
    /// One of the people in the voice.
    Person(usize),
    /// Somebody else, or nobody can tell who.
    Stranger,
    /// No tile is marked, or one that may be the user's.
    Nobody,
}

/// Somebody marked in a voice's frames.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Person {
    key: String,
    name: String,
    frames: usize,
}

/// What all the frames say.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Found {
    /// Who each voice is, parts of split voices included.
    pub verdicts: BTreeMap<String, Verdict>,
    /// Lines that are somebody else's than the rest of their voice.
    pub splits: Vec<VoiceSplit>,
    /// Voices that stay as they are, and why.
    pub unclear: Vec<Unclear>,
}

impl<'a> Frames<'a> {
    pub fn new(asked: &'a [Moment], sightings: &'a [Sighting], known: &Known<'a>) -> Self {
        let on_a_tile = |name: &String| {
            let mut names = sightings.iter().flat_map(|s| &s.names);
            names.any(|n| name_key(n) == *name)
        };
        let mut frames = Self {
            asked,
            sightings,
            me: known.me,
            user: known.user.clone(),
            sure: false,
            maybe: None,
        };
        if known.user.iter().any(on_a_tile) {
            frames.sure = known.user.iter().all(|key| frames.is_rare(key));
            return frames;
        }
        // The user's tile shows a name Offrecord doesn't know, or none: the
        // one marked while they talk, or on a tile labeled "You" (in two
        // frames: one may be misread).
        let mut labeled: BTreeMap<String, usize> = BTreeMap::new();
        for s in sightings.iter().filter(|s| s.is_self) {
            *labeled.entry(name_key(&s.speaker)).or_insert(0) += 1;
        }
        labeled.remove("");
        let labeled = labeled.into_iter().filter(|(_, n)| *n > 1);
        let may_be = |key: &String| !known.others.contains(key) && frames.is_rare(key);
        let shown: Vec<String> = labeled
            .map(|(key, _)| key)
            .chain(frames.own_tile())
            .filter(may_be)
            .collect();
        let maybe = frames.own_marks();
        let maybe = maybe.filter(|(_, times, others)| *times > (*others).max(1));
        frames.maybe = maybe.map(|(key, _, _)| key).filter(may_be);
        frames.user.extend(shown);
        frames
    }

    fn of(&self, voice: &str) -> impl Iterator<Item = &'a Sighting> {
        let pairs = self.asked.iter().zip(self.sightings);
        pairs.filter(move |(m, _)| m.speaker == voice).map(|p| p.1)
    }

    /// The stretches of a voice's talk that no frame of it shows.
    fn unseen(&self, voice: &str, stretches: &[(u64, u64)]) -> Vec<(u64, u64)> {
        let taken = || self.asked.iter().filter(|m| m.speaker == voice);
        let new = |at: u64| taken().all(|m| m.at_ms.abs_diff(at) >= NEW_FRAME_MS);
        let all = stretches.iter().copied();
        all.filter(|(_, at)| new(*at)).collect()
    }

    /// Who is marked most often while the user talks, in how many frames, and
    /// in how many somebody else is.
    fn own_marks(&self) -> Option<(String, usize, usize)> {
        let mut marks: BTreeMap<String, usize> = BTreeMap::new();
        for s in self.of(self.me?) {
            *marks.entry(name_key(&s.speaker)).or_insert(0) += 1;
        }
        marks.remove("");
        let all: usize = marks.values().sum();
        let (key, times) = marks.into_iter().max_by_key(|(_, times)| *times)?;
        Some((key, times, all - times))
    }

    /// The name on the user's own tile: marked in three of their frames at
    /// least, and one more for a frame that marks somebody else.
    fn own_tile(&self) -> Option<String> {
        let (key, times, others) = self.own_marks()?;
        (times >= OWN_AGREEING + others).then_some(key)
    }

    /// Whether the other voices' frames mark this name only now and then. If
    /// not, it isn't the user's: some layouts keep showing whoever spoke last
    /// while the user talks.
    fn is_rare(&self, key: &str) -> bool {
        let voices: BTreeSet<&str> = self.asked.iter().map(|m| m.speaker.as_str()).collect();
        voices
            .into_iter()
            .filter(|id| self.me != Some(id))
            .all(|voice| {
                let others = self.of(voice).filter(|s| !s.is_self);
                let marked: Vec<String> = others
                    .map(|s| name_key(&s.speaker))
                    .filter(|k| !k.is_empty())
                    .collect();
                let times = marked.iter().filter(|k| *k == key).count();
                // One person among many under `REMOTE` may talk little. A
                // diarized voice is mostly one person.
                let share = if voice == REMOTE { 5 } else { 2 };
                times <= marked.len() / share
            })
    }

    /// The people marked in a voice's frames, most often first. The user is
    /// left out: one of their lines may be among the voice's, or their mark
    /// still there.
    fn people(&self, voice: &str) -> Vec<Person> {
        let mut out: Vec<Person> = Vec::new();
        for s in self.of(voice).filter(|s| !s.is_self) {
            let key = name_key(&s.speaker);
            if key.is_empty() || self.user.contains(&key) {
                continue;
            }
            match out.iter_mut().find(|p| p.key == key) {
                Some(p) => p.frames += 1,
                None => out.push(Person {
                    key,
                    name: s.speaker.trim().to_string(),
                    frames: 1,
                }),
            }
        }
        out.sort_by_key(|p| Reverse(p.frames));
        out
    }

    /// Whether the frames say that a voice is the user's. The microphone
    /// found the user, so it is somebody in the same room: the call app marks
    /// the user's tile for them too.
    fn in_the_room(&self, verdict: &Verdict) -> bool {
        let named = verdict.name.as_deref().map(name_key);
        self.me.is_some() && (verdict.is_self || named.is_some_and(|k| self.user.contains(&k)))
    }

    /// Whether somebody marked in a voice's frames is one of the people in
    /// it. `named` is how many of the frames mark anybody.
    fn is_part(&self, voice: &str, person: &Person, named: usize) -> bool {
        if voice != REMOTE {
            return person.frames >= PART_FRAMES && person.frames * 100 >= named * PART_SHARE;
        }
        // Any line may be anybody's here, but a name that no other frame shows
        // was misread.
        let reads = |s: &&Sighting| s.names.iter().any(|n| name_key(n) == person.key);
        self.maybe.as_ref() != Some(&person.key) && self.sightings.iter().filter(reads).count() > 1
    }

    /// The one person behind [`REMOTE`], if it is one. A wrong name on a whole
    /// side of the call is worse than "Others".
    fn lone(&self, people: &[Person]) -> Option<String> {
        let first = people.first()?;
        let known = |name: &String| {
            let key = name_key(name);
            key.is_empty() || key == first.key || self.user.contains(&key)
        };
        let alone = people.len() == 1 && self.of(REMOTE).flat_map(|s| &s.names).all(known);
        let enough = if alone { LONE_FRAMES } else { SURE_FRAMES };
        // Nobody marked time and again is somebody without a tile, on the phone
        // for example.
        let telling = self.of(REMOTE).filter(|s| !shows_nothing(s)).count();
        let marked = first.frames * 4 >= telling * 3;
        let marked = marked && self.strangers(REMOTE, people) < PART_FRAMES;
        (first.frames >= enough && marked).then(|| first.name.clone())
    }

    /// Whom each frame of a voice shows, in time order, of those that tell. A
    /// mark of the user is still there from what they said. Nobody marked may
    /// be somebody on the phone, but not in a diarized voice, which is mostly
    /// one person, nor where a frame has no tiles.
    fn marks(&self, voice: &str, people: &[&Person]) -> Vec<(u64, Mark)> {
        let pairs = self.asked.iter().zip(self.sightings);
        let mut out: Vec<(u64, Mark)> = pairs
            .filter(|(m, _)| m.speaker == voice)
            .filter_map(|(m, s)| {
                let key = name_key(&s.speaker);
                let user = self.user.contains(&key) || self.maybe.as_ref() == Some(&key);
                // A part of a name may be one of them or somebody else.
                let cut = !s.cut.is_empty() && !is_stranger(s, people.iter().copied());
                let nobody = marks_nobody(s) || cut;
                if s.is_self || user && self.sure || nobody && (voice != REMOTE || shows_nothing(s))
                {
                    return None;
                }
                let other = if nobody || user {
                    Mark::Nobody
                } else {
                    Mark::Stranger
                };
                let person = people.iter().position(|p| p.key == key);
                Some((m.at_ms, person.map_or(other, Mark::Person)))
            })
            .collect();
        out.sort_by_key(|(at, _)| *at);
        out
    }

    /// Frames of a voice that mark somebody whose name can't be read whole, and
    /// who is none of the people in it.
    fn strangers(&self, voice: &str, people: &[Person]) -> usize {
        let other = |s: &&Sighting| is_stranger(s, people.iter());
        self.of(voice).filter(other).count()
    }

    /// How many more frames a voice needs: none when the ones there are agree
    /// on who it is.
    fn missing(&self, voice: &str, verdict: Option<&Verdict>) -> usize {
        if verdict.is_some_and(|v| v.is_self || self.in_the_room(v)) {
            return 0;
        }
        let people = self.people(voice);
        match people.len() {
            1 if voice != REMOTE && self.strangers(voice, &people) > 0 => FOR_A_SPLIT,
            0 | 1 if voice != REMOTE && verdict.is_some() => 0,
            0 => FOR_A_NAME,
            1 if voice != REMOTE => FOR_A_NAME,
            1 if self.lone(&people).is_some() => 0,
            // One person so far, but somebody else is in sight.
            1 => SURE_FRAMES,
            _ if voice == REMOTE => SECOND_LOOK,
            _ => FOR_A_SPLIT,
        }
    }
}

fn marks_nobody(s: &Sighting) -> bool {
    s.cut.is_empty() && !s.is_self && s.speaker.trim().is_empty()
}

/// Whether a frame marks somebody whose name can't be read whole, and who is
/// none of these people.
fn is_stranger<'a>(s: &Sighting, mut people: impl Iterator<Item = &'a Person>) -> bool {
    !s.cut.is_empty() && people.all(|p| s.marks_other_than(&p.name))
}

/// Whether a frame has no tiles, as when a shared screen fills the window.
fn shows_nothing(s: &Sighting) -> bool {
    marks_nobody(s) && s.names.iter().all(|n| n.trim().is_empty())
}

/// `n` moments all over a voice's talk: the longest stretch in each of `n`
/// equal shares of it, then the longest of the rest. Long stretches are the
/// surest, and people glued into one voice often talk in different parts of
/// the call. `stretches` are (length, moment).
pub(crate) fn evenly(stretches: &[(u64, u64)], n: usize) -> Vec<u64> {
    let mut rest = stretches.to_vec();
    rest.sort_by_key(|(_, at)| *at);
    let total: u64 = rest.iter().map(|(len, _)| len).sum();
    let mut best: BTreeMap<u64, (u64, u64)> = BTreeMap::new();
    let mut before = 0;
    for &(len, at) in &rest {
        // The share that the middle of the stretch falls into.
        let share = (before + len / 2) * n as u64 / total.max(1);
        before += len;
        let slot = best.entry(share).or_insert((len, at));
        if len > slot.0 {
            *slot = (len, at);
        }
    }
    let mut out: Vec<u64> = best.into_values().map(|(_, at)| at).collect();
    // One long stretch can fill several shares.
    rest.retain(|(_, at)| !out.contains(at));
    rest.sort_by_key(|(len, _)| Reverse(*len));
    out.extend(rest.into_iter().map(|(_, at)| at));
    out.truncate(n);
    out
}

/// Moments for the second look: at the voices the first frames left open, or
/// none. With several people in one voice, frames of the user talking are
/// added to tell which of the names is theirs.
pub(crate) fn second_look(
    segments: &[Segment],
    frames: &Frames<'_>,
    skip: &dyn Fn(&str) -> bool,
) -> Vec<Moment> {
    let stretches = naming::solo_stretches(segments, skip);
    let verdicts = naming::tally(frames.asked, frames.sightings);
    let mut open: Vec<(&str, usize)> = stretches
        .keys()
        .map(|id| (*id, frames.missing(id, verdicts.get(*id))))
        .filter(|(_, n)| *n > 0)
        .collect();
    // Names take few frames, so they go first; then whoever talks most.
    let talk = |id: &str| stretches[id].iter().map(|(len, _)| len).sum::<u64>();
    open.sort_by_key(|(id, n)| (*n, Reverse(talk(id))));

    let mut out: Vec<Moment> = Vec::new();
    let mut add = |id: &str, stretches: &[(u64, u64)], n: usize| {
        let new = frames.unseen(id, stretches);
        let n = n.min(SECOND_LOOK - out.len());
        out.extend(evenly(&new, n).into_iter().map(|at_ms| Moment {
            speaker: id.to_string(),
            at_ms,
        }));
    };
    let mixed = open.iter().any(|(_, n)| *n > FOR_A_NAME);
    let unseen = |me: &&str| !frames.asked.iter().any(|m| m.speaker == *me);
    if let Some(me) = frames.me.filter(|_| mixed).filter(unseen) {
        for (id, stretches) in naming::solo_stretches(segments, &|id| id != me) {
            add(id, &stretches, naming::OWN_FRAMES);
        }
    }
    for (id, n) in open {
        add(id, &stretches[id], n);
    }
    out.sort_by_key(|m| m.at_ms);
    out
}

/// Puts the frames together: who each voice is, which are several people, and
/// which stay as they are.
pub(crate) fn found(
    transcript: &Transcript,
    frames: &Frames<'_>,
    skip: &dyn Fn(&str) -> bool,
) -> Found {
    let mut out = Found::default();
    let stretches = naming::solo_stretches(&transcript.segments, skip);
    let verdicts = naming::tally(frames.asked, frames.sightings);
    let ids = transcript.speaker_ids();
    // What an earlier reading left of everyone else is several people's.
    let rest = ids.iter().any(|id| id != REMOTE && id.starts_with(REMOTE));
    // Merged speakers keep their ids, for when they are separated.
    let merged = transcript.segments.iter();
    let merged = merged.filter_map(|s| s.original_speaker.clone());
    let mut taken: BTreeSet<String> = ids.iter().cloned().chain(merged).collect();
    for id in ids {
        if skip(&id) || frames.me == Some(id.as_str()) {
            continue;
        }
        let people = frames.people(&id);
        let named: usize = people.iter().map(|p| p.frames).sum();
        let strangers = frames.strangers(&id, &people);
        let is_part = |p: &&Person| frames.is_part(&id, p, named);
        let parts: Vec<&Person> = people.iter().filter(is_part).collect();
        let verdict = if id == REMOTE {
            let one = !rest && parts.len() < 2;
            let name = frames.lone(&people).filter(|_| one);
            name.map(|name| Verdict {
                name: Some(name),
                is_self: false,
            })
        } else {
            verdicts.get(&id).cloned()
        };
        // Several people, or one next to somebody nobody can name.
        let several = match id.as_str() {
            REMOTE => verdict.is_none() && !parts.is_empty(),
            _ => {
                let user = verdict.as_ref().is_some_and(|v| v.is_self);
                // As many frames as for somebody who has a name.
                let strangers = strangers >= PART_FRAMES
                    && strangers * 100 >= (named + strangers) * PART_SHARE
                    && !parts.is_empty();
                !user && (parts.len() > 1 || strangers)
            }
        };
        if several && split(&id, &parts, transcript, frames, &mut taken, &mut out) {
            continue;
        }
        let all = stretches.get(id.as_str()).map_or(&[][..], |s| s);
        let enough = frames.of(&id).count() >= FEW || frames.unseen(&id, all).is_empty();
        let verdict = verdict.filter(|_| id == REMOTE || enough || people.len() < 2);
        let why = match verdict {
            Some(v) if !frames.in_the_room(&v) => {
                out.verdicts.insert(id, v);
                continue;
            }
            Some(_) => Why::Room,
            None if frames.of(&id).next().is_none() => Why::Short,
            None => Why::Unread,
        };
        out.unclear.push(Unclear {
            speaker: id,
            why,
            frames: Vec::new(),
        });
    }
    out
}

/// How far apart two neighboring frames may be and still speak for the lines
/// between them when they show the same person: as far as most neighbors do
/// (see [`AGREEING`]), or 0. A stranger next to one of the people is a change
/// of talker like any other; two strangers may be one person or not.
fn reach(marks: &[(u64, Mark)]) -> u64 {
    let person = |mark: &Mark| matches!(mark, Mark::Person(_));
    let mut pairs: Vec<(u64, bool)> = marks
        .windows(2)
        .filter(|w| w.iter().all(|(_, mark)| *mark != Mark::Nobody))
        .filter(|w| w.iter().any(|(_, mark)| person(mark)))
        .map(|w| (w[1].0 - w[0].0, w[0].1 == w[1].1))
        .collect();
    pairs.sort();
    let (mut agree, mut reach) = (0, 0);
    for (i, (gap, same)) in pairs.iter().enumerate() {
        agree += usize::from(*same);
        if i + 1 >= PAIRS && agree * 100 >= (i + 1) * AGREEING {
            reach = *gap;
        }
    }
    reach
}

/// When a line ends. A word whose end the provider left out would end before it
/// starts.
fn end_of(line: &Segment) -> u64 {
    line.end_ms.max(line.start_ms)
}

/// Who says a line, if the frames tell: whoever is marked in it, else in the
/// frames before and after it, or in one close by (see [`reach`]).
fn whose(line: &Segment, marks: &[(u64, Mark)], reach: u64) -> Option<usize> {
    let person = |mark: Mark| match mark {
        Mark::Person(who) => Some(who),
        Mark::Stranger | Mark::Nobody => None,
    };
    let end_ms = end_of(line);
    let first = marks.partition_point(|(at, _)| *at < line.start_ms);
    let after = marks.partition_point(|(at, _)| *at <= end_ms);
    if let [(_, mark), rest @ ..] = &marks[first..after] {
        let same = rest.iter().all(|(_, other)| other == mark);
        return person(*mark).filter(|_| same);
    }
    let before = first.checked_sub(1).map(|i| marks[i]);
    let next = marks.get(after).copied();
    if let (Some((a, x)), Some((b, y))) = (before, next)
        && x == y
        && b - a <= reach
    {
        return person(x);
    }
    let before = before.map(|(at, mark)| (line.start_ms - at, mark));
    let next = next.map(|(at, mark)| (at - end_ms, mark));
    let (distance, mark) = before.into_iter().chain(next).min_by_key(|(d, _)| *d)?;
    person(mark).filter(|_| distance * 4 <= reach)
}

/// Gives the lines of a voice to the people in it, as far as the frames tell
/// whose they are; the others stay with the voice. If none is left over,
/// whoever talks most keeps the voice's id. Everybody else gets one of their
/// own. Returns false when the frames tell nothing.
fn split(
    voice: &str,
    people: &[&Person],
    transcript: &Transcript,
    frames: &Frames<'_>,
    taken: &mut BTreeSet<String>,
    out: &mut Found,
) -> bool {
    let marks = frames.marks(voice, people);
    let reach = reach(&marks);
    let lines: Vec<&Segment> = transcript
        .segments
        .iter()
        .filter(|s| s.speaker.as_deref() == Some(voice))
        .collect();
    let talk = |s: &Segment| s.end_ms.saturating_sub(s.start_ms);
    let mut whose: Vec<Option<usize>> = lines.iter().map(|s| whose(s, &marks, reach)).collect();
    let all: u64 = lines.iter().map(|s| talk(s)).sum();
    let doubt = lines.iter().zip(&whose).filter(|(_, who)| who.is_none());
    let doubt: u64 = doubt.map(|(s, _)| talk(s)).sum();
    // One odd frame means nothing, two are somebody whose name can't be read.
    let others = marks.iter();
    let others = others.filter(|(_, mark)| matches!(mark, Mark::Stranger | Mark::Nobody));
    if doubt * 100 <= all * LEFTOVER && others.count() < PART_FRAMES {
        for (line, who) in lines
            .iter()
            .zip(&mut whose)
            .filter(|(_, who)| who.is_none())
        {
            let named = marks.iter().filter_map(|(at, mark)| match mark {
                Mark::Person(p) => Some((*at, *p)),
                Mark::Stranger | Mark::Nobody => None,
            });
            let distance =
                |at: u64| line.start_ms.saturating_sub(at) + at.saturating_sub(end_of(line));
            *who = named.min_by_key(|(at, _)| distance(*at)).map(|(_, p)| p);
        }
    }

    // Talk and lines of each person.
    let mut shares: Vec<(u64, Vec<u64>)> = vec![(0, Vec::new()); people.len()];
    for (line, who) in lines.iter().zip(&whose) {
        if let Some(who) = who {
            shares[*who].0 += talk(line);
            shares[*who].1.push(line.start_ms);
        }
    }
    let mut parts: Vec<(&Person, u64, Vec<u64>)> = people
        .iter()
        .zip(shares)
        .filter(|(_, (_, lines))| !lines.is_empty())
        .map(|(person, (talk, lines))| (*person, talk, lines))
        .collect();
    if parts.is_empty() {
        return false;
    }
    parts.sort_by_key(|(_, talk, _)| Reverse(*talk));
    let left_over = whose.iter().any(Option::is_none);
    if left_over {
        out.unclear.push(Unclear {
            speaker: voice.to_string(),
            why: Why::Unsure,
            frames: Vec::new(),
        });
    }
    for (n, (person, _, lines)) in parts.into_iter().enumerate() {
        let id = if n == 0 && !left_over {
            voice.to_string()
        } else {
            let id = (2..)
                .map(|k| format!("{voice}-{k}"))
                .find(|id| taken.insert(id.clone()))
                .expect("there is always a free number");
            out.splits.push(VoiceSplit {
                from: voice.to_string(),
                id: id.clone(),
                lines,
                rest: None,
            });
            id
        };
        let verdict = Verdict {
            name: Some(person.name.clone()),
            is_self: false,
        };
        out.verdicts.insert(id, verdict);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::attribution::ME;
    use crate::transcript::SCHEMA_VERSION;

    fn line(speaker: &str, start_s: u64, seconds: u64) -> Segment {
        Segment {
            start_ms: start_s * 1000,
            end_ms: (start_s + seconds) * 1000,
            speaker: Some(speaker.into()),
            original_speaker: None,
            text: "Words.".into(),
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

    fn sighting(speaker: &str, names: &[&str]) -> Sighting {
        Sighting {
            speaker: speaker.into(),
            names: names.iter().map(|n| n.to_string()).collect(),
            ..Sighting::default()
        }
    }

    fn moments(segments: &[Segment]) -> Vec<Moment> {
        segments
            .iter()
            .map(|s| Moment {
                speaker: s.speaker.clone().unwrap(),
                at_ms: (s.start_ms + s.end_ms) / 2,
            })
            .collect()
    }

    /// What frames come to when every line of `voices` has one: the voice,
    /// who is marked and the names in sight.
    fn read(voices: &[(&str, &str, &[&str])], user: &[&str]) -> Found {
        let lines = voices.iter().zip(0..).map(|(v, i)| line(v.0, i * 10, 8));
        let t = transcript(lines.collect());
        let asked = moments(&t.segments);
        let sightings: Vec<Sighting> = voices.iter().map(|v| sighting(v.1, v.2)).collect();
        let known = Known {
            me: Some(ME),
            user: user.iter().map(|n| name_key(n)).collect(),
            ..Known::default()
        };
        found(&t, &Frames::new(&asked, &sightings, &known), &|id| id == ME)
    }

    fn name_of(found: &Found, id: &str) -> Option<String> {
        found.verdicts.get(id).and_then(|v| v.name.clone())
    }

    /// The name all of everyone but the user gets from frames of theirs (who is
    /// marked, and all the names) and from frames of the user.
    fn lone(others: &[(&str, &[&str])], own: &[(&str, &[&str])], user: &[&str]) -> Option<String> {
        let theirs = others.iter().map(|(who, names)| (REMOTE, *who, *names));
        let all: Vec<_> = theirs
            .chain(own.iter().map(|(who, names)| (ME, *who, *names)))
            .collect();
        name_of(&read(&all, user), REMOTE)
    }

    #[test]
    fn a_line_that_ends_before_it_starts_is_a_moment() {
        // A provider gave a word of its own no end, so the line "ends" at 0.
        let mut lines: Vec<Segment> = (0..12).map(|i| line("s1", i * 10, 8)).collect();
        let asked = moments(&lines);
        let both = ["Anna", "Boris"];
        let sightings: Vec<Sighting> = (0..12).map(|i| sighting(both[i / 6], &both)).collect();
        lines.push(Segment {
            end_ms: 0,
            ..line("s1", 119, 0)
        });
        let t = transcript(lines);
        let known = Known::default();
        let found = found(&t, &Frames::new(&asked, &sightings, &known), &|_| false);
        // It goes with the lines next to it.
        assert_eq!(name_of(&found, "s1").as_deref(), Some("Anna"));
        assert_eq!(name_of(&found, "s1-2").as_deref(), Some("Boris"));
        assert_eq!(found.splits[0].lines.last(), Some(&119_000));
    }

    #[test]
    fn everyone_else_gets_one_name_only_when_they_are_one_person() {
        let both: &[&str] = &["Anna", "Georgy G."];
        // One on one; a frame that shows nobody talking says nothing.
        let call = [("Anna", both), ("", both), ("anna", both), ("Anna", both)];
        assert_eq!(lone(&call, &[], &["Georgy G."]).as_deref(), Some("Anna"));
        // The other name is the user's when it is marked while they talk,
        // known under another spelling or not at all.
        let own = [("Georgy G.", both); 3];
        assert_eq!(lone(&call, &own, &["Georgy"]).as_deref(), Some("Anna"));
        assert_eq!(lone(&call, &own, &[]).as_deref(), Some("Anna"));
        // Even if one of their frames marks Anna, who just spoke.
        let late = [("Georgy G.", both); 4];
        let late = [&late[..], &[("Anna", both)]].concat();
        assert_eq!(lone(&call, &late, &[]).as_deref(), Some("Anna"));
        // Nothing says so: it may be a second person who was never caught
        // talking, next to a user whose own tile is hidden.
        assert_eq!(lone(&call, &[], &[]), None);
        assert_eq!(lone(&call, &[], &["Gera"]), None);
        assert_eq!(lone(&call, &[("", both); 5], &["Gera"]), None);
        // The layout shows whoever spoke last while the user talks.
        let last = [("Anna", both); 5];
        assert_eq!(lone(&call, &last, &["Georgy G."]).as_deref(), Some("Anna"));
        assert_eq!(lone(&call, &last, &[]), None);
        // A second person is in sight, who may have said what no frame shows.
        // Here every line has a frame, and they are all hers.
        let three: &[&str] = &["Anna", "Boris"];
        let group = [("Anna", three); 8];
        let two = [("Boris", three); 2];
        assert_eq!(lone(&group, &two, &[]).as_deref(), Some("Anna"));
        let mixed = [&[("Boris", three); 3][..], &[("Anna", three)]].concat();
        assert_eq!(lone(&group, &mixed, &[]).as_deref(), Some("Anna"));
        // Enough frames settle it for the lines without one too.
        let long = [("Anna", three); SURE_FRAMES];
        assert_eq!(lone(&long, &[], &[]).as_deref(), Some("Anna"));
        // Nobody else in sight at all.
        let only: &[&str] = &["Anna"];
        let alone = [("Anna", only), ("Anna", only), ("Anna", only)];
        assert_eq!(lone(&alone, &[], &[]).as_deref(), Some("Anna"));

        // Too few frames to speak for the whole call.
        assert_eq!(lone(&call[..3], &own, &[]), None);
        // Somebody else is there and may have talked in between.
        let mut third = call;
        third[1] = ("", &["Anna", "Georgy G.", "Boris"]);
        assert_eq!(lone(&third, &own, &[]), None);
        // A name no other frame shows was misread: no second person, but not
        // sure enough either.
        third[1] = ("Boris", &["Anna", "Boris"]);
        assert_eq!(lone(&third, &own, &[]), None);
        // The frames show only the user's own tile.
        let mine: &[&str] = &["Georgy G."];
        let mine = [
            ("Georgy G.", mine),
            ("Georgy G.", mine),
            ("Georgy G.", mine),
        ];
        assert_eq!(lone(&mine, &[], &["Georgy G."]), None);
    }

    #[test]
    fn one_person_gets_her_lines_next_to_somebody_nobody_can_name() {
        let sight: &[&str] = &["Anna", "Georgy"];
        let say = |who: &'static str, n: usize| vec![(REMOTE, who, sight); n];
        let named = |call: &[Vec<(&str, &str, &[&str])>]| {
            let found = read(&call.concat(), &["Georgy"]);
            let hers = found.splits.iter().map(|s| s.lines.len()).sum::<usize>();
            (name_of(&found, REMOTE), name_of(&found, "remote-2"), hers)
        };
        let anna = Some("Anna".to_string());
        // Somebody on the phone has no tile to mark.
        let phone = named(&[say("Anna", 12), say("", 13)]);
        assert_eq!(phone, (None, anna.clone(), 12));
        // Two frames whose mark the model didn't see are not a person, more
        // may be.
        let two = [say("Anna", 3), say("", 1), say("Anna", 3), say("", 1)];
        assert_eq!(named(&two), (anna.clone(), None, 0));
        let four = [say("Anna", 4), say("", 2), say("Anna", 4), say("", 2)];
        assert_eq!(named(&four), (None, anna.clone(), 8));
        // A shared screen that hides the tiles says nothing either way.
        let slides: Vec<(&str, &str, &[&str])> = vec![(REMOTE, "", &[]); 8];
        let shared = named(&[say("Anna", 3), slides]);
        assert_eq!(shared, (anna.clone(), None, 0));
        // Somebody else with the user's name is not Anna either.
        let namesake = named(&[say("Anna", 4), say("Georgy", 4), say("Anna", 4)]);
        assert_eq!(namesake, (None, anna, 8));
        // What an earlier reading left of them is several people's, though
        // these frames show one.
        let parts = vec![("remote-2", "Boris", sight); 3];
        let left = [say("Anna", 4), say("", 1), parts].concat();
        assert_eq!(name_of(&read(&left, &["Georgy"]), REMOTE), None);
    }

    #[test]
    fn everyone_else_is_split_into_the_people_the_frames_show() {
        let all: &[&str] = &["Anna", "Boris", "Clara", "Georgy G."];
        let say = |who: &'static str, n: usize| vec![(REMOTE, who, all); n];
        let frames = [
            vec![(ME, "Georgy G.", all); 2],
            say("Anna", 3),
            say("Boris", 2),
            say("", 1),
            // The user asked something, and their mark is still there.
            say("Georgy G.", 1),
            say("Boris", 1),
            say("Anna", 2),
            // Somebody who says one thing.
            say("Clara", 1),
            // Misread: nobody is called so anywhere else.
            vec![(REMOTE, "Anya", &["Anya", "Boris"])],
            say("Anna", 1),
        ]
        .concat();
        let found = read(&frames, &[]);
        assert_eq!(name_of(&found, "remote-2").as_deref(), Some("Anna"));
        assert_eq!(name_of(&found, "remote-3").as_deref(), Some("Boris"));
        assert_eq!(name_of(&found, "remote-4").as_deref(), Some("Clara"));
        let lines: Vec<&[u64]> = found.splits.iter().map(|s| &s.lines[..]).collect();
        let anna = [20_000, 30_000, 40_000, 100_000, 110_000, 140_000];
        assert_eq!(
            lines,
            [&anna[..], &[50_000, 60_000, 90_000][..], &[120_000][..]]
        );
        // Lines whose frames show nobody, or somebody who can't be, are nobody's.
        assert_eq!(name_of(&found, REMOTE), None);
        assert_eq!(found.unclear[0].speaker, REMOTE);
        assert_eq!(found.unclear[0].why, Why::Unsure);
    }

    /// Who gets the lines of one voice, as a letter per line ("." for nobody):
    /// `who` talks in each line of 8 s, every ten seconds, and the lines
    /// marked in `framed` have a frame.
    fn lines_of(who: &str, framed: impl Fn(usize) -> bool) -> String {
        let name = |c: char| match c {
            'A' => "Anna",
            'B' => "Boris",
            'C' => "Clara",
            _ => "",
        };
        let t = transcript(
            (0..who.len() as u64)
                .map(|i| line("s2", i * 10, 8))
                .collect(),
        );
        let framed: Vec<usize> = (0..who.len()).filter(|i| framed(*i)).collect();
        let all = moments(&t.segments);
        let asked: Vec<Moment> = framed.iter().map(|i| all[*i].clone()).collect();
        let marked = framed.iter().map(|i| name(who.as_bytes()[*i] as char));
        let sight = &["Anna", "Boris", "Clara"];
        let seen: Vec<Sighting> = marked
            .map(|n| Sighting {
                cut: if n.is_empty() {
                    "Vinc…".into()
                } else {
                    String::new()
                },
                ..sighting(n, sight)
            })
            .collect();
        let found = found(&t, &Frames::new(&asked, &seen, &Known::default()), &|_| {
            false
        });
        let lines = t.segments.iter().map(|s| {
            let part = found.splits.iter().find(|p| p.lines.contains(&s.start_ms));
            let name = name_of(&found, part.map_or("s2", |p| &p.id));
            name.map_or('.', |n| n.chars().next().unwrap())
        });
        lines.collect()
    }

    #[test]
    fn in_an_interview_a_frame_speaks_for_the_lines_around_it() {
        //                          frames: |   |   |   |   |   |   |   |   |   |
        let who = "AAAAAAAAAAAAAAAAAAAAAABBBBBBBBBBBBBBBBBBAAAAAAAAAAAAAAAAAAAA";
        let got = lines_of(who, |i| i % 4 == 0);
        let wrong = who.chars().zip(got.chars()).filter(|(a, b)| a != b);
        // Where one hands over to the other, between two frames.
        assert!(wrong.count() <= 3, "{got}");
        assert!(!got.contains('.'), "{got}");
    }

    #[test]
    fn in_a_lively_meeting_only_lines_with_a_frame_get_a_name() {
        let who = "ABCBACBABCACBABCBACBCABACBABCACBACBABCBACBACBABCACBABCABCBACB";
        let got = lines_of(who, |i| i % 4 == 0);
        for (i, (right, got)) in who.chars().zip(got.chars()).enumerate() {
            assert_eq!(got, if i % 4 == 0 { right } else { '.' }, "line {i}");
        }
    }

    #[test]
    fn somebody_whose_name_cant_be_read_keeps_their_lines_to_themselves() {
        // "?": a name that is always cut.
        let who = "AAAAAAAAAAAAAAAA??????AAAAABBBBBBBBBBB";
        let got = lines_of(who, |i| i % 2 == 0);
        assert_eq!(&got[16..22], "......", "{got}");
        let mut lines = who.chars().zip(got.chars());
        assert!(lines.all(|(a, b)| a == b || b == '.'), "{got}");
        // One odd frame is nobody.
        let got = lines_of("AAAAAAAAAAAAAAAA?AAAAAAAAABBBBBBBBBBBB", |i| i % 2 == 0);
        assert!(!got.contains('.'), "{got}");
    }

    /// Anna talks for 20 lines, Boris for 10 and Anna again for 10, and the
    /// transcript takes all of it for one voice.
    fn glued() -> (Vec<Segment>, impl Fn(u64) -> &'static str) {
        let lines = (0..40).map(|i| line("s2", i * 10, 8)).collect();
        (lines, |at: u64| match at / 100_000 {
            2 => "Boris",
            _ => "Anna",
        })
    }

    #[test]
    fn a_voice_that_is_two_people_gets_one_more_look_and_is_split() {
        let (segments, who) = glued();
        let none = |_: &str| false;
        let sight: &[&str] = &["Anna", "Boris"];
        let mut asked = naming::pick_moments(&segments, &none, 24);
        let read = |asked: &[Moment]| -> Vec<Sighting> {
            let all = asked.iter().map(|m| sighting(who(m.at_ms), sight));
            all.collect()
        };
        let mut seen = read(&asked);
        // Five minutes of talk.
        assert_eq!(asked.len(), 5);
        let more = second_look(
            &segments,
            &Frames::new(&asked, &seen, &Known::default()),
            &none,
        );
        // Other moments, all over the voice's talk.
        assert_eq!(more.len(), FOR_A_SPLIT);
        assert!(more.iter().all(|m| !asked.contains(m)));
        assert!(more.windows(2).all(|w| w[0].at_ms < w[1].at_ms));
        assert!(more[0].at_ms < 50_000 && more.last().unwrap().at_ms > 350_000);

        // Without them the frames are too few to say whose each line is, and
        // one name for all of it would be wrong.
        let t = transcript(segments);
        let few = found(&t, &Frames::new(&asked, &seen, &Known::default()), &none);
        assert!(few.splits.is_empty() && few.verdicts.is_empty());
        assert_eq!(few.unclear[0].why, Why::Unread);

        seen.extend(read(&more));
        asked.extend(more);
        let all = found(&t, &Frames::new(&asked, &seen, &Known::default()), &none);
        assert_eq!(name_of(&all, "s2").as_deref(), Some("Anna"));
        assert_eq!(name_of(&all, "s2-2").as_deref(), Some("Boris"));
        let lines = &all.splits[0].lines;
        assert!(lines.len().abs_diff(10) <= 2, "{lines:?}");
        let right = lines.iter().filter(|at| who(**at) == "Boris").count();
        assert!(right >= 9, "{lines:?}");
    }

    #[test]
    fn one_late_mark_does_not_split_a_voice() {
        let all: &[&str] = &["Anna", "Boris"];
        let mut frames = vec![("s2", "Anna", all); 12];
        frames[4].1 = "Boris";
        let found = read(&frames, &[]);
        assert!(found.splits.is_empty());
        assert_eq!(name_of(&found, "s2").as_deref(), Some("Anna"));
        // Two marks of twelve are somebody who talks.
        frames[5].1 = "Boris";
        assert_eq!(read(&frames, &[]).splits[0].lines, [40_000, 50_000]);
    }

    #[test]
    fn the_second_look_is_for_open_voices_only_and_has_a_ceiling() {
        // Eight voices, each with plenty of lines.
        let ids = ["s1", "s2", "s3", "s4", "s5", "s6", "s7", "s8"];
        let segments: Vec<Segment> = (0..400)
            .map(|i| line(ids[i as usize % 8], i * 10, 8))
            .collect();
        let none = |_: &str| false;
        let asked = naming::pick_moments(&segments, &none, 24);
        let look = |who: &dyn Fn(&str, usize) -> &'static str| {
            let seen: Vec<Sighting> = asked
                .iter()
                .enumerate()
                .map(|(i, m)| sighting(who(&m.speaker, i), &["Anna", "Boris"]))
                .collect();
            second_look(
                &segments,
                &Frames::new(&asked, &seen, &Known::default()),
                &none,
            )
        };
        assert!(look(&|_, _| "Anna").is_empty(), "nothing is open");
        let blind = look(&|id, _| if id == "s3" { "" } else { "Anna" });
        assert_eq!(blind.len(), FOR_A_NAME);
        assert!(blind.iter().all(|m| m.speaker == "s3"));
        // Everything is open: whoever only needs a name goes first.
        let half = asked.len() / 2;
        let open = look(&|id, i| match id {
            "s1" | "s2" | "s3" | "s4" if i < half => "Anna",
            "s1" | "s2" | "s3" | "s4" => "Boris",
            _ => "",
        });
        assert_eq!(open.len(), SECOND_LOOK);
        for id in ["s5", "s6", "s7", "s8"] {
            let n = open.iter().filter(|m| m.speaker == id).count();
            assert_eq!(n, FOR_A_NAME, "{id}");
        }
    }

    #[test]
    fn the_second_look_learns_the_name_on_the_users_tile() {
        // The voice's frames show Anna, Boris and the user.
        let (mut segments, who) = glued();
        segments.extend((50..60).map(|i| line("s1", i * 10, 8)));
        let skip = |id: &str| id == "s1";
        let asked = naming::pick_moments(&segments, &skip, 24);
        let read = |m: &Moment| sighting(who(m.at_ms), &[]);
        let seen: Vec<Sighting> = asked.iter().map(read).collect();
        let known = Known {
            me: Some("s1"),
            ..Known::default()
        };
        let frames = Frames::new(&asked, &seen, &known);
        let more = second_look(&segments, &frames, &skip);
        let own = more.iter().filter(|m| m.speaker == "s1").count();
        assert_eq!(own, naming::OWN_FRAMES);
        assert_eq!(more.len(), own + FOR_A_SPLIT);
    }

    #[test]
    fn voices_that_stay_say_why() {
        let t = transcript(vec![
            line("s1", 0, 8),
            line("s2", 10, 8),
            line("s3", 20, 8),
            line("s4", 30, 8),
            line("s5", 40, 1),
        ]);
        let asked = moments(&t.segments[..4]);
        let sight: &[&str] = &["Anna", "Georgy G."];
        let mut seen: Vec<Sighting> = ["Georgy G.", "Anna", "", "Georgy G."]
            .iter()
            .map(|who| sighting(who, sight))
            .collect();
        let known = Known {
            me: Some("s1"),
            user: vec![name_key("Georgy G.")],
            ..Known::default()
        };
        let skip = |id: &str| id == "s1";
        let why = |seen: &[Sighting]| -> Vec<(String, Why)> {
            let frames = Frames::new(&asked, seen, &known);
            let found = found(&t, &frames, &skip);
            assert_eq!(name_of(&found, "s2").as_deref(), Some("Anna"));
            let stay = found.unclear.into_iter();
            stay.map(|u| (u.speaker, u.why)).collect()
        };
        let expected = [
            ("s3".to_string(), Why::Unread),
            // The user's own tile is marked: somebody next to them.
            ("s4".to_string(), Why::Room),
            ("s5".to_string(), Why::Short),
        ];
        assert_eq!(why(&seen), expected);
        // The tile may say "You" instead of the name.
        seen[3] = Sighting {
            is_self: true,
            ..Sighting::default()
        };
        assert_eq!(why(&seen), expected);
    }

    #[test]
    fn moments_are_all_over_the_talk() {
        // One long stretch, then short ones.
        let stretches = [(60_000, 30_000), (3_000, 70_000), (4_000, 80_000)];
        assert_eq!(evenly(&stretches, 2), [30_000, 80_000]);
        assert_eq!(evenly(&stretches, 3).len(), 3);
        assert_eq!(evenly(&stretches, 9).len(), 3);
        assert!(evenly(&stretches, 0).is_empty() && evenly(&[], 3).is_empty());
    }
}
