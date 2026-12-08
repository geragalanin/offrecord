//! Puts two independently clocked mono sources (microphone, call app) side by
//! side as one 48 kHz stereo stream: left = microphone, right = call app, the
//! layout `finalize` expects.
//!
//! Every block carries the host time of its first sample. Blocks are placed
//! where their timestamp says, so the channels stay aligned even when a
//! device starts late, stalls, switches, or its clock drifts: small jitter is
//! ignored, larger differences are fixed by inserting silence or dropping the
//! overlap. Sources that deliver nothing are filled with silence once they are
//! `latency` behind, so one stalled device never holds up the other.

use std::collections::VecDeque;

/// Output sample rate.
pub const RATE: u32 = 48_000;

pub const MIC: usize = 0;
pub const REMOTE: usize = 1;

/// Mono samples whose first sample was captured at `host_ns`.
#[derive(Debug, Clone)]
pub struct Block {
    pub host_ns: u64,
    pub rate: f64,
    pub samples: Vec<f32>,
}

/// Converts a duration in nanoseconds to output frames.
pub fn ns_to_frames(ns: u64) -> u64 {
    (u128::from(ns) * u128::from(RATE) / 1_000_000_000) as u64
}

pub fn frames_to_ns(frames: u64) -> u64 {
    (u128::from(frames) * 1_000_000_000 / u128::from(RATE)) as u64
}

/// Linear-interpolation resampler that keeps its phase across blocks.
#[derive(Debug, Clone, Default)]
struct Resampler {
    /// Read position relative to the current block; -1 is `prev`.
    pos: f64,
    prev: Option<f32>,
}

impl Resampler {
    fn reset(&mut self) {
        *self = Self::default();
    }

    fn process(&mut self, input: &[f32], from_rate: f64, out: &mut Vec<f32>) {
        if input.is_empty() {
            return;
        }
        if (from_rate - f64::from(RATE)).abs() < 0.5 || from_rate <= 0.0 {
            out.extend_from_slice(input);
            self.prev = input.last().copied();
            self.pos = 0.0;
            return;
        }
        let step = from_rate / f64::from(RATE);
        let prev = match self.prev {
            Some(p) => p,
            None => {
                self.pos = -1.0;
                input[0]
            }
        };
        let at = |i: isize| -> f32 { if i < 0 { prev } else { input[i as usize] } };
        let last = input.len() as isize - 1;
        loop {
            let i = self.pos.floor() as isize;
            if i + 1 > last {
                break;
            }
            let frac = (self.pos - i as f64) as f32;
            let (a, b) = (at(i), at(i + 1));
            out.push(a + (b - a) * frac);
            self.pos += step;
        }
        self.pos -= input.len() as f64;
        self.prev = input.last().copied();
    }
}

#[derive(Debug, Default)]
struct Track {
    /// Samples for frames `[emitted, next)`.
    buf: VecDeque<f32>,
    next: u64,
    started: bool,
    resampler: Resampler,
    scratch: Vec<f32>,
    /// Peak level of the samples drained last, 0..=1.
    peak: f32,
}

#[derive(Debug)]
pub struct Mixer {
    start_ns: u64,
    emitted: u64,
    tolerance: u64,
    latency: u64,
    tracks: [Track; 2],
}

impl Mixer {
    /// `start_ns` is the host time of frame 0. Timing differences up to
    /// `tolerance_ms` are treated as jitter.
    pub fn new(start_ns: u64, tolerance_ms: u64, latency_ms: u64) -> Self {
        Self {
            start_ns,
            emitted: 0,
            tolerance: u64::from(RATE) * tolerance_ms / 1000,
            latency: u64::from(RATE) * latency_ms / 1000,
            tracks: Default::default(),
        }
    }

    pub fn start_ns(&self) -> u64 {
        self.start_ns
    }

    /// Frames written out so far.
    pub fn emitted(&self) -> u64 {
        self.emitted
    }

    /// Peak level of each channel over the last drained stretch.
    pub fn peaks(&self) -> [f32; 2] {
        [self.tracks[0].peak, self.tracks[1].peak]
    }

    /// Adds a block for `channel` (`MIC` or `REMOTE`).
    pub fn push(&mut self, channel: usize, block: &Block) {
        let emitted = self.emitted;
        let tolerance = self.tolerance;
        let target = block.host_ns.checked_sub(self.start_ns).map(ns_to_frames);
        let t = &mut self.tracks[channel];
        // Where the block belongs; blocks from before the start are clipped.
        let (pos, skip_src) = match target {
            Some(p) => (p, 0usize),
            None => {
                let early = ns_to_frames(self.start_ns - block.host_ns);
                let src_skip = (early as f64 * block.rate / f64::from(RATE)).ceil() as usize;
                if src_skip >= block.samples.len() {
                    return;
                }
                (0, src_skip)
            }
        };
        let in_sync = t.started && pos.abs_diff(t.next) <= tolerance;
        if !in_sync {
            t.resampler.reset();
        }
        let mut out = std::mem::take(&mut t.scratch);
        out.clear();
        t.resampler
            .process(&block.samples[skip_src..], block.rate, &mut out);

        let mut drop = 0usize;
        if !in_sync {
            if pos > t.next {
                let gap = (pos - t.next) as usize;
                t.buf.extend(std::iter::repeat_n(0.0, gap));
                t.next = pos;
            } else {
                // Overlaps what is already there (late or repeated data).
                drop = (t.next - pos) as usize;
            }
            t.started = true;
        }
        if drop < out.len() {
            t.buf.extend(&out[drop..]);
            t.next += (out.len() - drop) as u64;
        }
        // Never keep frames that were already written out.
        if t.next < emitted {
            t.buf.clear();
            t.next = emitted;
        }
        t.scratch = out;
    }

    /// Interleaved stereo frames up to `up_to` (exclusive). Channels without
    /// data there are filled with silence.
    pub fn drain_to(&mut self, up_to: u64, out: &mut Vec<f32>) {
        if up_to <= self.emitted {
            return;
        }
        let n = (up_to - self.emitted) as usize;
        for t in &mut self.tracks {
            if t.next < up_to {
                t.buf
                    .extend(std::iter::repeat_n(0.0, (up_to - t.next) as usize));
                t.next = up_to;
            }
            t.peak = t.buf.iter().take(n).fold(0.0f32, |m, s| m.max(s.abs()));
        }
        out.reserve(n * 2);
        let [l, r] = &mut self.tracks;
        for (a, b) in l.buf.drain(..n).zip(r.buf.drain(..n)) {
            out.push(a);
            out.push(b);
        }
        self.emitted = up_to;
    }

    /// Output frame index of the host time `now_ns`.
    pub fn frames_at(&self, now_ns: u64) -> u64 {
        ns_to_frames(now_ns.saturating_sub(self.start_ns))
    }

    /// Writes everything that is `latency` behind `now_ns`.
    pub fn drain_until(&mut self, now_ns: u64, out: &mut Vec<f32>) {
        let now = self.frames_at(now_ns);
        self.drain_to(now.saturating_sub(self.latency), out);
    }

    /// Writes everything that arrived (at the end of a recording).
    pub fn finish(&mut self, out: &mut Vec<f32>) {
        let end = self.tracks.iter().map(|t| t.next).max().unwrap_or(0);
        self.drain_to(end, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: u64 = 1_000_000;

    fn block(at_ms: u64, rate: f64, n: usize, value: f32) -> Block {
        Block {
            host_ns: at_ms * MS,
            rate,
            samples: vec![value; n],
        }
    }

    fn split(out: &[f32]) -> (Vec<f32>, Vec<f32>) {
        (
            out.iter().step_by(2).copied().collect(),
            out.iter().skip(1).step_by(2).copied().collect(),
        )
    }

    #[test]
    fn channels_line_up_by_timestamp() {
        let mut m = Mixer::new(1_000 * MS, 20, 100);
        // The call app starts 100 ms after the microphone.
        m.push(MIC, &block(1_000, 48_000.0, 4_800, 0.5));
        m.push(MIC, &block(1_100, 48_000.0, 4_800, 0.5));
        m.push(REMOTE, &block(1_100, 48_000.0, 4_800, -0.25));
        let mut out = Vec::new();
        m.finish(&mut out);
        let (l, r) = split(&out);
        assert_eq!(l.len(), 9_600);
        assert!(l.iter().all(|&s| s == 0.5));
        assert!(r[..4_800].iter().all(|&s| s == 0.0));
        assert!(r[4_800..].iter().all(|&s| s == -0.25));
    }

    #[test]
    fn small_jitter_is_ignored_and_gaps_are_filled() {
        let mut m = Mixer::new(0, 20, 100);
        m.push(MIC, &block(0, 48_000.0, 480, 1.0));
        // 5 ms late: jitter, appended right after.
        m.push(MIC, &block(15, 48_000.0, 480, 1.0));
        // 200 ms later: a real gap, filled with silence.
        m.push(MIC, &block(220, 48_000.0, 480, 1.0));
        let mut out = Vec::new();
        m.finish(&mut out);
        let (l, _) = split(&out);
        assert!(l[..960].iter().all(|&s| s == 1.0));
        assert!(l[960..10_560].iter().all(|&s| s == 0.0));
        assert!(l[10_560..].iter().all(|&s| s == 1.0));
        assert_eq!(l.len(), 10_560 + 480);
    }

    #[test]
    fn overlapping_data_is_dropped() {
        let mut m = Mixer::new(0, 10, 100);
        m.push(MIC, &block(0, 48_000.0, 4_800, 1.0));
        // Claims to start at 50 ms but 100 ms are already there.
        m.push(MIC, &block(50, 48_000.0, 4_800, 2.0));
        let mut out = Vec::new();
        m.finish(&mut out);
        let (l, _) = split(&out);
        assert_eq!(l.len(), 2_400 + 4_800);
        assert!(l[..4_800].iter().all(|&s| s == 1.0));
        assert!(l[4_800..].iter().all(|&s| s == 2.0));
    }

    #[test]
    fn stalled_source_does_not_hold_up_the_other() {
        let mut m = Mixer::new(0, 20, 100);
        m.push(REMOTE, &block(0, 48_000.0, 48_000, 0.1));
        let mut out = Vec::new();
        // At 1 s, everything up to 900 ms is written; the silent mic is padded.
        m.drain_until(1_000 * MS, &mut out);
        assert_eq!(out.len(), 2 * 43_200);
        assert_eq!(m.peaks()[MIC], 0.0);
        assert!((m.peaks()[REMOTE] - 0.1).abs() < 1e-6);
        // Late mic data for frames already written is dropped, newer data kept.
        m.push(MIC, &block(800, 48_000.0, 9_600, 0.7));
        out.clear();
        m.finish(&mut out);
        let (l, r) = split(&out);
        assert_eq!(l.len(), 4_800);
        assert!(l.iter().all(|&s| s == 0.7));
        assert!(r.iter().all(|&s| s == 0.1));
    }

    #[test]
    fn resamples_other_rates_without_losing_time() {
        let mut m = Mixer::new(0, 20, 100);
        // One second of 24 kHz audio in 10 ms blocks, as AirPods deliver it.
        for i in 0..100u64 {
            m.push(MIC, &block(i * 10, 24_000.0, 240, 0.3));
        }
        // And 44.1 kHz on the other side.
        for i in 0..100u64 {
            m.push(REMOTE, &block(i * 10, 44_100.0, 441, -0.3));
        }
        let mut out = Vec::new();
        m.finish(&mut out);
        let frames = out.len() / 2;
        assert!((47_900..=48_010).contains(&frames), "{frames} frames");
        let (l, r) = split(&out);
        assert!(l[..47_000].iter().all(|&s| (s - 0.3).abs() < 1e-5));
        assert!(r[..47_000].iter().all(|&s| (s + 0.3).abs() < 1e-5));
    }

    #[test]
    fn clock_drift_is_corrected() {
        let mut m = Mixer::new(0, 20, 100);
        // A microphone whose clock runs 0.1% fast: it delivers 1001 frames per
        // 1000 frames of real time. After 60 s it is 60 ms ahead.
        let mut at_ns = 0u64;
        for _ in 0..6_000 {
            m.push(
                MIC,
                &Block {
                    host_ns: at_ns,
                    rate: 48_000.0,
                    samples: vec![0.2; 481],
                },
            );
            at_ns += 10 * MS;
        }
        let mut out = Vec::new();
        m.finish(&mut out);
        let frames = (out.len() / 2) as i64;
        // Stays within the tolerance of real time instead of running 60 ms long.
        assert!((frames - 2_880_000).abs() <= 960 + 481, "{frames}");
    }

    #[test]
    fn blocks_before_the_start_are_clipped() {
        let mut m = Mixer::new(100 * MS, 20, 100);
        m.push(MIC, &block(50, 48_000.0, 4_800, 1.0));
        let mut out = Vec::new();
        m.finish(&mut out);
        assert_eq!(out.len() / 2, 2_400);
    }
}
