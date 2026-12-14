//! Joins the transcripts of a recording sent to a provider in parts
//! (providers limit how much audio one request may carry).
//!
//! Diarizing providers number speakers per request, so "speaker 1" of one
//! part may be someone else in the next. Parts overlap (see
//! [`crate::audio::OVERLAP_MS`]): speech there is transcribed in both, and
//! labels that keep talking at the same moments are the same person. The
//! user is matched in every part by their microphone track instead (the
//! signal [`crate::attribution`] uses), so they stay one speaker even when
//! they say nothing in an overlap. Each part's text is kept up to where the
//! next part starts (a pause), the next part's from there.

use std::collections::HashMap;

use crate::attribution::{self, Tracks};
use crate::transcript::{self, Segment};

/// Least shared speaking time in an overlap that links two labels.
const MIN_LINK_MS: u64 = 1_500;

/// One part's transcript, with times already moved to the recording's
/// timeline and the provider's own speaker labels.
#[derive(Debug, Clone)]
pub struct PartTranscript {
    pub start_ms: u64,
    pub end_ms: u64,
    pub segments: Vec<Segment>,
}

/// Joins consecutive, overlapping parts into one transcript whose speaker
/// ids (`s1`, `s2`...) mean the same person throughout.
pub fn stitch(parts: &[PartTranscript], tracks: Option<&Tracks<'_>>) -> Vec<Segment> {
    // Provider label -> joint id, per part.
    let mut ids: Vec<HashMap<String, String>> = Vec::with_capacity(parts.len());
    let mut next = 0;
    let mut new_id = || {
        next += 1;
        format!("s{next}")
    };
    let mut me: Option<String> = None;

    for (k, part) in parts.iter().enumerate() {
        let mut map: HashMap<String, String> = HashMap::new();
        // The user, recognized by the microphone in every part.
        for local in tracks.map_or_else(Vec::new, |t| user_labels(&part.segments, t)) {
            let joint = me.get_or_insert_with(&mut new_id).clone();
            map.insert(local, joint);
        }
        // Everyone else, by who talks at the same moments in the overlap.
        if k > 0 {
            let prev = &parts[k - 1];
            for (local, earlier) in linked_labels(prev, part) {
                let joint = &ids[k - 1][&earlier];
                if map.contains_key(&local) || map.values().any(|v| v == joint) {
                    continue;
                }
                map.insert(local, joint.clone());
            }
        }
        for s in &part.segments {
            if let Some(label) = &s.speaker
                && !map.contains_key(label)
            {
                map.insert(label.clone(), new_id());
            }
        }
        ids.push(map);
    }

    let mut out: Vec<Segment> = Vec::new();
    for (k, part) in parts.iter().enumerate() {
        let keep_before = parts.get(k + 1).map_or(u64::MAX, |n| n.start_ms);
        // What earlier parts already covered (a segment may run past the
        // cut).
        let covered_to = out.iter().map(|s| s.end_ms).max().unwrap_or(0);
        for s in &part.segments {
            if s.start_ms >= keep_before {
                continue;
            }
            let mut s = s.clone();
            if k > 0 && s.start_ms < covered_to && !drop_repeated_words(&mut s, covered_to) {
                continue;
            }
            s.speaker = s.speaker.map(|label| ids[k][&label].clone());
            out.push(s);
        }
    }
    out.sort_by_key(|s| (s.start_ms, s.end_ms));
    out
}

/// Trims the start of a segment that an earlier part already transcribed
/// (up to `covered_to`). Returns false when nothing new is left. Without
/// word timings the segment is kept whole unless it is all repeated: a few
/// repeated words beat lost ones.
fn drop_repeated_words(s: &mut Segment, covered_to: u64) -> bool {
    if s.words.is_empty() {
        return s.end_ms > covered_to + 1_000;
    }
    s.words
        .retain(|w| (w.start_ms + w.end_ms) / 2 >= covered_to);
    let Some(first) = s.words.first() else {
        return false;
    };
    s.start_ms = first.start_ms;
    s.text = transcript::join_words(s.words.iter().map(|w| w.text.as_str()));
    true
}

/// The labels of a part that are the user: of the voices heard mostly on
/// the microphone, the one that talks the most, with fragments of it
/// (diarizers split off a second here and there: a voice with under a
/// twentieth of its talk time). Other voices on the microphone stay apart:
/// people in the same room.
fn user_labels(segments: &[Segment], tracks: &Tracks<'_>) -> Vec<String> {
    let mut talk: HashMap<&str, u64> = HashMap::new();
    for s in segments {
        if let Some(label) = s.speaker.as_deref() {
            *talk.entry(label).or_insert(0) += s.end_ms.saturating_sub(s.start_ms);
        }
    }
    let mut on_mic: Vec<(String, u64)> = attribution::mic_shares(segments, tracks)
        .into_iter()
        .filter(|(_, share)| *share >= attribution::ME_THRESHOLD)
        .map(|(label, _)| {
            let ms = talk.get(label.as_str()).copied().unwrap_or(0);
            (label, ms)
        })
        .collect();
    on_mic.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let Some(most) = on_mic.first().map(|(_, ms)| *ms) else {
        return Vec::new();
    };
    on_mic
        .into_iter()
        .enumerate()
        .filter(|(i, (_, ms))| *i == 0 || ms * 20 < most)
        .map(|(_, (label, _))| label)
        .collect()
}

/// Pairs (label in `part`, label in `prev`) that talk at the same moments
/// in the overlap, best matches first, each label used once.
fn linked_labels(prev: &PartTranscript, part: &PartTranscript) -> Vec<(String, String)> {
    let (from, to) = (part.start_ms, prev.end_ms);
    if to <= from {
        return Vec::new();
    }
    let within = |s: &Segment| (s.start_ms.max(from), s.end_ms.min(to));
    let mut shared: HashMap<(&str, &str), u64> = HashMap::new();
    for b in &part.segments {
        let Some(lb) = b.speaker.as_deref() else {
            continue;
        };
        let (b0, b1) = within(b);
        for a in &prev.segments {
            let Some(la) = a.speaker.as_deref() else {
                continue;
            };
            let (a0, a1) = within(a);
            let both = b1.min(a1).saturating_sub(b0.max(a0));
            if both > 0 {
                *shared.entry((lb, la)).or_insert(0) += both;
            }
        }
    }
    let mut pairs: Vec<((&str, &str), u64)> = shared.into_iter().collect();
    pairs.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let mut out: Vec<(String, String)> = Vec::new();
    for ((lb, la), ms) in pairs {
        if ms < MIN_LINK_MS || out.iter().any(|(b, a)| b == lb || a == la) {
            continue;
        }
        out.push((lb.to_string(), la.to_string()));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::FRAME_MS;

    fn seg(start_s: u64, end_s: u64, speaker: &str, text: &str) -> Segment {
        Segment {
            start_ms: start_s * 1000,
            end_ms: end_s * 1000,
            speaker: Some(speaker.into()),
            original_speaker: None,
            text: text.into(),
            words: vec![],
        }
    }

    fn part(start_s: u64, end_s: u64, segments: Vec<Segment>) -> PartTranscript {
        PartTranscript {
            start_ms: start_s * 1000,
            end_ms: end_s * 1000,
            segments,
        }
    }

    fn who(out: &[Segment], text: &str) -> String {
        out.iter()
            .find(|s| s.text == text)
            .and_then(|s| s.speaker.clone())
            .unwrap_or_else(|| panic!("no segment {text:?}"))
    }

    #[test]
    fn speakers_keep_their_ids_across_parts() {
        // Part 1: 0-160 s, part 2 starts at the cut (100 s); 100-160 s is in
        // both. The provider calls Ann "A" in part 1 and "B" in part 2.
        let p1 = part(
            0,
            160,
            vec![
                seg(0, 40, "A", "ann 1"),
                seg(41, 99, "B", "bob 1"),
                seg(101, 130, "A", "ann overlap"),
                seg(131, 159, "B", "bob overlap"),
            ],
        );
        let p2 = part(
            100,
            300,
            vec![
                seg(101, 130, "B", "ann overlap again"),
                seg(131, 160, "A", "bob overlap again"),
                seg(161, 200, "B", "ann 2"),
                seg(201, 300, "A", "bob 2"),
            ],
        );
        let out = stitch(&[p1, p2], None);
        assert_eq!(who(&out, "ann 1"), who(&out, "ann 2"));
        assert_eq!(who(&out, "bob 1"), who(&out, "bob 2"));
        assert_ne!(who(&out, "ann 1"), who(&out, "bob 1"));
        // The overlap appears once, from the part it starts in (part 2).
        let texts: Vec<&str> = out.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(
            texts,
            [
                "ann 1",
                "bob 1",
                "ann overlap again",
                "bob overlap again",
                "ann 2",
                "bob 2"
            ]
        );
    }

    #[test]
    fn someone_silent_in_the_overlap_gets_a_new_id() {
        let p1 = part(
            0,
            160,
            vec![seg(0, 90, "A", "ann"), seg(110, 150, "B", "bob")],
        );
        let p2 = part(
            100,
            300,
            vec![seg(110, 150, "A", "bob again"), seg(200, 260, "B", "cid")],
        );
        let out = stitch(&[p1, p2], None);
        assert_eq!(who(&out, "bob again"), "s2");
        assert_eq!(who(&out, "cid"), "s3");
    }

    #[test]
    fn the_user_is_linked_by_the_microphone_even_when_silent_in_the_overlap() {
        // 300 s of tracks: the user (loud on the mic) talks at 0-50 s and
        // 200-250 s, never in the overlap; the other person in between.
        let frames = (300_000 / FRAME_MS) as usize;
        let mut mic = vec![0.0f32; frames];
        let mut remote = vec![0.0f32; frames];
        let fill = |v: &mut Vec<f32>, a: u64, b: u64| {
            for x in &mut v[(a * 1000 / FRAME_MS) as usize..(b * 1000 / FRAME_MS) as usize] {
                *x = 0.3;
            }
        };
        fill(&mut mic, 0, 50);
        fill(&mut mic, 200, 250);
        fill(&mut remote, 60, 190);
        let tracks = Tracks {
            mic: &mic,
            remote: &remote,
        };
        let p1 = part(
            0,
            160,
            vec![seg(0, 50, "A", "me 1"), seg(60, 159, "B", "you 1")],
        );
        let p2 = part(
            100,
            300,
            vec![seg(101, 190, "A", "you 2"), seg(200, 250, "B", "me 2")],
        );
        let out = stitch(&[p1, p2], Some(&tracks));
        assert_eq!(who(&out, "me 1"), who(&out, "me 2"));
        assert_eq!(who(&out, "you 1"), who(&out, "you 2"));
        assert_ne!(who(&out, "me 1"), who(&out, "you 1"));
    }

    #[test]
    fn the_user_is_the_mic_voice_that_talks_most_not_a_fragment() {
        // A real call: in its last part the diarizer gave a 1 s scrap of the
        // user's voice its own label ("A") next to the user's ("B"). The
        // scrap is all microphone; the user's long label a little less.
        let frames = (300_000 / FRAME_MS) as usize;
        let mut mic = vec![0.0f32; frames];
        let mut remote = vec![0.0f32; frames];
        let set = |v: &mut Vec<f32>, a: u64, b: u64, x: f32| {
            for f in &mut v[(a * 1000 / FRAME_MS) as usize..(b * 1000 / FRAME_MS) as usize] {
                *f = x;
            }
        };
        set(&mut mic, 0, 40, 0.3);
        set(&mut remote, 41, 99, 0.3);
        set(&mut mic, 110, 111, 0.3);
        set(&mut mic, 120, 200, 0.3);
        set(&mut remote, 120, 200, 0.05);
        set(&mut remote, 210, 290, 0.3);
        let tracks = Tracks {
            mic: &mic,
            remote: &remote,
        };
        let p1 = part(
            0,
            160,
            vec![seg(0, 40, "A", "me 1"), seg(41, 99, "B", "you 1")],
        );
        let p2 = part(
            100,
            300,
            vec![
                seg(110, 111, "A", "scrap"),
                seg(120, 200, "B", "me 2"),
                seg(210, 290, "C", "you 2"),
            ],
        );
        let out = stitch(&[p1, p2], Some(&tracks));
        assert_eq!(who(&out, "me 1"), who(&out, "me 2"));
        assert_eq!(who(&out, "me 1"), who(&out, "scrap"));
        assert_ne!(who(&out, "me 1"), who(&out, "you 2"));
    }

    #[test]
    fn a_segment_running_past_the_cut_is_not_repeated() {
        let p1 = part(0, 160, vec![seg(80, 104, "A", "long sentence")]);
        let p2 = part(
            100,
            200,
            vec![seg(100, 104, "A", "sentence"), seg(110, 120, "A", "next")],
        );
        let out = stitch(&[p1, p2], None);
        let texts: Vec<&str> = out.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(texts, ["long sentence", "next"]);
    }

    #[test]
    fn repeated_words_are_trimmed_by_their_timings() {
        use crate::transcript::Word;
        let word = |s: u64, e: u64, t: &str| Word {
            start_ms: s,
            end_ms: e,
            text: t.into(),
        };
        let p1 = part(0, 160, vec![seg(90, 102, "A", "we ship on Friday")]);
        let mut late = seg(100, 106, "A", "Friday, and then");
        late.words = vec![
            word(100_000, 101_500, "Friday"),
            word(101_500, 101_600, ","),
            word(103_000, 104_000, "and"),
            word(104_000, 106_000, "then"),
        ];
        let p2 = part(100, 200, vec![late]);
        let out = stitch(&[p1, p2], None);
        let texts: Vec<&str> = out.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(texts, ["we ship on Friday", "and then"]);
        assert_eq!(out[1].start_ms, 103_000);
    }

    #[test]
    fn one_part_keeps_its_speakers() {
        let p = part(0, 60, vec![seg(0, 10, "x", "a"), seg(10, 20, "y", "b")]);
        let out = stitch(&[p], None);
        assert_eq!(who(&out, "a"), "s1");
        assert_eq!(who(&out, "b"), "s2");
    }
}
