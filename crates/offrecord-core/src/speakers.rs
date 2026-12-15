//! Making two speakers one person, and separating them again.
//!
//! A transcript can split one person in two: diarizers number speakers per
//! request, and a long recording is sent in parts, so someone silent where
//! two parts meet comes back under a new id (see [`crate::stitch`]). The user
//! merges them by hand, or [`crate::naming`] does when the video shows the
//! same person talking under both ids. Either way the merge is recorded in
//! `meeting.json` (`merges`) and the moved lines keep their first speaker
//! (`Segment::original_speaker`), so a wrong merge can be undone without
//! transcribing again.

use std::collections::{BTreeMap, BTreeSet};

use crate::attribution::{ME, REMOTE};
use crate::meeting::{ChosenBy, Meeting, Participant, Speaker, SpeakerMerge, VoiceSplit};
use crate::naming::typed_by_user;
use crate::time::Timestamp;
use crate::transcript::{Segment, Transcript};

/// Gives the lines of `from` (`None`: lines without a speaker) to `into`,
/// who keeps their name. Returns how many lines moved. Lines without a
/// speaker cannot be separated again; a merge of a speaker can.
pub fn merge(
    meeting: &mut Meeting,
    transcript: &mut Transcript,
    from: Option<&str>,
    into: &str,
    by: ChosenBy,
) -> usize {
    let moved = transcript.merge_speaker(from, into);
    let Some(from) = from.filter(|_| moved > 0) else {
        return moved;
    };
    // The user changed their mind about a pair they separated.
    meeting.kept_apart.retain(|pair| !is_pair(pair, from, into));
    let gone = meeting.speakers.remove(from);
    if let Some(gone) = &gone {
        let kept = meeting
            .speakers
            .entry(into.to_string())
            .or_insert_with(|| gone.clone());
        kept.is_me |= gone.is_me;
    }
    meeting.merges.push(SpeakerMerge {
        from: from.to_string(),
        into: into.to_string(),
        speaker: gone,
        by,
        at: Timestamp::now(),
    });
    moved
}

/// Gives the lines of a voice that are another person's a speaker of their
/// own, called like the voice until somebody names it. Returns how many lines
/// moved. Merging the two undoes it. Lines that a merge had brought to the voice
/// forget where they came from: separating that speaker, or this one, would
/// otherwise take them back from the person they are now known to be.
pub fn split(meeting: &mut Meeting, transcript: &mut Transcript, split: &VoiceSplit) -> usize {
    let moved = transcript.split_speaker(&split.from, &split.lines, &split.id);
    if moved > 0
        && let Some(mut voice) = meeting.speakers.get(&split.from).cloned()
    {
        if let Some(name) = &split.rest
            && voice.named_by == Some(ChosenBy::Video)
        {
            voice = Speaker::new(name, voice.is_me);
            meeting.speakers.insert(split.from.clone(), voice.clone());
        }
        // Its other lines may have gone elsewhere since the frames were read.
        if !voice.is_me && !transcript.speaker_ids().contains(&split.from) {
            meeting.speakers.remove(&split.from);
        }
        let part = Speaker {
            is_me: false,
            ..voice
        };
        meeting.speakers.entry(split.id.clone()).or_insert(part);
    }
    moved
}

/// Undoes the merge of `from`: its lines, and those of speakers merged into
/// it before, go back to it, with its own name. Returns false when `from`
/// was not merged.
pub fn separate(meeting: &mut Meeting, transcript: &mut Transcript, from: &str) -> bool {
    let Some(i) = meeting.merges.iter().position(|m| m.from == from) else {
        return false;
    };
    let undone = meeting.merges.remove(i);
    if !meeting
        .kept_apart
        .iter()
        .any(|pair| is_pair(pair, from, &undone.into))
    {
        meeting
            .kept_apart
            .push([from.to_string(), undone.into.clone()]);
    }
    // `from` with everyone merged into it, directly or not.
    let mut ids: BTreeSet<&str> = BTreeSet::from([from]);
    loop {
        let more: Vec<&str> = meeting
            .merges
            .iter()
            .filter(|m| ids.contains(m.into.as_str()) && !ids.contains(m.from.as_str()))
            .map(|m| m.from.as_str())
            .collect();
        if more.is_empty() {
            break;
        }
        ids.extend(more);
    }
    let ids: Vec<&str> = ids.into_iter().collect();
    transcript.separate_speaker(&ids, from);

    if let Some(speaker) = undone.speaker {
        if speaker.is_me {
            // Whoever holds the lines now became "me" with them.
            let holder = holder(meeting, &undone.into);
            if let Some(h) = meeting.speakers.get_mut(&holder) {
                h.is_me = false;
            }
        }
        meeting.speakers.insert(from.to_string(), speaker);
    }
    true
}

/// A new transcript of the same recording numbers speakers its own way, so a
/// name the user typed can't stay with its id: it goes to the new speaker
/// who talks at the same moments as the old one did. Each typed name goes to
/// the new speaker that shares the most talk time with its old speaker, if
/// that is at least half of the new speaker's own talk time; each name and
/// each new speaker once. Returns the names by new speaker id (marked as
/// typed by the user, `is_me` left to attribution, whose `new_speakers` say
/// who that is). Automatic names and names read from the video are not
/// carried: they start over.
///
/// A model that doesn't tell voices apart puts everyone but the user under
/// [`REMOTE`]. That speaker takes a name only when nearly all of that talk
/// was this one person's before (half a group is not "Anna"), and gives its
/// own only to somebody who has nearly all of it now ("The client" is not
/// one of three people).
pub fn carry_typed_names(
    old: &[Segment],
    old_speakers: &BTreeMap<String, Speaker>,
    participants: &[Participant],
    new: &[Segment],
    new_speakers: &BTreeMap<String, Speaker>,
) -> BTreeMap<String, Speaker> {
    let typed: BTreeMap<&str, &Speaker> = old_speakers
        .iter()
        .filter(|(_, s)| typed_by_user(s, participants))
        .map(|(id, s)| (id.as_str(), s))
        .collect();
    if typed.is_empty() {
        return BTreeMap::new();
    }
    let mut talk: BTreeMap<&str, u64> = BTreeMap::new();
    let mut shared: BTreeMap<(&str, &str), u64> = BTreeMap::new();
    // Talk of the mixed speaker, in the new transcript or the old, that is
    // anybody's but the user's in the other one.
    let (mut mixed_new, mut mixed_old) = (0, 0);
    let is_user = |speakers: &BTreeMap<String, Speaker>, id: &str| {
        id == ME || speakers.get(id).is_some_and(|s| s.is_me)
    };
    for n in new {
        let Some(nid) = n.speaker.as_deref() else {
            continue;
        };
        *talk.entry(nid).or_insert(0) += n.end_ms.saturating_sub(n.start_ms);
        for o in old {
            let Some(oid) = o.speaker.as_deref() else {
                continue;
            };
            let both = n
                .end_ms
                .min(o.end_ms)
                .saturating_sub(n.start_ms.max(o.start_ms));
            if nid == REMOTE && !is_user(old_speakers, oid) {
                mixed_new += both;
            }
            if oid == REMOTE && !is_user(new_speakers, nid) {
                mixed_old += both;
            }
            if !typed.contains_key(oid) {
                continue;
            }
            if both > 0 {
                *shared.entry((nid, oid)).or_insert(0) += both;
            }
        }
    }
    let mut pairs: Vec<((&str, &str), u64)> = shared.into_iter().collect();
    pairs.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let mut out: BTreeMap<String, Speaker> = BTreeMap::new();
    let mut used: BTreeSet<&str> = BTreeSet::new();
    for ((nid, oid), ms) in pairs {
        if out.contains_key(nid) || used.contains(oid) || ms * 2 < talk[nid] {
            continue;
        }
        let nearly_all = |of: u64| ms * 10 >= of * 9;
        if nid == REMOTE && !nearly_all(mixed_new) || oid == REMOTE && !nearly_all(mixed_old) {
            continue;
        }
        used.insert(oid);
        out.insert(
            nid.to_string(),
            Speaker {
                name: typed[oid].name.clone(),
                is_me: false,
                named_by: Some(ChosenBy::User),
            },
        );
    }
    out
}

/// Whether `pair` is `a` and `b`, in either order.
pub fn is_pair(pair: &[String; 2], a: &str, b: &str) -> bool {
    (pair[0] == a && pair[1] == b) || (pair[0] == b && pair[1] == a)
}

/// The speaker whose lines `id`'s are now: `id`, or whoever it was merged
/// into, followed to the end.
pub(crate) fn holder(meeting: &Meeting, id: &str) -> String {
    let mut id = id.to_string();
    // Merges never form a cycle (a merged id has no lines left to give),
    // but stop after as many steps as there are merges all the same.
    for _ in 0..=meeting.merges.len() {
        match meeting.merges.iter().find(|m| m.from == id) {
            Some(m) => id = m.into.clone(),
            None => break,
        }
    }
    id
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meeting::{Source, Speaker};
    use crate::transcript::{SCHEMA_VERSION, Segment};

    fn transcript(speakers: &[&str]) -> Transcript {
        Transcript {
            schema_version: SCHEMA_VERSION,
            language: None,
            provider: "test".into(),
            model: "m".into(),
            segments: speakers
                .iter()
                .enumerate()
                .map(|(i, s)| Segment {
                    start_ms: i as u64 * 1000,
                    end_ms: i as u64 * 1000 + 900,
                    speaker: Some(s.to_string()),
                    original_speaker: None,
                    text: format!("{s} {i}"),
                    words: vec![],
                })
                .collect(),
        }
    }

    fn who(t: &Transcript) -> Vec<&str> {
        t.segments
            .iter()
            .map(|s| s.speaker.as_deref().unwrap_or("-"))
            .collect()
    }

    fn meeting(names: &[(&str, &str)]) -> Meeting {
        let mut m = Meeting::new("Sync", Source::Recorded, Timestamp::now());
        for (id, name) in names {
            m.speakers
                .insert(id.to_string(), Speaker::new(*name, false));
        }
        m
    }

    #[test]
    fn a_split_voice_and_its_parts_can_be_separated() {
        let lines = |t: &Transcript| {
            t.segments
                .iter()
                .map(|s| s.speaker.clone().unwrap())
                .collect::<Vec<_>>()
        };
        // s3 was merged into s2, the user's, before the video split it: s3's
        // line and one of its own are somebody else's.
        let mut m = Meeting::new("Sync", Source::Recorded, Timestamp::now());
        for id in ["s1", "s2", "s3", "s4"] {
            m.speakers.insert(id.into(), Speaker::new(id, id == "s3"));
        }
        let mut t = transcript(&["s1", "s2", "s2", "s3", "s4"]);
        merge(&mut m, &mut t, Some("s3"), "s2", ChosenBy::User);
        let part = VoiceSplit {
            from: "s2".into(),
            id: "s2-2".into(),
            lines: vec![2000, 3000],
            rest: None,
        };
        assert_eq!(split(&mut m, &mut t, &part), 2);
        // Only one of them is the user.
        assert!(m.speakers["s2"].is_me && !m.speakers["s2-2"].is_me);
        merge(&mut m, &mut t, Some("s2"), "s1", ChosenBy::Video);
        merge(&mut m, &mut t, Some("s2-2"), "s4", ChosenBy::Video);
        assert_eq!(lines(&t), ["s1", "s1", "s4", "s4", "s4"]);
        assert!(separate(&mut m, &mut t, "s2-2"));
        assert_eq!(lines(&t), ["s1", "s1", "s2-2", "s2-2", "s4"]);
        assert!(separate(&mut m, &mut t, "s2"));
        assert_eq!(lines(&t), ["s1", "s2", "s2-2", "s2-2", "s4"]);
    }

    #[test]
    fn a_merge_can_be_separated_again() {
        let mut m = meeting(&[("s1", "Anna"), ("s2", "Bob"), ("s3", "Speaker 3")]);
        let mut t = transcript(&["s1", "s2", "s3", "s1", "s3"]);
        assert_eq!(merge(&mut m, &mut t, Some("s3"), "s1", ChosenBy::Video), 2);
        assert_eq!(who(&t), ["s1", "s2", "s1", "s1", "s1"]);
        assert!(!m.speakers.contains_key("s3"));
        assert_eq!(m.merges.len(), 1);
        assert_eq!(m.merges[0].by, ChosenBy::Video);

        assert!(separate(&mut m, &mut t, "s3"));
        assert_eq!(who(&t), ["s1", "s2", "s3", "s1", "s3"]);
        assert_eq!(m.speakers["s3"].name, "Speaker 3");
        assert!(m.merges.is_empty());
        assert_eq!(m.kept_apart, [["s3".to_string(), "s1".to_string()]]);
        // Merging them again by hand: the user changed their mind.
        merge(&mut m, &mut t, Some("s1"), "s3", ChosenBy::User);
        assert!(m.kept_apart.is_empty());
        assert!(separate(&mut m, &mut t, "s1"));
        assert!(t.segments.iter().all(|s| s.original_speaker.is_none()));
        assert!(!separate(&mut m, &mut t, "s3"));
        assert!(!separate(&mut m, &mut t, "s1"));
    }

    #[test]
    fn separating_brings_back_what_was_merged_into_that_speaker() {
        let mut m = meeting(&[("s1", "Anna"), ("s2", "Speaker 2"), ("s3", "Speaker 3")]);
        let mut t = transcript(&["s1", "s2", "s3"]);
        merge(&mut m, &mut t, Some("s3"), "s2", ChosenBy::User);
        merge(&mut m, &mut t, Some("s2"), "s1", ChosenBy::User);
        assert_eq!(who(&t), ["s1", "s1", "s1"]);

        // s2 comes back with s3's lines, which stay merged into s2.
        assert!(separate(&mut m, &mut t, "s2"));
        assert_eq!(who(&t), ["s1", "s2", "s2"]);
        assert_eq!(m.merges.len(), 1);
        assert!(separate(&mut m, &mut t, "s3"));
        assert_eq!(who(&t), ["s1", "s2", "s3"]);
        assert_eq!(m.speakers["s2"].name, "Speaker 2");
    }

    #[test]
    fn the_inner_merge_can_be_undone_first() {
        let mut m = meeting(&[("s1", "Anna"), ("s2", "Speaker 2"), ("s3", "Speaker 3")]);
        let mut t = transcript(&["s1", "s2", "s3"]);
        merge(&mut m, &mut t, Some("s3"), "s2", ChosenBy::User);
        merge(&mut m, &mut t, Some("s2"), "s1", ChosenBy::User);
        assert!(separate(&mut m, &mut t, "s3"));
        assert_eq!(who(&t), ["s1", "s1", "s3"]);
        assert!(separate(&mut m, &mut t, "s2"));
        assert_eq!(who(&t), ["s1", "s2", "s3"]);
    }

    #[test]
    fn being_me_goes_back_with_the_separated_speaker() {
        let mut m = meeting(&[("s2", "Speaker 2")]);
        m.speakers.insert("s1".into(), Speaker::new("Georgy", true));
        let mut t = transcript(&["s1", "s2"]);
        merge(&mut m, &mut t, Some("s1"), "s2", ChosenBy::User);
        assert!(m.speakers["s2"].is_me);
        separate(&mut m, &mut t, "s1");
        assert!(m.speakers["s1"].is_me);
        assert!(!m.speakers["s2"].is_me);
    }

    fn seg(start_s: u64, end_s: u64, speaker: &str) -> Segment {
        Segment {
            start_ms: start_s * 1000,
            end_ms: end_s * 1000,
            speaker: Some(speaker.into()),
            original_speaker: None,
            text: String::new(),
            words: vec![],
        }
    }

    fn typed(name: &str) -> Speaker {
        let mut s = Speaker::new(name, false);
        s.named_by = Some(ChosenBy::User);
        s
    }

    #[test]
    fn typed_names_follow_their_voices_into_a_new_transcript() {
        let old = [seg(0, 10, "s1"), seg(10, 20, "s2"), seg(20, 30, "s3")];
        let names = BTreeMap::from([
            ("s1".to_string(), typed("Anna")),
            ("s2".to_string(), Speaker::new("Speaker 2", false)),
            ("s3".to_string(), typed("Bob")),
        ]);
        // The new transcript swaps the ids and splits off a scrap of Bob.
        let new = [
            seg(0, 10, "s2"),
            seg(10, 20, "s3"),
            seg(20, 28, "s1"),
            seg(28, 30, "s4"),
        ];
        let carried = carry_typed_names(&old, &names, &[], &new, &BTreeMap::new());
        assert_eq!(carried["s2"].name, "Anna");
        assert_eq!(carried["s1"].name, "Bob");
        assert_eq!(carried["s1"].named_by, Some(ChosenBy::User));
        // Automatic names start over; Bob's name goes once.
        assert_eq!(carried.len(), 2);
    }

    #[test]
    fn a_voice_that_is_mostly_someone_else_gets_no_typed_name() {
        let old = [seg(0, 10, "s1")];
        let names = BTreeMap::from([("s1".to_string(), typed("Anna"))]);
        // s1 now talks 0-30 s: only a third of it is where Anna talked.
        let new = [seg(0, 30, "s1")];
        assert!(carry_typed_names(&old, &names, &[], &new, &BTreeMap::new()).is_empty());
    }

    #[test]
    fn one_persons_name_never_goes_to_a_whole_group() {
        // Transcribed again by a model that doesn't tell voices apart.
        let new = [seg(0, 10, "me"), seg(10, 70, REMOTE)];
        let names = BTreeMap::from([
            ("s1".to_string(), Speaker::new("Me", true)),
            ("s2".to_string(), typed("Anna")),
            ("s3".to_string(), Speaker::new("Speaker 2", false)),
        ]);
        // Anna talked most of the time, but not alone.
        let group = [seg(0, 10, "s1"), seg(10, 50, "s2"), seg(50, 70, "s3")];
        assert!(carry_typed_names(&group, &names, &[], &new, &BTreeMap::new()).is_empty());
        // One on one, with a scrap the old transcript took for someone else
        // and a line it took for the user.
        let alone = [
            seg(0, 10, "s1"),
            seg(10, 55, "s2"),
            seg(55, 57, "s3"),
            seg(57, 70, "s1"),
        ];
        let carried = carry_typed_names(&alone, &names, &[], &new, &BTreeMap::new());
        assert_eq!(carried[REMOTE].name, "Anna");
        // A name the user gave to all of them stays with all of them.
        let all = BTreeMap::from([(REMOTE.to_string(), typed("The client"))]);
        let carried = carry_typed_names(&new, &all, &[], &new, &BTreeMap::new());
        assert_eq!(carried[REMOTE].name, "The client");
        // Told apart now, none of them is "The client"; one person is.
        let told = [seg(0, 10, "s1"), seg(10, 50, "s2"), seg(50, 70, "s3")];
        assert!(carry_typed_names(&new, &all, &[], &told, &BTreeMap::new()).is_empty());
        // The user, found by the microphone, talks over them now and then.
        let told = [seg(0, 10, "s1"), seg(10, 68, "s2"), seg(50, 70, "s1")];
        let me = BTreeMap::from([("s1".to_string(), Speaker::new("Me", true))]);
        assert_eq!(
            carry_typed_names(&new, &all, &[], &told, &me)["s2"].name,
            "The client"
        );
    }

    #[test]
    fn lines_without_a_speaker_merge_without_a_record() {
        let mut m = meeting(&[("s1", "Anna")]);
        let mut t = transcript(&["s1"]);
        t.segments[0].speaker = None;
        assert_eq!(merge(&mut m, &mut t, None, "s1", ChosenBy::User), 1);
        assert!(m.merges.is_empty());
        assert_eq!(merge(&mut m, &mut t, Some("s9"), "s1", ChosenBy::User), 0);
        assert!(m.merges.is_empty());
    }
}
