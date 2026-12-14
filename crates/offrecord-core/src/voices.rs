//! Who each voice of a transcript is, from the frames taken while it talks.
//!
//! A few frames settle most voices. Some they leave open: nobody could be
//! read in them, or they show different people, because the transcript put
//! two people under one speaker (some diarizers do, and a model that doesn't
//! tell voices apart puts everyone but the user under [`REMOTE`]). Those get
//! one second look at other moments, never a third, so the cost has a ceiling.
//!
//! A voice that is several people is split: each line goes to whoever is
//! marked in the frame nearest to it. People talk in runs, a question and the
//! answers to it, so a frame speaks for the lines around it.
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
/// With fewer frames a voice whose frames show different people is neither
/// split nor given the name most of them show, unless every stretch of its
/// talk has one.
const FEW_FOR_A_SPLIT: usize = 8;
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

/// The frames read so far, and what is known about the user.
pub(crate) struct Frames<'a> {
    asked: &'a [Moment],
    sightings: &'a [Sighting],
    /// The user's voice.
    me: Option<&'a str>,
    /// The user's names, as compared.
    user: Vec<String>,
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
    /// `known` are the user's names from elsewhere; the ones the frames show
    /// for them are added.
    pub fn new(
        asked: &'a [Moment],
        sightings: &'a [Sighting],
        me: Option<&'a str>,
        known: &[String],
    ) -> Self {
        let mut frames = Self {
            asked,
            sightings,
            me,
            user: known.to_vec(),
        };
        // A tile labeled "You" may show the name as well.
        let labeled = sightings.iter().filter(|s| s.is_self);
        let shown: Vec<String> = labeled
            .map(|s| name_key(&s.speaker))
            .filter(|key| !key.is_empty())
            .chain(frames.own_tile())
            .filter(|key| frames.is_rare(key))
            .collect();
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
        // Any line may be anybody's here, except for somebody who looks like
        // the user: a mark of theirs was still there.
        if let Some((key, times, others)) = self.own_marks()
            && key == person.key
            && times > others.max(1)
            && self.is_rare(&key)
        {
            return false;
        }
        // A name that no other frame shows was misread.
        let reads = |s: &&Sighting| s.names.iter().any(|n| name_key(n) == person.key);
        self.sightings.iter().filter(reads).count() > 1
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
        (first.frames >= enough).then(|| first.name.clone())
    }

    /// How many more frames a voice needs: none when the ones there are agree
    /// on who it is.
    fn missing(&self, voice: &str, verdict: Option<&Verdict>) -> usize {
        if verdict.is_some_and(|v| v.is_self || self.in_the_room(v)) {
            return 0;
        }
        let people = self.people(voice);
        match people.len() {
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
    // Merged speakers keep their ids, for when they are separated.
    let merged = transcript.segments.iter();
    let merged = merged.filter_map(|s| s.original_speaker.clone());
    let mut taken: BTreeSet<String> = ids.iter().cloned().chain(merged).collect();
    for id in ids {
        if skip(&id) || frames.me == Some(id.as_str()) {
            continue;
        }
        let verdict = verdicts.get(&id).cloned();
        let user = verdict.as_ref().is_some_and(|v| v.is_self);
        let people = frames.people(&id);
        let named = people.iter().map(|p| p.frames).sum();
        let is_part = |p: &&Person| frames.is_part(&id, p, named);
        let parts: Vec<&Person> = people.iter().filter(is_part).collect();
        let few = if id == REMOTE {
            SURE_FRAMES
        } else {
            FEW_FOR_A_SPLIT
        };
        let all = stretches.get(id.as_str()).map_or(&[][..], |s| s);
        let enough = frames.of(&id).count() >= few || frames.unseen(&id, all).is_empty();
        if enough && !user && parts.len() > 1 {
            split(&id, &parts, transcript, frames, &mut taken, &mut out);
            continue;
        }
        let verdict = if id == REMOTE {
            frames.lone(&people).map(|name| Verdict {
                name: Some(name),
                is_self: false,
            })
        } else {
            verdict.filter(|_| enough || people.len() < 2)
        };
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

/// Gives each line of a voice to the person marked in the frame nearest to
/// it. Whoever then talks most keeps the voice's id, the others get ids of
/// their own.
fn split(
    voice: &str,
    people: &[&Person],
    transcript: &Transcript,
    frames: &Frames<'_>,
    taken: &mut BTreeSet<String>,
    out: &mut Found,
) {
    let pairs = frames.asked.iter().zip(frames.sightings);
    let marked: Vec<(u64, usize)> = pairs
        .filter(|(m, s)| m.speaker == voice && !s.is_self)
        .filter_map(|(m, s)| {
            let key = name_key(&s.speaker);
            let who = people.iter().position(|p| p.key == key)?;
            Some((m.at_ms, who))
        })
        .collect();
    // Talk and lines of each person.
    let mut shares: Vec<(u64, Vec<u64>)> = vec![(0, Vec::new()); people.len()];
    for s in &transcript.segments {
        if s.speaker.as_deref() != Some(voice) {
            continue;
        }
        let distance = |at: u64| s.start_ms.saturating_sub(at) + at.saturating_sub(s.end_ms);
        if let Some((_, who)) = marked.iter().min_by_key(|(at, _)| distance(*at)) {
            shares[*who].0 += s.end_ms.saturating_sub(s.start_ms);
            shares[*who].1.push(s.start_ms);
        }
    }
    let mut parts: Vec<(&Person, u64, Vec<u64>)> = people
        .iter()
        .zip(shares)
        .filter(|(_, (_, lines))| !lines.is_empty())
        .map(|(person, (talk, lines))| (*person, talk, lines))
        .collect();
    parts.sort_by_key(|(_, talk, _)| Reverse(*talk));
    for (n, (person, _, lines)) in parts.into_iter().enumerate() {
        let id = if n == 0 {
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
            });
            id
        };
        let verdict = Verdict {
            name: Some(person.name.clone()),
            is_self: false,
        };
        out.verdicts.insert(id, verdict);
    }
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
            is_self: false,
            names: names.iter().map(|n| n.to_string()).collect(),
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
        let user: Vec<String> = user.iter().map(|n| name_key(n)).collect();
        let frames = Frames::new(&asked, &sightings, Some(ME), &user);
        found(&t, &frames, &|id| id == ME)
    }

    fn name_of(found: &Found, id: &str) -> Option<String> {
        found.verdicts.get(id).and_then(|v| v.name.clone())
    }

    /// The name everyone but the user gets from frames of theirs (who is
    /// marked, and all the names) and from frames of the user.
    fn lone(others: &[(&str, &[&str])], own: &[(&str, &[&str])], user: &[&str]) -> Option<String> {
        let theirs = others.iter().map(|(who, names)| (REMOTE, *who, *names));
        let all: Vec<_> = theirs
            .chain(own.iter().map(|(who, names)| (ME, *who, *names)))
            .collect();
        let found = read(&all, user);
        assert!(found.splits.is_empty(), "{found:?}");
        name_of(&found, REMOTE)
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
        // A second person's mark lingers into the user's lines: too few to
        // take them for the user, or not in all of them.
        let three: &[&str] = &["Anna", "Boris"];
        let group = [("Anna", three); 8];
        assert_eq!(lone(&group, &[("Boris", three); 2], &[]), None);
        let mixed = [
            ("Boris", three),
            ("Boris", three),
            ("Boris", three),
            ("Anna", three),
        ];
        assert_eq!(lone(&group, &mixed, &[]), None);
        // Enough frames settle it all the same: Boris only listens.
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
        assert_eq!(name_of(&found, REMOTE).as_deref(), Some("Anna"));
        assert_eq!(name_of(&found, "remote-2").as_deref(), Some("Boris"));
        assert_eq!(name_of(&found, "remote-3").as_deref(), Some("Clara"));
        assert_eq!(found.verdicts.len(), 3);
        // A line whose frame shows nobody goes with the one next to it.
        let lines: Vec<&[u64]> = found.splits.iter().map(|s| &s.lines[..]).collect();
        assert_eq!(
            lines,
            [
                &[50_000, 60_000, 70_000, 80_000, 90_000][..],
                &[120_000, 130_000][..]
            ]
        );
        assert!(found.unclear.is_empty());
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
        let mut asked = naming::pick_moments(&segments, &none);
        let read = |asked: &[Moment]| -> Vec<Sighting> {
            let all = asked.iter().map(|m| sighting(who(m.at_ms), sight));
            all.collect()
        };
        let mut seen = read(&asked);
        assert_eq!(asked.len(), 3);
        let more = second_look(&segments, &Frames::new(&asked, &seen, None, &[]), &none);
        // Other moments, all over the voice's talk.
        assert_eq!(more.len(), FOR_A_SPLIT);
        assert!(more.iter().all(|m| !asked.contains(m)));
        assert!(more.windows(2).all(|w| w[0].at_ms < w[1].at_ms));
        assert!(more[0].at_ms < 50_000 && more.last().unwrap().at_ms > 350_000);

        // Without them the frames are too few to say whose each line is, and
        // one name for all of it would be wrong.
        let t = transcript(segments);
        let few = found(&t, &Frames::new(&asked, &seen, None, &[]), &none);
        assert!(few.splits.is_empty() && few.verdicts.is_empty());
        assert_eq!(few.unclear[0].why, Why::Unread);

        seen.extend(read(&more));
        asked.extend(more);
        let all = found(&t, &Frames::new(&asked, &seen, None, &[]), &none);
        assert_eq!(name_of(&all, "s2").as_deref(), Some("Anna"));
        assert_eq!(name_of(&all, "s2-2").as_deref(), Some("Boris"));
        let lines = &all.splits[0].lines;
        assert!(lines.len().abs_diff(10) <= 2, "{lines:?}");
        let right = lines.iter().filter(|at| who(**at) == "Boris").count();
        assert!(right >= 9, "{lines:?}");
    }

    #[test]
    fn a_whole_side_is_not_split_on_a_few_frames() {
        // Three people in turns, and the second look failed.
        let who = ["Anna", "Boris", "Clara"];
        let t = transcript((0..60).map(|i| line(REMOTE, i * 10, 8)).collect());
        let asked = moments(&t.segments);
        let marked = |of: &[Moment]| -> Vec<Sighting> {
            let at = |m: &Moment| who[(m.at_ms / 50_000) as usize % 3];
            of.iter().map(|m| sighting(at(m), &who)).collect()
        };
        let frames = |n: usize| {
            let of: Vec<Moment> = asked.iter().step_by(60 / n).cloned().collect();
            let seen = marked(&of);
            found(&t, &Frames::new(&of, &seen, None, &[]), &|_| false)
        };
        let few = frames(12);
        assert!(few.splits.is_empty() && few.verdicts.is_empty());
        assert_eq!(few.unclear[0].why, Why::Unread);
        assert_eq!(frames(30).splits.len(), 2);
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
        let asked = naming::pick_moments(&segments, &none);
        let look = |who: &dyn Fn(&str, usize) -> &'static str| {
            let seen: Vec<Sighting> = asked
                .iter()
                .enumerate()
                .map(|(i, m)| sighting(who(&m.speaker, i), &["Anna", "Boris"]))
                .collect();
            second_look(&segments, &Frames::new(&asked, &seen, None, &[]), &none)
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
        let asked = naming::pick_moments(&segments, &skip);
        let read = |m: &Moment| sighting(who(m.at_ms), &[]);
        let seen: Vec<Sighting> = asked.iter().map(read).collect();
        let frames = Frames::new(&asked, &seen, Some("s1"), &[]);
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
        let user = [name_key("Georgy G.")];
        let skip = |id: &str| id == "s1";
        let why = |seen: &[Sighting]| -> Vec<(String, Why)> {
            let frames = Frames::new(&asked, seen, Some("s1"), &user);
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
