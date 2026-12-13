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

use std::collections::BTreeSet;

use chrono::Utc;

use crate::meeting::{ChosenBy, Meeting, SpeakerMerge};
use crate::transcript::Transcript;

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
        at: Utc::now(),
    });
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

/// Whether `pair` is `a` and `b`, in either order.
pub fn is_pair(pair: &[String; 2], a: &str, b: &str) -> bool {
    (pair[0] == a && pair[1] == b) || (pair[0] == b && pair[1] == a)
}

/// The speaker whose lines `id`'s are now: `id`, or whoever it was merged
/// into, followed to the end.
fn holder(meeting: &Meeting, id: &str) -> String {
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
        let mut m = Meeting::new("Sync", Source::Recorded, Utc::now());
        for (id, name) in names {
            m.speakers
                .insert(id.to_string(), Speaker::new(*name, false));
        }
        m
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
