//! Finds who speaks when from loudness alone, for transcription models that
//! return text without times or speakers.
//!
//! Every line of a transcript needs a time, so the recording goes to such a
//! model one stretch of speech at a time, and the stretch's time becomes the
//! line's. In a recorded call the microphone and the meeting are separate
//! tracks, which also tells the user's lines from everyone else's.
//!
//! The microphone hears the others too when the user has no headphones. How
//! loud that echo is against the meeting track is measured in the recording
//! itself, and only what is clearly louder counts as the user.
//!
//! Loudness comes from [`crate::audio::loudness_envelope`], one value per
//! [`FRAME_MS`].

use crate::attribution::ME_THRESHOLD;
use crate::audio::{FRAME_MS, PartRange};

/// One line to transcribe: a stretch where one side of the call speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Line {
    /// When the speech starts and ends.
    pub start_ms: u64,
    pub end_ms: u64,
    /// What to send: the speech with a little room around it, so that quiet
    /// first and last sounds are not cut off.
    pub audio: PartRange,
}

/// Level below which a frame is silence however quiet the recording is.
const MIN_LEVEL: f32 = 0.002;
/// Speech stands out this much from the recording's quiet moments...
const OVER_NOISE: f32 = 3.0;
/// ...but a frame this close to its loudest ones counts in any case (a
/// recording that is never quiet).
const NEAR_LOUDEST: f32 = 0.3;
/// Steady noise (a fan, a street) reaches 1.5 to 2 times its own quiet level,
/// as measured; in a call nothing below that counts.
const NOISE_PEAK: f32 = 2.0;
/// How far over its usual level an echo may go and still be an echo.
const OVER_ECHO: f32 = 2.5;
/// An echo follows the meeting track: its ratio to it stays within this
/// factor (2 to 4 as measured, with a room's reverb). Anything that varies
/// more is somebody talking.
const ECHO_SPREAD: f32 = 6.0;
/// The echo of a sound arrives up to this much later.
const ECHO_TAIL_FRAMES: usize = 6;
/// Pauses within a word or between two.
const WORD_GAP_FRAMES: usize = 5;
/// A sound shorter than this is a click or a knock, not a word.
const MIN_SPEECH_FRAMES: usize = 4;
/// A longer pause starts a new line.
const PAUSE_MS: u64 = 1_000;
/// Long enough for the other side's answer to fit: a pause with one in it
/// also starts a new line, so question and answer stay in order.
const TURN_MS: u64 = 300;
/// An answer may begin this long before the question ends.
const EARLY_ANSWER_MS: u64 = 500;
/// A line this long ends at the next pause of [`TURN_MS`].
const SOFT_MAX_MS: u64 = 20_000;
/// Speech without any pause is cut at its quietest moment.
const HARD_MAX_MS: u64 = 45_000;
/// No cut leaves a piece shorter than this.
const MIN_PIECE_MS: u64 = 1_000;
/// Room around the speech that is sent.
const ROOM_MS: u64 = 250;

const FRAME: usize = FRAME_MS as usize;

/// Frame numbers, end not included.
type Span = (usize, usize);

/// The lines of a recording with one track.
pub fn lines(levels: &[f32]) -> Vec<Line> {
    let talk = bursts(&louder_than(levels, threshold(levels)));
    to_lines(&talk, &[], levels)
}

/// The user's lines and everyone else's, from the two tracks of a call.
pub fn call_lines(mic: &[f32], remote: &[f32]) -> (Vec<Line>, Vec<Line>) {
    let others = louder_than(remote, call_threshold(remote));
    let user = own_voice(mic, remote, &others);
    let (user, others) = (bursts(&user), bursts(&others));
    (
        to_lines(&user, &others, mic),
        to_lines(&others, &user, remote),
    )
}

fn louder_than(levels: &[f32], level: f32) -> Vec<bool> {
    levels.iter().map(|v| *v >= level).collect()
}

/// The level that tells speech from the background of this recording.
fn threshold(levels: &[f32]) -> f32 {
    let (quiet, loud) = range(levels);
    (quiet * OVER_NOISE).min(loud * NEAR_LOUDEST).max(MIN_LEVEL)
}

/// The same for one track of a call, where someone may listen all along next
/// to a fan: never so low that the fan itself counts. (A recording with one
/// track was made to hear something, so there it is sent rather than lost.)
fn call_threshold(levels: &[f32]) -> f32 {
    threshold(levels).max(range(levels).0 * NOISE_PEAK)
}

/// How loud the recording is when it is quiet and when it is loudest.
/// Digital silence (a muted microphone) says nothing about either.
fn range(levels: &[f32]) -> (f32, f32) {
    let mut sorted: Vec<f32> = levels.iter().copied().filter(|v| *v > 1e-5).collect();
    if sorted.is_empty() {
        return (0.0, 0.0);
    }
    sorted.sort_by(f32::total_cmp);
    // The loudest five seconds, not a share of the recording: someone may
    // say a few words in an hour.
    let loud = sorted[sorted.len() - 1 - (sorted.len() / 20).min(100)];
    (sorted[sorted.len() / 10], loud)
}

/// Frames where the microphone hears the user and not just an echo of the
/// others.
fn own_voice(mic: &[f32], remote: &[f32], others: &[bool]) -> Vec<bool> {
    let around = |i: usize| -> f32 {
        let from = i.saturating_sub(ECHO_TAIL_FRAMES).min(remote.len());
        let to = (i + 2).min(remote.len());
        remote[from..to].iter().copied().fold(0.0, f32::max)
    };
    // While the others talk the user mostly listens, so the usual ratio of
    // the two tracks then is the echo's.
    let mut ratios: Vec<f32> = mic
        .iter()
        .enumerate()
        .filter(|(i, _)| others.get(*i).copied().unwrap_or(false))
        .map(|(i, m)| m / around(i).max(f32::MIN_POSITIVE))
        .collect();
    ratios.sort_by(f32::total_cmp);
    let at = |share: usize| ratios.get(ratios.len() * share / 10).copied();
    let echo = at(5).unwrap_or(0.0);
    let mut needed = echo * OVER_ECHO;
    if at(8).unwrap_or(0.0) > at(2).unwrap_or(0.0) * ECHO_SPREAD {
        // That was not only an echo, the user talks over the others a lot:
        // no stricter than what tells the user's voice elsewhere.
        needed = needed.min(ME_THRESHOLD / (1.0 - ME_THRESHOLD));
    }
    let level = call_threshold(mic);
    mic.iter()
        .enumerate()
        .map(|(i, m)| *m >= level && *m > needed * around(i))
        .collect()
}

/// Runs of speech with the short gaps inside them closed and clicks left out.
fn bursts(talking: &[bool]) -> Vec<Span> {
    // (start, end, frames of sound)
    let mut runs: Vec<(usize, usize, usize)> = Vec::new();
    for (i, on) in talking.iter().enumerate() {
        if !on {
            continue;
        }
        match runs.last_mut() {
            Some(r) if i - r.1 <= WORD_GAP_FRAMES => {
                r.1 = i + 1;
                r.2 += 1;
            }
            _ => runs.push((i, i + 1, 1)),
        }
    }
    runs.into_iter()
        .filter(|r| r.2 >= MIN_SPEECH_FRAMES)
        .map(|r| (r.0, r.1))
        .collect()
}

fn ms(frame: usize) -> u64 {
    (frame * FRAME) as u64
}

/// Joins one side's bursts into lines. `other` are the other side's bursts,
/// `levels` the loudness of this side's track.
fn to_lines(talk: &[Span], other: &[Span], levels: &[f32]) -> Vec<Line> {
    let mut spans: Vec<Span> = Vec::new();
    for &(start, end) in talk {
        if let Some(line) = spans.last_mut() {
            let pause = ms(start - line.1);
            let answered = other
                .iter()
                .any(|o| ms(o.0) + EARLY_ANSWER_MS >= ms(line.1) && o.0 < start && o.1 > line.1);
            let goes_on = pause < TURN_MS
                || (pause < PAUSE_MS && !answered && ms(end - line.0) <= SOFT_MAX_MS);
            if goes_on {
                line.1 = end;
                continue;
            }
        }
        spans.push((start, end));
    }
    let spans: Vec<Span> = spans
        .into_iter()
        .flat_map(|s| cut_long(s, levels))
        .collect();
    let total = ms(levels.len());
    spans
        .iter()
        .enumerate()
        .map(|(i, &(start, end))| {
            // Room never reaches into the neighboring line's speech.
            let before = i.checked_sub(1).map_or(0, |p| spans[p].1);
            let after = spans.get(i + 1).map_or(levels.len(), |n| n.0);
            Line {
                start_ms: ms(start),
                end_ms: ms(end),
                audio: PartRange {
                    start_ms: ms(start).saturating_sub(ROOM_MS).max(ms(before)),
                    end_ms: (ms(end) + ROOM_MS).min(ms(after)).min(total),
                },
            }
        })
        .collect()
}

/// Cuts speech that goes on for too long without a pause, each time at the
/// quietest moment of the second half of what a line may hold.
fn cut_long(span: Span, levels: &[f32]) -> Vec<Span> {
    let max = (HARD_MAX_MS as usize) / FRAME;
    let least = (MIN_PIECE_MS as usize) / FRAME;
    let (mut start, end) = span;
    let mut out = Vec::new();
    while end - start > max {
        let cut = (start + max / 2..(start + max).min(end - least))
            .min_by(|a, b| quietness(levels, *a).total_cmp(&quietness(levels, *b)))
            .unwrap_or(start + max);
        out.push((start, cut));
        start = cut;
    }
    out.push((start, end));
    out
}

/// Loudness around a frame (a quarter of a second).
fn quietness(levels: &[f32], at: usize) -> f32 {
    let from = at.saturating_sub(2).min(levels.len());
    let to = (at + 3).min(levels.len());
    levels[from..to].iter().sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A track of `secs` seconds, quiet except for (from, to, level) in ms,
    /// where the level drops between syllables as it does in speech.
    fn track(secs: u64, quiet: f32, sounds: &[(u64, u64, f32)]) -> Vec<f32> {
        (0..secs * 1000 / FRAME_MS)
            .map(|i| {
                let t = i * FRAME_MS;
                sounds
                    .iter()
                    .filter(|(a, b, _)| t >= *a && t < *b)
                    .map(|(a, b, level)| {
                        let dip = (t - a) / FRAME_MS % 5 == 2 && t + FRAME_MS < *b;
                        if dip { level * 0.1 } else { *level }
                    })
                    .fold(quiet, f32::max)
            })
            .collect()
    }

    fn times(lines: &[Line]) -> Vec<(u64, u64)> {
        lines.iter().map(|l| (l.start_ms, l.end_ms)).collect()
    }

    #[test]
    fn a_pause_starts_a_new_line() {
        // A breath inside a sentence (0.6 s), then a real pause (2 s).
        let t = track(
            12,
            0.001,
            &[(1000, 3000, 0.2), (3600, 5000, 0.1), (7000, 8000, 0.2)],
        );
        let l = lines(&t);
        assert_eq!(times(&l), [(1000, 5000), (7000, 8000)]);
        // A little room around the speech is sent too.
        assert_eq!(
            l[0].audio,
            PartRange {
                start_ms: 750,
                end_ms: 5250
            }
        );
    }

    #[test]
    fn silence_clicks_and_steady_noise_are_not_speech() {
        assert!(lines(&[]).is_empty());
        assert!(lines(&track(10, 0.0, &[])).is_empty());
        assert!(lines(&track(10, 0.001, &[])).is_empty());
        // A knock on the desk.
        assert!(lines(&track(10, 0.001, &[(5000, 5100, 0.5)])).is_empty());
    }

    #[test]
    fn someone_who_listens_next_to_a_fan_says_nothing() {
        // Louder than quiet speech elsewhere would be, for a whole call.
        let fan: Vec<f32> = (0..60 * 20)
            .map(|i| 0.01 + 0.001 * (i % 7) as f32)
            .collect();
        let remote = track(60, 0.0, &[(1000, 5000, 0.2)]);
        assert!(call_lines(&fan, &remote).0.is_empty());
        // The only words they say are still found.
        let mut spoke = fan.clone();
        spoke[400..440].fill(0.2);
        assert_eq!(times(&call_lines(&spoke, &remote).0), [(20_000, 22_000)]);
        // Neither the others from the laptop's speakers, a little over the
        // fan, nor the click of a key now and then make the fan count.
        let mut busy = fan.clone();
        for i in 20..100 {
            busy[i + 2] = busy[i + 2].max(remote[i] * 0.18);
        }
        assert!(call_lines(&busy, &remote).0.is_empty());
        for i in (200..1100).step_by(20) {
            busy[i] = 0.04;
        }
        assert!(call_lines(&busy, &remote).0.is_empty());
        // An imported file that sounds like this is sent: it was recorded
        // for something.
        assert_eq!(lines(&fan).last().unwrap().end_ms, 60_000);
    }

    #[test]
    fn a_few_quiet_words_in_a_long_recording_are_found() {
        let t = track(3600, 0.0005, &[(1_800_000, 1_800_600, 0.01)]);
        assert_eq!(times(&lines(&t)), [(1_800_000, 1_800_600)]);
    }

    #[test]
    fn a_recording_that_is_never_quiet_is_sent_whole() {
        // Music under everything: nothing may be lost, however it is cut.
        let t = track(100, 0.1, &[(0, 50_000, 0.15)]);
        let l = lines(&t);
        assert_eq!(l.first().unwrap().start_ms, 0);
        assert_eq!(l.last().unwrap().end_ms, 100_000);
        assert!(l.windows(2).all(|w| w[0].end_ms == w[1].start_ms));
        assert!(l.iter().all(|l| l.end_ms - l.start_ms <= HARD_MAX_MS));
        // Nothing is sent twice.
        assert!(
            l.windows(2)
                .all(|w| w[0].audio.end_ms <= w[1].audio.start_ms)
        );
    }

    #[test]
    fn long_speech_ends_at_short_pauses_or_its_quietest_moment() {
        // 0.5 s breaths every 8 s: the line ends at the one after 20 s.
        let talk: Vec<(u64, u64, f32)> = (0..5).map(|i| (i * 8500, i * 8500 + 8000, 0.2)).collect();
        let l = lines(&track(45, 0.001, &talk));
        assert_eq!(times(&l), [(0, 16_500), (17_000, 33_500), (34_000, 42_000)]);

        // A minute without a pause, a little quieter at 0:31.
        let mut t = track(60, 0.2, &[]);
        t[620..625].fill(0.12);
        let l = lines(&t);
        assert_eq!(l.len(), 2);
        assert!((31_000..31_250).contains(&l[0].end_ms), "{:?}", l[0]);

        // Just over the limit: no scrap of a tenth of a second at the end.
        let l = lines(&vec![0.2; 901]);
        assert_eq!(l.len(), 2);
        assert!(l.iter().all(|l| l.end_ms - l.start_ms >= MIN_PIECE_MS));
    }

    #[test]
    fn question_and_answer_stay_in_order() {
        // "Did you send it?" "Yes." "Great." with 0.7 s between the user's
        // two lines: the answer in it keeps them apart.
        let mic = track(6, 0.0005, &[(500, 2000, 0.2), (2700, 3300, 0.2)]);
        let remote = track(6, 0.0, &[(2150, 2500, 0.2)]);
        let (user, others) = call_lines(&mic, &remote);
        assert_eq!(times(&user), [(500, 2000), (2700, 3300)]);
        assert_eq!(times(&others), [(2150, 2500)]);
        // An answer that comes in on the question's last sound.
        let early = track(6, 0.0, &[(1950, 2500, 0.2)]);
        let (user, _) = call_lines(&mic, &early);
        assert_eq!(times(&user), [(500, 2000), (2700, 3300)]);
        // Nobody answered: one line.
        let (user, _) = call_lines(&mic, &track(6, 0.0, &[]));
        assert_eq!(times(&user), [(500, 3300)]);
    }

    #[test]
    fn the_others_heard_from_the_speakers_are_not_the_user() {
        // No headphones: the microphone hears the others at a third of
        // their level, 100 ms late. The user talks once over them.
        let remote = track(60, 0.0, &[(1000, 20_000, 0.2), (30_000, 50_000, 0.1)]);
        let mut mic = track(
            60,
            0.0008,
            &[(24_000, 27_000, 0.15), (40_000, 41_000, 0.15)],
        );
        for i in 2..mic.len() {
            mic[i] = mic[i].max(remote[i - 2] * 0.35);
        }
        let (user, others) = call_lines(&mic, &remote);
        assert_eq!(times(&user), [(24_000, 27_000), (40_000, 41_000)]);
        // Nor when the microphone turns them up louder than the call itself.
        let mut loud = track(60, 0.0008, &[(24_000, 27_000, 0.15)]);
        for i in 3..loud.len() {
            let room = (remote[i - 2] * 2.5).max(remote[i - 3] * 1.5);
            loud[i] = loud[i].max(room);
        }
        assert_eq!(times(&call_lines(&loud, &remote).0), [(24_000, 27_000)]);
        assert_eq!(
            others.iter().map(|l| l.end_ms - l.start_ms).sum::<u64>(),
            39_000
        );
    }

    #[test]
    fn the_user_is_heard_over_others_who_never_stop() {
        // Music on the call all the time, and the user talks through most of
        // it: what passes for the echo is the user, and still they count.
        let remote = track(60, 0.05, &[]);
        let mic = track(60, 0.001, &[(5000, 50_000, 0.2)]);
        let (user, _) = call_lines(&mic, &remote);
        assert_eq!(
            user.iter().map(|l| l.end_ms - l.start_ms).sum::<u64>(),
            45_000
        );
    }

    #[test]
    fn tracks_of_different_length_are_fine() {
        let mic = track(5, 0.001, &[(1000, 2000, 0.2)]);
        let remote = track(9, 0.0, &[(7000, 8000, 0.2)]);
        let (user, others) = call_lines(&mic, &remote);
        assert_eq!(times(&user), [(1000, 2000)]);
        assert_eq!(times(&others), [(7000, 8000)]);
        assert_eq!(call_lines(&remote, &[]).1, []);
    }
}
