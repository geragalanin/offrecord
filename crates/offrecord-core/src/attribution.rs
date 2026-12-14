//! Who said what: turns provider speaker ids into names.
//!
//! For meetings recorded by Offrecord the user's microphone and the meeting
//! tab are separate tracks. The user's own voice is loud on the microphone
//! and absent from the tab audio (the meeting app never plays you back to
//! yourself), so the ratio of the two per segment tells "me" from everyone
//! else, even when the microphone also picks up speaker echo. Remaining
//! speakers are named from the meeting's participant list when that is
//! unambiguous, otherwise "Speaker 1..n".

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

use serde::Deserialize;

use crate::audio::mean_between;
use crate::meeting::{Participant, Speaker};
use crate::naming::name_key;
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

/// Who the call page showed during the call, from all its hints.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CallPage {
    /// Everyone it named, each name once.
    pub participants: Vec<Participant>,
    /// The other person's name, when this was a call of two from start to end.
    pub only_other: Option<String>,
}

/// A line of the hints file with the people on the call page.
#[derive(Deserialize)]
struct ParticipantsHint {
    kind: String,
    #[serde(default)]
    participants: Vec<Participant>,
    /// People in the call besides the user, by the page's own count. Missing
    /// when the page doesn't say: somebody may be there whom it doesn't show.
    others: Option<usize>,
}

/// Reads who the call page showed.
pub fn read_call_page(meeting_dir: &Path) -> CallPage {
    let text = std::fs::read_to_string(meeting_dir.join(HINTS_FILE)).unwrap_or_default();
    let hints: Vec<ParticipantsHint> = text
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .filter(|hint: &ParticipantsHint| hint.kind == "participants")
        .collect();
    CallPage {
        participants: people(&hints),
        only_other: only_other(&hints),
    }
}

/// Everyone the hints name. An id is a device that joined, not a person:
/// someone who drops out and comes back has a new one, and Meet lists a shared
/// screen under the name of whoever shares it. So a name is listed once.
fn people(hints: &[ParticipantsHint]) -> Vec<Participant> {
    let mut people: Vec<Participant> = Vec::new();
    let named = hints.iter().flat_map(|hint| &hint.participants);
    for p in named.filter(|p| !p.name.is_empty()) {
        let same_device = |known: &Participant| known.id.is_some() && known.id == p.id;
        match people
            .iter_mut()
            .find(|known| same_device(known) || name_key(&known.name) == name_key(&p.name))
        {
            Some(known) => {
                known.is_self |= p.is_self;
                if same_device(known) {
                    known.name = p.name.clone();
                }
            }
            None => people.push(p.clone()),
        }
    }
    people
}

/// The other person in a call of two. Their name goes on everything the others
/// say, so any sign of somebody else, or of somebody the page never names,
/// means nobody.
fn only_other(hints: &[ParticipantsHint]) -> Option<String> {
    let all: Vec<&Participant> = hints.iter().flat_map(|hint| &hint.participants).collect();
    let user: Vec<&Participant> = all.iter().copied().filter(|p| p.is_self).collect();
    let own: BTreeSet<&str> = user.iter().filter_map(|p| p.id.as_deref()).collect();
    if own.is_empty() {
        // The one it names may be the user.
        return None;
    }
    let is_own = |p: &Participant| p.id.as_deref().is_some_and(|id| own.contains(id));
    let others: Vec<&Participant> = all.into_iter().filter(|p| !is_own(p)).collect();

    let name = &others.iter().find(|p| !p.name.is_empty())?.name;
    let is_theirs = |p: &&Participant| name_key(&p.name) == name_key(name);
    let theirs: BTreeSet<Option<&str>> = others
        .iter()
        .filter(|p| is_theirs(p))
        .map(|p| p.id.as_deref())
        .collect();
    // Another name, or a device that never gets one, is somebody else.
    let nobody_else = others
        .iter()
        .all(|p| is_theirs(p) || p.name.is_empty() && theirs.contains(&p.id.as_deref()));
    // A device of the user's that nothing marks, or somebody of the same name.
    let is_users = user.iter().any(is_theirs);

    // They may be on several devices, or out of sight on one.
    let listed = |hint: &ParticipantsHint| hint.participants.iter().filter(|p| !is_own(p)).count();
    let one_at_most =
        |hint: &ParticipantsHint| hint.others.is_some_and(|n| n <= listed(hint).max(1));
    // Whoever comes after the user was alone may be somebody else, so they
    // have to be seen again.
    let mut stays = hints
        .split(|hint| hint.others == Some(0))
        .filter(|stay| !stay.is_empty());
    let seen = |stay: &[ParticipantsHint]| stay.iter().any(|hint| listed(hint) > 0);

    let call_of_two = nobody_else && !is_users && hints.iter().all(one_at_most) && stays.all(seen);
    call_of_two.then(|| name.clone())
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
    call_page: &CallPage,
) -> BTreeMap<String, Speaker> {
    let self_name = call_page
        .participants
        .iter()
        .find(|p| p.is_self)
        .map(|p| p.name.clone())
        .unwrap_or_else(|| "Me".to_string());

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
    // In a call of two every remote voice is the other person.
    let single_name = call_page.only_other.clone();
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

    /// A call page that showed these people all the time.
    fn page(list: &[(&str, bool)]) -> CallPage {
        let participants: Vec<String> = list
            .iter()
            .map(|(name, me)| format!(r#"{{"id":"{name}","name":"{name}","is_self":{me}}}"#))
            .collect();
        let others = list.iter().filter(|(_, me)| !me).count();
        read(&[&hint(&participants.join(","), &others.to_string())])
    }

    /// A line of hints: who the page named and how many others it counted.
    fn hint(participants: &str, others: &str) -> String {
        format!(
            r#"{{"kind":"participants","t":1,"participants":[{participants}],"others":{others}}}"#
        )
    }

    /// The call page of a recording with these lines of hints.
    fn read(lines: &[&str]) -> CallPage {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(HINTS_FILE), lines.join("\n")).unwrap();
        read_call_page(dir.path())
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
            &page(&[("Georgy", true), ("Anna", false)]),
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
            &CallPage::default(),
        );
        assert_eq!(names["s1"].name, "Me");
        assert_eq!(names["s2"].name, "Room 2");
        assert_eq!(names["s3"].name, "Speaker 1");
    }

    #[test]
    fn without_tracks_speakers_are_numbered() {
        let segments = [seg(0, 1000, "s1"), seg(1000, 2000, "s2")];
        let names = attribute(&segments, None, &CallPage::default());
        assert_eq!(names["s1"].name, "Speaker 1");
        assert_eq!(names["s2"].name, "Speaker 2");
    }

    #[test]
    fn split_tracks_use_fixed_ids() {
        let segments = [seg(0, 1000, ME), seg(1000, 2000, REMOTE)];
        let names = attribute(&segments, None, &page(&[("Georgy", true), ("Bob", false)]));
        assert!(names[ME].is_me);
        assert_eq!(names[REMOTE].name, "Bob");
    }

    const GEORGY: &str = r#"{"id":"d/1","name":"Georgy","is_self":true}"#;
    const ANNA: &str = r#"{"id":"d/2","name":"Anna","is_self":false}"#;
    const UNNAMED: &str = r#"{"id":"d/7","name":"","is_self":false}"#;

    fn people(list: &[&str]) -> String {
        list.join(",")
    }

    #[test]
    fn reads_participants_from_hints() {
        let page = read(&[
            r#"{"kind":"participants","t":1,"participants":[{"id":"a","name":"Anna","is_self":false}]}"#,
            r#"{"kind":"speaking","t":1,"id":"c","name":"Clara","speaking":true}"#,
            r#"{"kind":"participants","t":2,"participants":[{"id":"b","name":"Georgy","is_self":true}]}"#,
            &hint(UNNAMED, "1"),
            "not json",
        ]);
        let names: Vec<&str> = page.participants.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["Anna", "Georgy"]);
        assert!(page.participants[1].is_self);
        assert_eq!(read_call_page(Path::new("/nowhere")), CallPage::default());
    }

    #[test]
    fn one_person_on_several_devices_is_one_participant() {
        // Anna's connection broke and she came back; then she shared her
        // screen, which Meet's panel lists under her name.
        let again = r#"{"id":"d/3","name":"Anna","is_self":false}"#;
        let screen = r#"{"id":"d/4","name":"anna ","is_self":false}"#;
        // A moment when nothing told the user's own tile apart.
        let unmarked = r#"{"id":"d/1","name":"Georgy","is_self":false}"#;
        let page = read(&[
            &hint(&people(&[GEORGY, ANNA]), "1"),
            &hint(&people(&[GEORGY]), "0"),
            &hint(&people(&[GEORGY, again]), "1"),
            &hint(&people(&[GEORGY, again, screen]), "2"),
            &hint(unmarked, "1"),
        ]);
        let names: Vec<(&str, bool)> = page
            .participants
            .iter()
            .map(|p| (p.name.as_str(), p.is_self))
            .collect();
        assert_eq!(names, [("Georgy", true), ("Anna", false)]);
        assert_eq!(page.only_other.as_deref(), Some("Anna"));
    }

    #[test]
    fn only_a_call_of_two_names_the_other_person() {
        let only = |lines: &[String]| {
            let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
            read(&lines).only_other
        };
        let both = hint(&people(&[GEORGY, ANNA]), "1");
        let alone = hint(GEORGY, "0");
        for (why, lines) in [
            ("all the time", vec![both.clone()]),
            (
                "a shared screen in front hides her for a while",
                vec![alone.clone(), both.clone(), hint(GEORGY, "1")],
            ),
            (
                "a window too small for names",
                vec![
                    both.clone(),
                    hint(
                        &people(&[
                            r#"{"id":"d/1","name":"","is_self":false}"#,
                            r#"{"id":"d/2","name":"","is_self":false}"#,
                        ]),
                        "1",
                    ),
                ],
            ),
            (
                "the user's own name can't be used",
                vec![hint(
                    &people(&[r#"{"id":"d/1","name":"","is_self":true}"#, ANNA]),
                    "1",
                )],
            ),
        ] {
            assert_eq!(only(&lines).as_deref(), Some("Anna"), "{why}");
        }
        let boris = r#"{"id":"d/5","name":"Boris","is_self":false}"#;
        for (why, lines) in [
            ("nobody else came", vec![alone.clone()]),
            (
                "a third person the page never showed",
                vec![both.clone(), hint(&people(&[GEORGY, ANNA]), "2")],
            ),
            (
                "the page doesn't say how many there are",
                vec![both.clone(), both.replace(r#","others":1"#, "")],
            ),
            (
                "two people, one after the other",
                vec![
                    both.clone(),
                    alone.clone(),
                    hint(&people(&[GEORGY, boris]), "1"),
                ],
            ),
            (
                "somebody without a usable name after Anna",
                vec![both.clone(), alone.clone(), hint(GEORGY, "1")],
            ),
            (
                "somebody without a usable name right after Anna",
                vec![both.clone(), hint(&people(&[GEORGY, UNNAMED]), "1")],
            ),
            (
                "somebody without a usable name before Anna",
                vec![hint(GEORGY, "1"), alone.clone(), both.clone()],
            ),
            (
                "another Georgy, and Anna",
                vec![hint(
                    &people(&[
                        GEORGY,
                        r#"{"id":"d/6","name":"Georgy","is_self":false}"#,
                        ANNA,
                    ]),
                    "2",
                )],
            ),
            (
                "the one it names may be the user",
                vec![hint(r#"{"id":"d/1","name":"Georgy","is_self":false}"#, "1")],
            ),
            (
                "the one it names is the user on a device nothing marks",
                vec![hint(
                    &people(&[
                        r#"{"id":"minimized","name":"Georgy","is_self":true}"#,
                        r#"{"id":"d/1","name":"Georgy","is_self":false}"#,
                    ]),
                    "1",
                )],
            ),
        ] {
            assert_eq!(only(&lines), None, "{why}");
        }
    }

    #[test]
    fn remote_voices_stay_others_when_somebody_may_be_hidden() {
        // Anna was in front the whole call, the third person never shown.
        let page = read(&[&hint(&people(&[GEORGY, ANNA]), "2")]);
        let segments = [seg(0, 1000, ME), seg(1000, 2000, REMOTE)];
        let names = attribute(&segments, None, &page);
        assert_eq!(names[ME].name, "Georgy");
        assert_eq!(names[REMOTE].name, "Others");
    }
}
