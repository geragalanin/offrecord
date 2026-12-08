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
//!            mic on                 still on after START_AFTER
//!   (none) ─────────▶ Starting ───────────────────────────────▶ Prompting
//!                        │ mic off                                │ Record      │ Not now / expired /
//!                        ▼                                        ▼             ▼ Don't ask
//!                      (none)                                 Recording      Quiet
//!                                                                 │
//!               mic off for END_AFTER in any phase ─▶ (none), Stop if Recording
//! ```

use std::collections::BTreeMap;

/// Timing rules, in milliseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timing {
    /// How long an app must use the microphone before it counts as a call
    /// (ignores short checks like a device test or a voice message).
    pub start_after_ms: u64,
    /// How long the prompt stays up without an answer.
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
    /// Ids of call apps that are capturing from a microphone right now.
    pub using_mic: &'a [&'static str],
    /// Call detection is turned on in Settings.
    pub enabled: bool,
    /// Apps the user asked not to be asked about ("Don't ask for Teams").
    pub ignored: &'a [String],
    /// Something else is being recorded (a Meet tab, or another call).
    pub busy: bool,
}

/// What the app should do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Offer to record this app's call.
    Prompt(&'static str),
    /// Take the offer away (expired, call ended, detection turned off).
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
    /// Declined, expired or ignored: stay quiet until this call ends.
    Quiet,
    /// Being recorded.
    Recording,
}

#[derive(Debug, Clone, Copy)]
struct Call {
    phase: Phase,
    last_active_ms: u64,
}

#[derive(Debug, Default)]
pub struct Detector {
    timing: Timing,
    calls: BTreeMap<&'static str, Call>,
}

impl Detector {
    pub fn new(timing: Timing) -> Self {
        Self {
            timing,
            calls: BTreeMap::new(),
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

    /// The app whose prompt is visible, if any.
    pub fn prompting(&self) -> Option<&'static str> {
        self.calls
            .iter()
            .find(|(_, c)| matches!(c.phase, Phase::Prompting { .. }))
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
                Some(Phase::Prompting { .. }) => actions.push(Action::HidePrompt(id)),
                _ => {}
            }
        }

        // Prompts that expired or are no longer wanted.
        let recording_other = self.recording().is_some();
        for (&id, call) in self.calls.iter_mut() {
            if let Phase::Prompting { shown_at_ms } = call.phase {
                let expired = o.now_ms.saturating_sub(shown_at_ms) >= t.prompt_for_ms;
                let unwanted = !o.enabled || is_ignored(o.ignored, id) || o.busy;
                if expired || unwanted || recording_other {
                    call.phase = Phase::Quiet;
                    actions.push(Action::HidePrompt(id));
                }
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
        call.phase = Phase::Recording;
        Some(Action::Record(id))
    }

    /// The user chose Not now or Don't ask: quiet until this call ends.
    pub fn dismiss(&mut self, app: &str) -> Option<Action> {
        let (&id, call) = self.calls.iter_mut().find(|(id, _)| **id == app)?;
        let was_prompting = matches!(call.phase, Phase::Prompting { .. });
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
    }

    impl Sim {
        fn new() -> Self {
            Self {
                d: Detector::new(Timing::default()),
                now: 0,
                enabled: true,
                ignored: Vec::new(),
                busy: false,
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
    fn prompt_appears_then_expires_once_per_call() {
        let mut s = Sim::new();
        assert_eq!(s.run(3, &[TEAMS]), vec![Action::Prompt(TEAMS)]);
        assert_eq!(s.d.prompting(), Some(TEAMS));
        // 20 s later the prompt goes away and does not come back this call.
        assert_eq!(s.run(20, &[TEAMS]), vec![Action::HidePrompt(TEAMS)]);
        assert!(s.run(60, &[TEAMS]).is_empty());
        // The call ends; the next one is offered again.
        assert!(s.run(10, &[]).is_empty());
        assert_eq!(s.d.phase(TEAMS), None);
        assert_eq!(s.run(3, &[TEAMS]), vec![Action::Prompt(TEAMS)]);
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
}
