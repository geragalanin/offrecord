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
/// An echo follows the others' syllables. How closely the microphone does (a
/// correlation, 1 at most) tells whether what it hears while they talk is
/// them...
const FOLLOWS: f32 = 0.6;
/// ...or somebody who talks on their own, the user.
const UNRELATED: f32 = 0.25;
/// Levels are compared by their logarithms: a few loud words of the user would
/// outweigh minutes of a quiet echo. This much is added first, so that the
/// noise between syllables doesn't count.
const LOG_FLOOR: f64 = 0.003;
/// Either takes ten seconds of the others' talk to say, so that a tap on their
/// line means nothing.
const ENOUGH_FRAMES: usize = 200;
/// What an echo stays under when the microphone is unrelated to the others.
const NO_ECHO: f32 = 0.3;
/// A microphone never hears the others this much louder than the call
/// itself. That is the user over the noise of a quiet line.
const LOUDEST_ECHO: f32 = 4.0;
/// The echo of a sound arrives up to this much later (0.4 s: wireless
/// speakers take their time).
const ECHO_TAIL_FRAMES: usize = 8;
/// The echo of a sound too short to be talk ("mm", a cup on the table) is no
/// longer than this.
const SHORT_ECHO_FRAMES: usize = 14;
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
    let level = call_threshold(remote);
    let others = bursts(&louder_than(remote, level));
    let user = bursts(&own_voice(mic, remote, &others, level));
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
/// others (`others` are their bursts, `level` is what counts as a sound on
/// their track).
///
/// The two mistakes are not alike: an echo taken for the user is a line too
/// many, the user taken for an echo is lost. So a sound is an echo only next
/// to the others' talk (a beat or a tap on their line is none), and a strict
/// limit needs proof.
fn own_voice(mic: &[f32], remote: &[f32], others: &[Span], level: f32) -> Vec<bool> {
    let around = |i: usize| -> f32 {
        let from = i.saturating_sub(ECHO_TAIL_FRAMES).min(remote.len());
        let to = (i + 2).min(remote.len());
        remote[from..to].iter().copied().fold(0.0, f32::max)
    };
    let ratios = others
        .iter()
        .flat_map(|&(start, end)| start..end.min(mic.len()))
        .map(|i| mic[i] / around(i).max(f32::MIN_POSITIVE))
        .collect();
    let needed = echo_limit(ratios, follows(mic, remote, others));
    let heard = call_threshold(mic);
    let mut own: Vec<bool> = mic.iter().map(|m| *m >= heard).collect();
    for &(start, end) in others {
        for i in start.saturating_sub(1)..(end + ECHO_TAIL_FRAMES).min(mic.len()) {
            let theirs = around(i);
            own[i] &= theirs < level || mic[i] > needed * theirs;
        }
    }
    // Their shortest sounds echo too, and a room makes them longer. A long
    // sound of the user is not an echo of a short one.
    let echo = |i: usize| {
        let theirs = around(i);
        theirs >= level && mic[i] <= needed * theirs
    };
    for (start, end) in bursts(&own) {
        let sound = (start..end).filter(|i| own[*i]);
        if end - start <= SHORT_ECHO_FRAMES && sound.clone().all(echo) {
            own[start..end].fill(false);
        }
    }
    own
}

/// How much louder than the others' track the microphone must be for the
/// user, from the ratio of the two while the others talk and how closely the
/// microphone follows them.
fn echo_limit(mut ratios: Vec<f32>, follows: f32) -> f32 {
    ratios.sort_by(f32::total_cmp);
    // The user mostly listens while the others talk, so the usual ratio is
    // the echo's.
    let echo = ratios.get(ratios.len() / 2).copied().unwrap_or(0.0);
    let needed = echo * OVER_ECHO;
    if ratios.len() >= ENOUGH_FRAMES && follows >= FOLLOWS && echo <= LOUDEST_ECHO {
        needed
    } else if ratios.len() >= ENOUGH_FRAMES && follows < UNRELATED {
        needed.min(NO_ECHO)
    } else {
        // No stricter than what tells the user's voice elsewhere.
        needed.min(ME_THRESHOLD / (1.0 - ME_THRESHOLD))
    }
}

/// How closely the microphone follows the others' track while they talk, at
/// the delay that fits best: near 1 for a plain echo, near 0 for someone who
/// talks on their own.
fn follows(mic: &[f32], remote: &[f32], others: &[Span]) -> f32 {
    let log = |level: f32| (level as f64 + LOG_FLOOR).ln();
    (0..=ECHO_TAIL_FRAMES)
        .map(|delay| {
            correlation(
                others
                    .iter()
                    .flat_map(move |&(start, end)| start + delay..end.min(mic.len()))
                    .map(move |i| (log(remote[i - delay]), log(mic[i]))),
            )
        })
        .fold(0.0, f32::max)
}

/// Pearson's correlation; 0 when either side never changes.
fn correlation(pairs: impl Iterator<Item = (f64, f64)>) -> f32 {
    let (mut n, mut x, mut y, mut xy, mut xx, mut yy) = (0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
    for (a, b) in pairs {
        n += 1.0;
        x += a;
        y += b;
        xy += a * b;
        xx += a * a;
        yy += b * b;
    }
    let spread = (n * xx - x * x) * (n * yy - y * y);
    if spread > f64::EPSILON {
        ((n * xy - x * y) / spread.sqrt()) as f32
    } else {
        0.0
    }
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

    /// Loudness of somebody who talks without end: words of different length
    /// and loudness, with short pauses. `seed` makes it another person.
    fn chatter(frames: usize, level: f32, mut seed: u32) -> Vec<f32> {
        let mut next = move || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 16) as f32 / 65_536.0
        };
        let mut out = Vec::with_capacity(frames);
        while out.len() < frames {
            let loud = level * (0.5 + next());
            out.extend((0..3 + (next() * 5.0) as usize).map(|_| loud * (0.7 + 0.3 * next())));
            out.extend((0..1 + (next() * 4.0) as usize).map(|_| level * 0.05));
        }
        out.truncate(frames);
        out
    }

    /// Share of `speech` (its loud frames) that `lines` send.
    fn sent(speech: &[f32], level: f32, lines: &[Line]) -> f32 {
        let loud = || (0..speech.len()).filter(|i| speech[*i] > level * 0.3);
        let covered = loud().filter(|i| {
            let t = ms(*i);
            let within = |l: &Line| t >= l.audio.start_ms && t < l.audio.end_ms;
            lines.iter().any(within)
        });
        covered.count() as f32 / loud().count() as f32
    }

    #[test]
    fn a_tap_on_a_quiet_line_does_not_silence_the_user() {
        // The user presents for five minutes; the others' line is open, with
        // a faint steady noise and one tap barely over it. Compared with the
        // user's voice at that moment, the noise would pass for their echo.
        let user = chatter(6000, 0.1, 1);
        for at in (100..5900).step_by(97) {
            let mut remote: Vec<f32> = (0..6000).map(|i| 0.003 + 0.0002 * (i % 5) as f32).collect();
            remote[at..at + 3].fill(0.008);
            let kept = sent(&user, 0.1, &call_lines(&user, &remote).0);
            assert!(kept > 0.99, "tap at {at}: {kept}");
        }
    }

    #[test]
    fn a_noisy_place_on_the_line_does_not_silence_the_user() {
        // In headphones, over voices in a cafe that never stop.
        let user = chatter(12_000, 0.1, 1);
        for (loud, seed) in [(0.03, 7), (0.06, 8), (0.1, 9)] {
            let remote = chatter(12_000, loud, seed);
            let kept = sent(&user, 0.1, &call_lines(&user, &remote).0);
            assert!(kept > 0.95, "cafe at {loud}: {kept}");
        }
    }

    #[test]
    fn following_the_others_tells_an_echo_from_a_voice() {
        let others = chatter(2000, 0.1, 1);
        let all = [(0, 2000)];
        let mut echo = vec![0.0; 2000];
        for i in 4..2000 {
            echo[i] = (others[i - 4] * 0.5).max(echo[i - 1] * 0.5);
        }
        assert!(follows(&echo, &others, &all) > 0.8);
        let user = chatter(2000, 0.1, 2);
        assert!(follows(&user, &others, &all) < UNRELATED);
        // Nothing to compare.
        assert_eq!(follows(&user, &others, &[]), 0.0);
        assert_eq!(follows(&[], &others, &all), 0.0);
        assert!(follows(&[0.1; 2000], &others, &all) < 0.01);
        // The limit is strict only with proof, and never for a few frames.
        let plain = |n| echo_limit(vec![2.0; n], 0.9);
        assert_eq!(plain(200), 5.0);
        assert!(plain(199) < 2.0);
        assert!(
            echo_limit(vec![6.0; 5000], 0.9) < 2.0,
            "too loud for an echo"
        );
        assert!(echo_limit(vec![2.0; 5000], 0.4) < 2.0);
        assert_eq!(echo_limit(vec![2.0; 5000], 0.1), NO_ECHO);
        assert_eq!(echo_limit(vec![], 0.0), 0.0);
    }

    #[test]
    fn a_loud_word_of_the_user_now_and_then_is_no_proof_against_an_echo() {
        // Ten minutes on a laptop's own speakers: the others talk, and the
        // user, ten times as loud as their echo, puts in a word every eight
        // seconds. Those few frames would outweigh all the others.
        let others = chatter(12_000, 0.08, 1);
        let words = chatter(12_000, 0.3, 2);
        let mut mic = vec![0.001; 12_000];
        for i in 3..mic.len() {
            mic[i] += (others[i - 2] * 0.35).max(others[i - 3] * 0.15);
            if i % 160 < 14 {
                mic[i] += words[i];
            }
        }
        let (user, _) = call_lines(&mic, &others);
        let sent_ms: u64 = user.iter().map(|l| l.end_ms - l.start_ms).sum();
        // 75 words of 0.7 s.
        assert!((35_000..75_000).contains(&sent_ms), "{sent_ms} ms");
    }

    #[test]
    fn a_beat_on_the_others_line_does_not_hide_the_user() {
        // A hammer twice a second on their side, no part of which is speech,
        // and the user is half as loud. The others say a few words.
        let user = chatter(2400, 0.05, 1);
        let mut remote: Vec<f32> = (0..2400)
            .map(|i| if i % 10 == 0 { 0.1 } else { 0.002 })
            .collect();
        let words = chatter(60, 0.1, 3);
        remote[1200..1260].copy_from_slice(&words);
        let kept = sent(&user, 0.05, &call_lines(&user, &remote).0);
        assert!(kept > 0.95, "{kept}");
    }

    #[test]
    fn the_echo_of_a_short_sound_is_not_the_user() {
        // Between the others' lines somebody on their side says "mm" or puts
        // down a cup, which takes the room a moment to swallow.
        let mut remote = vec![0.001; 2400];
        let talk = chatter(400, 0.1, 1);
        for start in [100, 900, 1700] {
            remote[start..start + 400].copy_from_slice(&talk);
        }
        let cups: Vec<usize> = [550, 650, 1350, 1450, 2150, 2250].into();
        for at in &cups {
            remote[*at..at + 3].fill(0.08);
        }
        let mut mic = vec![0.001; 2400];
        for i in 8..mic.len() {
            let fading = (0..6).map(|k| remote[i - 2 - k] * 0.3 * 0.5f32.powi(k as i32));
            mic[i] += fading.fold(0.0, f32::max);
        }
        assert_eq!(times(&call_lines(&mic, &remote).0), []);
        // The user's own short answer at that moment is louder.
        for at in &cups {
            mic[at + 1..at + 9].fill(0.15);
        }
        assert_eq!(call_lines(&mic, &remote).0.len(), cups.len());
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
