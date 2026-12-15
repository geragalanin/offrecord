//! Decides when to offer recording a call and when a recorded call ended.
//!
//! The detector is a pure state machine: the app polls which call apps are
//! using a microphone, feeds that in with the current time, and carries out
//! the returned [`Action`]s. Nothing here touches the OS, so every rule is
//! covered by unit tests.
//!
//! Per app:
//!
//! ```text
//!            in a call              still on after START_AFTER          after PROMPT_FOR
//!   (none) ───────────▶ Starting ───────────────────────────▶ Prompting ─────────────────▶ Offered
//!                          │ off                                 │ Record   │ Not now /     (small pill,
//!                          ▼                                     ▼          ▼ Don't ask     until the
//!                        (none)                              Recording    Quiet           call ends)
//!                                                                │
//!               off for END_AFTER in any phase ─▶ (none), Stop if Recording
//! ```
//!
//! The offer never disappears by itself while the call goes on. By default it
//! stays as it is until answered; with `shrink` it becomes a small pill after
//! `prompt_for_ms`. A call can also be recorded by hand
//! ([`Detector::record`]) in any phase, e.g. from the menu bar.

use std::collections::BTreeMap;

/// Timing rules, in milliseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timing {
    /// How long an app must use the microphone before it counts as a call
    /// (ignores short checks like a device test or a voice message).
    pub start_after_ms: u64,
    /// How long the full prompt stays up without an answer before it shrinks
    /// to a small "Record" pill.
    pub prompt_for_ms: u64,
    /// How long the microphone must stay off before the call counts as ended
    /// (rides out device switches).
    pub end_after_ms: u64,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            start_after_ms: 2_000,
            prompt_for_ms: 20_000,
            end_after_ms: 6_000,
        }
    }
}

/// What the app sees on one poll.
#[derive(Debug, Clone, Copy)]
pub struct Observation<'a> {
    pub now_ms: u64,
    /// Ids of call apps that are in a call right now (see
    /// [`crate::apps_in_call`]: recording from a microphone and playing).
    pub using_mic: &'a [&'static str],
    /// Call detection is turned on in Settings.
    pub enabled: bool,
    /// Apps the user asked not to be asked about ("Don't ask for Teams").
    pub ignored: &'a [String],
    /// Something else is being recorded (a Meet tab, or another call).
    pub busy: bool,
    /// Shrink an unanswered prompt to a small pill after `prompt_for_ms`
    /// (off: it stays until answered or the call ends).
    pub shrink: bool,
}

/// What the app should do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Offer to record this app's call.
    Prompt(&'static str),
    /// Nobody answered: shrink the offer to a small pill.
    Collapse(&'static str),
    /// Take the offer away (call ended, detection turned off, something
    /// else started recording).
    HidePrompt(&'static str),
    /// Start recording this app's call (the user said Record).
    Record(&'static str),
    /// The recorded call ended: stop recording.
    Stop(&'static str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// The microphone is on, but not long enough to call it a call.
    Starting { since_ms: u64 },
    /// The prompt is visible.
    Prompting { shown_at_ms: u64 },
    /// The prompt shrank to a small pill; still offered.
    Offered,
    /// Declined or ignored: stay quiet until this call ends.
    Quiet,
    /// Being recorded.
    Recording,
}

#[derive(Debug, Clone, Copy)]
struct Call {
    phase: Phase,
    last_active_ms: u64,
    /// Number of the recording when `phase` is `Recording`.
    take: u64,
}

#[derive(Debug, Default)]
pub struct Detector {
    timing: Timing,
    calls: BTreeMap<&'static str, Call>,
    /// How many recordings were asked for.
    takes: u64,
}

impl Detector {
    pub fn new(timing: Timing) -> Self {
        Self {
            timing,
            calls: BTreeMap::new(),
            takes: 0,
        }
    }

    /// Phase of the current call in `app`, if there is one.
    pub fn phase(&self, app: &str) -> Option<Phase> {
        self.calls.get(app).map(|c| c.phase)
    }

    /// The app whose call is being recorded, if any.
    pub fn recording(&self) -> Option<&'static str> {
        self.calls
            .iter()
            .find(|(_, c)| c.phase == Phase::Recording)
            .map(|(id, _)| *id)
    }

    /// Number of the recording going on, if any. Starting one can take minutes
    /// (a permission dialog waits for the user). A recording that began under
    /// another number by then is of a call that has ended: its
    /// [`Action::Stop`] is past, and nothing would ever stop it.
    pub fn take(&self) -> Option<u64> {
        self.calls
            .values()
            .find(|c| c.phase == Phase::Recording)
            .map(|c| c.take)
    }

    /// The app whose offer (prompt or pill) is visible, if any.
    pub fn prompting(&self) -> Option<&'static str> {
        self.calls
            .iter()
            .find(|(_, c)| c.phase.is_offer())
            .map(|(id, _)| *id)
    }

    /// An app that is in a call that could be recorded by hand.
    pub fn call_in_progress(&self) -> Option<&'static str> {
        if self.recording().is_some() {
            return None;
        }
        self.calls
            .iter()
            .find(|(_, c)| !matches!(c.phase, Phase::Starting { .. }))
            .map(|(id, _)| *id)
    }

    /// Feeds one poll and returns what to do.
    pub fn observe(&mut self, o: Observation<'_>) -> Vec<Action> {
        let t = self.timing;
        let mut actions = Vec::new();

        for &app in o.using_mic {
            self.calls
                .entry(app)
                .and_modify(|c| c.last_active_ms = o.now_ms)
                .or_insert(Call {
                    phase: Phase::Starting { since_ms: o.now_ms },
                    last_active_ms: o.now_ms,
                    take: 0,
                });
        }

        // Calls that ended.
        let ended: Vec<&'static str> = self
            .calls
            .iter()
            .filter(|(id, c)| {
                let active = o.using_mic.contains(id);
                match c.phase {
                    // A short check of the microphone is not a call.
                    Phase::Starting { .. } => !active,
                    _ => !active && o.now_ms.saturating_sub(c.last_active_ms) >= t.end_after_ms,
                }
            })
            .map(|(id, _)| *id)
            .collect();
        for id in ended {
            match self.calls.remove(id).map(|c| c.phase) {
                Some(Phase::Recording) => actions.push(Action::Stop(id)),
                Some(p) if p.is_offer() => actions.push(Action::HidePrompt(id)),
                _ => {}
            }
        }

        // Offers that are no longer wanted, and prompts nobody answered.
        let recording_other = self.recording().is_some();
        for (&id, call) in self.calls.iter_mut() {
            if !call.phase.is_offer() {
                continue;
            }
            let unwanted = !o.enabled || is_ignored(o.ignored, id) || o.busy;
            if unwanted || recording_other {
                call.phase = Phase::Quiet;
                actions.push(Action::HidePrompt(id));
            } else if let Phase::Prompting { shown_at_ms } = call.phase
                && o.shrink
                && o.now_ms.saturating_sub(shown_at_ms) >= t.prompt_for_ms
            {
                call.phase = Phase::Offered;
                actions.push(Action::Collapse(id));
            }
        }

        // Calls that have lasted long enough to offer recording. One prompt
        // at a time, and none while something is being recorded.
        let mut prompting = self.prompting().is_some();
        let blocked = o.busy || self.recording().is_some();
        for (&id, call) in self.calls.iter_mut() {
            let Phase::Starting { since_ms } = call.phase else {
                continue;
            };
            if o.now_ms.saturating_sub(since_ms) < t.start_after_ms {
                continue;
            }
            if !o.enabled || is_ignored(o.ignored, id) {
                call.phase = Phase::Quiet;
            } else if !blocked && !prompting {
                call.phase = Phase::Prompting {
                    shown_at_ms: o.now_ms,
                };
                prompting = true;
                actions.push(Action::Prompt(id));
            }
            // Otherwise wait: the prompt appears once the other recording or
            // prompt is gone, if this call is still going.
        }
        actions
    }

    /// The user chose Record (in the prompt or a menu).
    pub fn record(&mut self, app: &str) -> Option<Action> {
        if self.recording().is_some() {
            return None;
        }
        let (&id, call) = self.calls.iter_mut().find(|(id, _)| **id == app)?;
        self.takes += 1;
        call.phase = Phase::Recording;
        call.take = self.takes;
        Some(Action::Record(id))
    }

    /// The user chose Not now or Don't ask: quiet until this call ends.
    pub fn dismiss(&mut self, app: &str) -> Option<Action> {
        let (&id, call) = self.calls.iter_mut().find(|(id, _)| **id == app)?;
        let was_prompting = call.phase.is_offer();
        if call.phase != Phase::Recording {
            call.phase = Phase::Quiet;
        }
        was_prompting.then_some(Action::HidePrompt(id))
    }

    /// The recording stopped for another reason than the call ending (Stop
    /// pressed, or it failed): do not offer it again during this call.
    pub fn recording_stopped(&mut self, app: &str) {
        if let Some(call) = self.calls.get_mut(app)
            && call.phase == Phase::Recording
        {
            call.phase = Phase::Quiet;
        }
    }
}

impl Phase {
    /// The prompt or the small pill is showing.
    pub fn is_offer(self) -> bool {
        matches!(self, Self::Prompting { .. } | Self::Offered)
    }
}

fn is_ignored(ignored: &[String], app: &str) -> bool {
    ignored.iter().any(|i| i == app)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEAMS: &str = "microsoft-teams";
    const ZOOM: &str = "zoom";

    struct Sim {
        d: Detector,
        now: u64,
        enabled: bool,
        ignored: Vec<String>,
        busy: bool,
        shrink: bool,
    }

    impl Sim {
        fn new() -> Self {
            Self {
                d: Detector::new(Timing::default()),
                now: 0,
                enabled: true,
                ignored: Vec::new(),
                busy: false,
                shrink: true,
            }
        }

        /// Polls once a second for `secs` seconds with `apps` on the mic and
        /// returns every action.
        fn run(&mut self, secs: u64, apps: &[&'static str]) -> Vec<Action> {
            let mut out = Vec::new();
            for _ in 0..secs {
                self.now += 1_000;
                out.extend(self.d.observe(Observation {
                    now_ms: self.now,
                    using_mic: apps,
                    enabled: self.enabled,
                    ignored: &self.ignored,
                    busy: self.busy,
                    shrink: self.shrink,
                }));
            }
            out
        }
    }

    #[test]
    fn short_microphone_use_is_not_a_call() {
        let mut s = Sim::new();
        assert!(s.run(1, &[TEAMS]).is_empty());
        assert!(s.run(5, &[]).is_empty());
        assert_eq!(s.d.phase(TEAMS), None);
    }

    #[test]
    fn unanswered_prompt_shrinks_and_stays_for_the_call() {
        let mut s = Sim::new();
        assert_eq!(s.run(3, &[TEAMS]), vec![Action::Prompt(TEAMS)]);
        assert_eq!(s.d.prompting(), Some(TEAMS));
        // 20 s later the prompt shrinks to a pill that stays for the call.
        assert_eq!(s.run(20, &[TEAMS]), vec![Action::Collapse(TEAMS)]);
        assert!(s.run(60, &[TEAMS]).is_empty());
        assert_eq!(s.d.phase(TEAMS), Some(Phase::Offered));
        // Still recordable from the pill.
        assert_eq!(s.d.record(TEAMS), Some(Action::Record(TEAMS)));
        s.d.recording_stopped(TEAMS);
        // The call ends; the next one is offered again.
        assert!(s.run(10, &[]).is_empty());
        assert_eq!(s.d.phase(TEAMS), None);
        assert_eq!(s.run(3, &[TEAMS]), vec![Action::Prompt(TEAMS)]);
    }

    #[test]
    fn without_shrinking_the_prompt_stays_until_answered() {
        let mut s = Sim::new();
        s.shrink = false;
        assert_eq!(s.run(3, &[TEAMS]), vec![Action::Prompt(TEAMS)]);
        assert!(s.run(120, &[TEAMS]).is_empty());
        assert!(matches!(s.d.phase(TEAMS), Some(Phase::Prompting { .. })));
        assert_eq!(s.d.dismiss(TEAMS), Some(Action::HidePrompt(TEAMS)));
    }

    #[test]
    fn closing_the_pill_keeps_quiet_but_allows_recording_by_hand() {
        let mut s = Sim::new();
        s.run(23, &[TEAMS]);
        assert_eq!(s.d.dismiss(TEAMS), Some(Action::HidePrompt(TEAMS)));
        assert!(s.run(30, &[TEAMS]).is_empty());
        assert_eq!(s.d.call_in_progress(), Some(TEAMS));
        assert_eq!(s.d.record(TEAMS), Some(Action::Record(TEAMS)));
        assert_eq!(s.d.call_in_progress(), None);
    }

    #[test]
    fn pill_hides_when_the_call_ends() {
        let mut s = Sim::new();
        s.run(23, &[TEAMS]);
        assert_eq!(s.run(6, &[]), vec![Action::HidePrompt(TEAMS)]);
        assert_eq!(s.d.call_in_progress(), None);
    }

    #[test]
    fn prompt_hides_when_the_call_ends() {
        let mut s = Sim::new();
        s.run(3, &[TEAMS]);
        assert!(s.run(5, &[]).is_empty(), "grace period rides out blips");
        assert_eq!(s.run(1, &[]), vec![Action::HidePrompt(TEAMS)]);
    }

    #[test]
    fn recording_stops_when_the_call_ends_not_on_blips() {
        let mut s = Sim::new();
        s.run(3, &[TEAMS]);
        assert_eq!(s.d.record(TEAMS), Some(Action::Record(TEAMS)));
        assert_eq!(s.d.recording(), Some(TEAMS));
        // A device switch turns the microphone off for a few seconds.
        assert!(s.run(4, &[]).is_empty());
        assert!(s.run(30, &[TEAMS]).is_empty());
        // Hanging up.
        let actions = s.run(10, &[]);
        assert_eq!(actions, vec![Action::Stop(TEAMS)]);
        assert_eq!(s.d.recording(), None);
    }

    #[test]
    fn not_now_and_stop_keep_quiet_until_the_next_call() {
        let mut s = Sim::new();
        s.run(3, &[TEAMS]);
        assert_eq!(s.d.dismiss(TEAMS), Some(Action::HidePrompt(TEAMS)));
        assert!(s.run(30, &[TEAMS]).is_empty());

        // Recording stopped by hand: no new prompt in the same call.
        assert_eq!(s.d.record(TEAMS), Some(Action::Record(TEAMS)));
        s.d.recording_stopped(TEAMS);
        assert!(s.run(30, &[TEAMS]).is_empty());
        assert_eq!(s.d.phase(TEAMS), Some(Phase::Quiet));
    }

    #[test]
    fn disabled_or_ignored_apps_are_never_offered() {
        let mut s = Sim::new();
        s.enabled = false;
        assert!(s.run(10, &[TEAMS]).is_empty());
        s.run(10, &[]);

        s.enabled = true;
        s.ignored = vec![TEAMS.to_string()];
        assert!(s.run(10, &[TEAMS]).is_empty());
        assert_eq!(s.d.phase(TEAMS), Some(Phase::Quiet));
        // Still recordable by hand (e.g. from the menu).
        assert_eq!(s.d.record(TEAMS), Some(Action::Record(TEAMS)));
    }

    #[test]
    fn turning_detection_off_hides_a_visible_prompt() {
        let mut s = Sim::new();
        s.run(3, &[TEAMS]);
        s.enabled = false;
        assert_eq!(s.run(1, &[TEAMS]), vec![Action::HidePrompt(TEAMS)]);
    }

    #[test]
    fn waits_while_something_else_is_recorded() {
        let mut s = Sim::new();
        s.busy = true;
        assert!(s.run(10, &[TEAMS]).is_empty());
        s.busy = false;
        assert_eq!(s.run(1, &[TEAMS]), vec![Action::Prompt(TEAMS)]);
    }

    #[test]
    fn one_prompt_and_one_recording_at_a_time() {
        let mut s = Sim::new();
        assert_eq!(s.run(3, &[TEAMS, ZOOM]), vec![Action::Prompt(TEAMS)]);
        assert_eq!(s.d.record(TEAMS), Some(Action::Record(TEAMS)));
        // Zoom waits while Teams is recorded, and cannot be recorded too.
        assert!(s.run(5, &[TEAMS, ZOOM]).is_empty());
        assert_eq!(s.d.record(ZOOM), None);
        // Teams ends: Zoom is offered.
        let actions = s.run(7, &[ZOOM]);
        assert_eq!(actions, vec![Action::Stop(TEAMS), Action::Prompt(ZOOM)]);
    }

    #[test]
    fn record_after_the_call_ended_does_nothing() {
        let mut s = Sim::new();
        s.run(3, &[TEAMS]);
        s.run(10, &[]);
        assert_eq!(s.d.record(TEAMS), None);
        assert_eq!(s.d.dismiss(TEAMS), None);
    }

    #[test]
    fn a_recording_that_starts_after_its_call_ended_is_told_apart() {
        let mut s = Sim::new();
        s.run(3, &[ZOOM]);
        s.d.record(ZOOM).unwrap();
        let first = s.d.take();
        assert!(first.is_some());
        s.run(2, &[ZOOM]);
        assert_eq!(s.d.take(), first, "still the same call");
        // It ends while the recording waits for a permission.
        assert_eq!(s.run(7, &[]), [Action::Stop(ZOOM)]);
        assert_eq!(s.d.take(), None);
        // The next call in the same app is another recording.
        s.run(3, &[ZOOM]);
        s.d.record(ZOOM).unwrap();
        assert!(s.d.take().is_some() && s.d.take() != first);
    }
}
