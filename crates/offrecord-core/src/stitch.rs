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
    // Labels of the part before that were heard on the microphone, and whether
    // it was only a guess which of them is the user.
    let mut on_mic_before: Vec<String> = Vec::new();
    let mut guessed_before = false;

    for (k, part) in parts.iter().enumerate() {
        let mut map: HashMap<String, String> = HashMap::new();
        // Who talks at the same moments in the overlap, with the joint id.
        let links: Vec<(String, String, String)> = match k.checked_sub(1) {
            Some(before) => linked_labels(&parts[before], part)
                .into_iter()
                .map(|(local, earlier)| {
                    let joint = ids[before][&earlier].clone();
                    (local, earlier, joint)
                })
                .collect(),
            None => Vec::new(),
        };
        // The user, recognized by the microphone in every part.
        let on_mic = tracks.map_or_else(Vec::new, |t| mic_voices(&part.segments, t));
        let known = |label: &str| {
            let (_, earlier, joint) = links.iter().find(|(local, ..)| local == label)?;
            if me.as_ref() == Some(joint) {
                (!guessed_before).then_some(Known::User)
            } else if on_mic_before.contains(earlier) {
                Some(Known::InTheRoom)
            } else {
                None
            }
        };
        let (user, guessed) = user_labels(&on_mic, known);
        for local in user {
            let joint = me.get_or_insert_with(&mut new_id).clone();
            map.insert(local, joint);
        }
        // Everyone else.
        for (local, _, joint) in links {
            if !map.contains_key(&local) && !map.values().any(|v| *v == joint) {
                map.insert(local, joint);
            }
        }
        guessed_before = guessed;
        on_mic_before = on_mic.into_iter().map(|(label, _)| label).collect();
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

/// Whose a voice on the microphone is, as the overlap with the part before
/// shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Known {
    User,
    /// Somebody else at the same microphone.
    InTheRoom,
}

/// The voices of a part heard mostly on the microphone, with how long they
/// talk, the longest first.
fn mic_voices(segments: &[Segment], tracks: &Tracks<'_>) -> Vec<(String, u64)> {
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
    on_mic
}

/// The labels of a part that are the user, out of [`mic_voices`]: the voice
/// that the overlap shows to be theirs, or else the one that talks the most,
/// with fragments of it (diarizers split off a second here and there: a voice
/// with under a twentieth of its talk time). Other voices on the microphone
/// stay apart: people in the same room. One of them may well talk more than
/// the user in this part, so whoever the overlap shows to be somebody else is
/// not the user however long they talk, unless nobody else is there to be it:
/// far more often than the user is silent for a whole part, the part before
/// had their own voice under two labels. That is a guess, and the second value
/// says so: it must not count as known in the next part.
fn user_labels(
    on_mic: &[(String, u64)],
    known: impl Fn(&str) -> Option<Known>,
) -> (Vec<String>, bool) {
    let mut voices: Vec<(&str, u64, Option<Known>)> = on_mic
        .iter()
        .map(|(label, ms)| (label.as_str(), *ms, known(label)))
        .collect();
    let in_the_room = |known: &Option<Known>| *known == Some(Known::InTheRoom);
    let guess = voices.iter().all(|(.., known)| in_the_room(known));
    if !guess {
        voices.retain(|(.., known)| !in_the_room(known));
    }
    // Stable: the longest stays first among equals.
    voices.sort_by_key(|(.., known)| *known != Some(Known::User));
    let Some((_, most, _)) = voices.first().copied() else {
        return (Vec::new(), false);
    };
    let labels = voices
        .into_iter()
        .enumerate()
        .filter(|(i, (_, ms, _))| *i == 0 || ms * 20 < most)
        .map(|(_, (label, ..))| label.to_string())
        .collect();
    (labels, guess)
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

    /// Loudness of one track that sounds at `times`, in seconds.
    fn sounds_at(times: &[(u64, u64)]) -> Vec<f32> {
        let mut track = vec![0.0f32; (300_000 / FRAME_MS) as usize];
        for (a, b) in times {
            track[(a * 1000 / FRAME_MS) as usize..(b * 1000 / FRAME_MS) as usize].fill(0.3);
        }
        track
    }

    #[test]
    fn somebody_at_the_same_microphone_does_not_become_the_user() {
        // Two people at one laptop: the user talks more in part 1, the
        // colleague in part 2. The overlap (100-160 s) has both.
        let (mic, remote) = (sounds_at(&[(0, 250)]), sounds_at(&[(260, 290)]));
        let tracks = Tracks {
            mic: &mic,
            remote: &remote,
        };
        let p1 = part(
            0,
            160,
            vec![
                seg(0, 90, "A", "me 1"),
                seg(91, 99, "B", "colleague 1"),
                seg(101, 130, "A", "me overlap"),
                seg(131, 159, "B", "colleague overlap"),
            ],
        );
        let p2 = |labels: [&str; 3]| {
            let [me, colleague, far] = labels;
            part(
                100,
                300,
                vec![
                    seg(101, 130, me, "me again"),
                    seg(131, 159, colleague, "colleague again"),
                    seg(160, 240, colleague, "colleague 2"),
                    seg(241, 250, me, "me 2"),
                    seg(260, 290, far, "far"),
                ],
            )
        };
        for labels in [["A", "B", "C"], ["B", "A", "C"], ["C", "A", "B"]] {
            let out = stitch(&[p1.clone(), p2(labels)], Some(&tracks));
            assert_eq!(who(&out, "me 1"), who(&out, "me 2"), "{labels:?}");
            assert_eq!(who(&out, "colleague 1"), who(&out, "colleague 2"));
            assert_ne!(who(&out, "me 1"), who(&out, "colleague 2"));
            assert!(!["s1", "s2"].contains(&who(&out, "far").as_str()));
        }
    }

    #[test]
    fn the_users_voice_under_two_labels_is_one_again_in_the_next_part() {
        // The provider gave 12 s of the user in the overlap a label of their own.
        let (mic, remote) = (sounds_at(&[(0, 250)]), sounds_at(&[(260, 290)]));
        let tracks = Tracks {
            mic: &mic,
            remote: &remote,
        };
        let p1 = part(
            0,
            160,
            vec![seg(0, 99, "A", "me 1"), seg(120, 132, "B", "split off")],
        );
        let p2 = part(
            100,
            300,
            vec![
                seg(120, 132, "A", "again"),
                seg(165, 250, "A", "me 2"),
                seg(260, 290, "B", "far"),
            ],
        );
        let out = stitch(&[p1, p2], Some(&tracks));
        assert_eq!(who(&out, "me 1"), who(&out, "me 2"));
        assert_ne!(who(&out, "me 1"), who(&out, "far"));
    }

    #[test]
    fn the_user_is_back_after_a_part_in_which_only_the_colleague_spoke() {
        let (mic, remote) = (sounds_at(&[(0, 300)]), sounds_at(&[]));
        let tracks = Tracks {
            mic: &mic,
            remote: &remote,
        };
        let p1 = part(
            0,
            120,
            vec![
                seg(0, 70, "A", "me 1"),
                seg(71, 80, "B", "colleague 1"),
                seg(85, 115, "B", "colleague overlap"),
            ],
        );
        let p2 = part(
            80,
            200,
            vec![
                seg(85, 115, "A", "again"),
                seg(120, 195, "A", "colleague 2"),
            ],
        );
        let p3 = part(
            160,
            300,
            vec![
                seg(161, 195, "A", "once more"),
                seg(200, 210, "A", "colleague 3"),
                seg(211, 299, "B", "me 3"),
            ],
        );
        let out = stitch(&[p1, p2, p3], Some(&tracks));
        assert_eq!(who(&out, "me 1"), who(&out, "me 3"));
        assert_ne!(who(&out, "me 3"), who(&out, "colleague 3"));
    }

    #[test]
    fn the_microphone_decides_when_the_overlap_points_to_somebody_far_away() {
        // In part 2 the provider glued the other person's words in the overlap
        // to the user's voice, which says the rest of it.
        let (mic, remote) = (sounds_at(&[(0, 50), (170, 290)]), sounds_at(&[(60, 160)]));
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
            vec![seg(120, 159, "A", "glued"), seg(170, 290, "A", "me 2")],
        );
        let out = stitch(&[p1, p2], Some(&tracks));
        assert_eq!(who(&out, "me 1"), who(&out, "me 2"));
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
