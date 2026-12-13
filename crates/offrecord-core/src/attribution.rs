//! Who said what: turns provider speaker ids into names.
//!
//! For meetings recorded by Offrecord the user's microphone and the meeting
//! tab are separate tracks. The user's own voice is loud on the microphone
//! and absent from the tab audio (the meeting app never plays you back to
//! yourself), so the ratio of the two per segment tells "me" from everyone
//! else, even when the microphone also picks up speaker echo. Remaining
//! speakers are named from the meeting's participant list when that is
//! unambiguous, otherwise "Speaker 1..n".

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use crate::audio::mean_between;
use crate::meeting::{Participant, Speaker};
use crate::staging::HINTS_FILE;
use crate::transcript::Segment;

/// Speaker id used for the user in split-track transcripts.
pub const ME: &str = "me";
/// Speaker id used for everyone else when the remote track is not diarized.
pub const REMOTE: &str = "remote";

/// Share of loudness that must come from the microphone to count as "me".
pub(crate) const ME_THRESHOLD: f32 = 0.65;
/// Mic level below which a segment says nothing about who spoke.
const SILENCE: f32 = 0.003;

/// Participants seen during the call, merged across all hint events.
pub fn read_participants(meeting_dir: &Path) -> Vec<Participant> {
    let Ok(text) = std::fs::read_to_string(meeting_dir.join(HINTS_FILE)) else {
        return Vec::new();
    };
    let mut by_id: BTreeMap<String, Participant> = BTreeMap::new();
    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        if v.get("kind").and_then(|k| k.as_str()) != Some("participants") {
            continue;
        }
        for p in v
            .get("participants")
            .and_then(|p| p.as_array())
            .into_iter()
            .flatten()
        {
            let (Some(id), Some(name)) = (
                p.get("id").and_then(|x| x.as_str()),
                p.get("name").and_then(|x| x.as_str()),
            ) else {
                continue;
            };
            by_id.insert(
                id.to_string(),
                Participant {
                    name: name.to_string(),
                    id: Some(id.to_string()),
                    is_self: p.get("is_self").and_then(|x| x.as_bool()).unwrap_or(false),
                },
            );
        }
    }
    by_id.into_values().collect()
}

/// Loudness envelopes of the two recorded tracks.
pub struct Tracks<'a> {
    pub mic: &'a [f32],
    pub remote: &'a [f32],
}

/// Duration-weighted share of microphone loudness per speaker id (speakers
/// heard only in silence are left out).
pub(crate) fn mic_shares(segments: &[Segment], t: &Tracks<'_>) -> Vec<(String, f32)> {
    let mut score: HashMap<&str, (f64, f64)> = HashMap::new();
    for s in segments {
        let Some(id) = s.speaker.as_deref() else {
            continue;
        };
        let mic = mean_between(t.mic, s.start_ms, s.end_ms);
        let remote = mean_between(t.remote, s.start_ms, s.end_ms);
        if mic < SILENCE && remote < SILENCE {
            continue;
        }
        let share = mic / (mic + remote + 1e-6);
        let w = s.end_ms.saturating_sub(s.start_ms).max(1) as f64;
        let e = score.entry(id).or_insert((0.0, 0.0));
        e.0 += share as f64 * w;
        e.1 += w;
    }
    score
        .into_iter()
        .filter(|(_, (_, w))| *w > 0.0)
        .map(|(id, (sum, w))| (id.to_string(), (sum / w) as f32))
        .collect()
}

/// Assigns names to the speaker ids used in `segments`.
pub fn attribute(
    segments: &[Segment],
    tracks: Option<Tracks<'_>>,
    participants: &[Participant],
) -> BTreeMap<String, Speaker> {
    let self_name = participants
        .iter()
        .find(|p| p.is_self)
        .map(|p| p.name.clone())
        .unwrap_or_else(|| "Me".to_string());
    let others: Vec<&Participant> = participants.iter().filter(|p| !p.is_self).collect();

    // Speaker ids in order of appearance, with total speaking time.
    let mut order: Vec<String> = Vec::new();
    let mut talk: HashMap<String, u64> = HashMap::new();
    for s in segments {
        if let Some(id) = &s.speaker {
            if !order.contains(id) {
                order.push(id.clone());
            }
            *talk.entry(id.clone()).or_insert(0) += s.end_ms.saturating_sub(s.start_ms);
        }
    }

    // Duration-weighted share of microphone loudness per speaker.
    let mut me_ids: Vec<String> = Vec::new();
    if order.iter().any(|id| id == ME) {
        me_ids.push(ME.to_string());
    } else if let Some(t) = &tracks {
        let mut candidates: Vec<(String, u64)> = mic_shares(segments, t)
            .into_iter()
            .filter(|(_, share)| *share >= ME_THRESHOLD)
            .map(|(id, _)| {
                let ms = talk.get(&id).copied().unwrap_or(0);
                (id, ms)
            })
            .collect();
        candidates.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        me_ids = candidates.into_iter().map(|(id, _)| id).collect();
    }

    let mut out = BTreeMap::new();
    for (i, id) in me_ids.iter().enumerate() {
        let (name, is_me) = if i == 0 {
            (self_name.clone(), true)
        } else {
            // Several voices on the user's microphone: people in the same room.
            (format!("Room {}", i + 1), false)
        };
        out.insert(id.clone(), Speaker::new(name, is_me));
    }

    let remote_ids: Vec<&String> = order.iter().filter(|id| !me_ids.contains(id)).collect();
    // With exactly one other participant, every remote voice is that person.
    let single_name = (others.len() == 1).then(|| others[0].name.clone());
    for (n, id) in remote_ids.iter().enumerate() {
        let name = match &single_name {
            Some(name) => name.clone(),
            None if id.as_str() == REMOTE => "Others".to_string(),
            None => format!("Speaker {}", n + 1),
        };
        out.insert((*id).clone(), Speaker::new(name, false));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::FRAME_MS;

    fn seg(start: u64, end: u64, speaker: &str) -> Segment {
        Segment {
            start_ms: start,
            end_ms: end,
            speaker: Some(speaker.into()),
            original_speaker: None,
            text: "x".into(),
            words: vec![],
        }
    }

    /// Envelope with `level` between the given ranges.
    fn env(len_ms: u64, active: &[(u64, u64)], level: f32) -> Vec<f32> {
        (0..len_ms / FRAME_MS)
            .map(|i| {
                let t = i * FRAME_MS;
                if active.iter().any(|(a, b)| t >= *a && t < *b) {
                    level
                } else {
                    0.0005
                }
            })
            .collect()
    }

    fn participants(list: &[(&str, bool)]) -> Vec<Participant> {
        list.iter()
            .enumerate()
            .map(|(i, (n, me))| Participant {
                name: n.to_string(),
                id: Some(i.to_string()),
                is_self: *me,
            })
            .collect()
    }

    #[test]
    fn finds_me_by_microphone_and_names_the_other_person() {
        let segments = [
            seg(0, 2000, "s1"),
            seg(2000, 4000, "s2"),
            seg(4000, 6000, "s1"),
        ];
        // s1 is loud on the mic; s2 is in the tab audio and leaks into the mic as echo.
        let mic = env(6000, &[(0, 2000), (4000, 6000)], 0.2);
        let mut mic_echo = mic.clone();
        for v in &mut mic_echo[40..80] {
            *v = 0.03;
        }
        let remote = env(6000, &[(2000, 4000)], 0.2);
        let names = attribute(
            &segments,
            Some(Tracks {
                mic: &mic_echo,
                remote: &remote,
            }),
            &participants(&[("Georgy", true), ("Anna", false)]),
        );
        assert_eq!(names["s1"].name, "Georgy");
        assert!(names["s1"].is_me);
        assert_eq!(names["s2"].name, "Anna");
        assert!(!names["s2"].is_me);
    }

    #[test]
    fn several_voices_on_the_mic_are_a_room() {
        let segments = [
            seg(0, 3000, "s1"),
            seg(3000, 4000, "s2"),
            seg(4000, 6000, "s3"),
        ];
        let mic = env(6000, &[(0, 4000)], 0.2);
        let remote = env(6000, &[(4000, 6000)], 0.2);
        let names = attribute(
            &segments,
            Some(Tracks {
                mic: &mic,
                remote: &remote,
            }),
            &[],
        );
        assert_eq!(names["s1"].name, "Me");
        assert_eq!(names["s2"].name, "Room 2");
        assert_eq!(names["s3"].name, "Speaker 1");
    }

    #[test]
    fn without_tracks_speakers_are_numbered() {
        let segments = [seg(0, 1000, "s1"), seg(1000, 2000, "s2")];
        let names = attribute(&segments, None, &[]);
        assert_eq!(names["s1"].name, "Speaker 1");
        assert_eq!(names["s2"].name, "Speaker 2");
    }

    #[test]
    fn split_tracks_use_fixed_ids() {
        let segments = [seg(0, 1000, ME), seg(1000, 2000, REMOTE)];
        let names = attribute(&segments, None, &participants(&[("Bob", false)]));
        assert!(names[ME].is_me);
        assert_eq!(names[REMOTE].name, "Bob");
    }

    #[test]
    fn reads_participants_from_hints() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(HINTS_FILE),
            concat!(
                r#"{"kind":"participants","t":1,"participants":[{"id":"a","name":"Anna","is_self":false}]}"#,
                "\n",
                r#"{"kind":"participants","t":2,"participants":[{"id":"b","name":"Georgy","is_self":true}]}"#,
                "\nnot json\n"
            ),
        )
        .unwrap();
        let p = read_participants(dir.path());
        assert_eq!(p.len(), 2);
        assert!(p.iter().any(|x| x.name == "Georgy" && x.is_self));
    }
}
