//! Which of a call app's windows is the call.
//!
//! Call apps keep other windows open: Zoom's home window with chats and the
//! calendar, Teams' main window, pop-ups with tips. What the system tells
//! about a window (its number, its place in the stack) doesn't name the call:
//! Zoom creates its meeting window at launch, before the home window, and
//! shows a tip in front of the meeting. So [`CallWindow`] watches from the
//! moment the call starts:
//!
//! - the call's window is the app's front window as the call starts, or the
//!   first one that comes up after it in the next seconds (Zoom connects the
//!   audio before it shows the meeting, over the home window or on a full
//!   screen of its own);
//! - after that it stays the same window, also while it is minimized, on
//!   another desktop, or behind the app's other windows;
//! - a window that closes again within seconds was a splash screen or a
//!   dialog, and the search starts over;
//! - when the call's window closes during the call, only a window made since
//!   the call started takes its place (the call moved to a new window), and
//!   not one the user had already opened next to the call: a chat, the home
//!   window.
//!
//! Pure logic: the caller lists the windows, so every rule has a unit test.
//! No titles are compared, because apps rename and translate them.

use std::collections::{BTreeMap, BTreeSet};

/// How long after a window was picked another one can come up and turn out to
/// be the call.
const SETTLE_MS: u64 = 6_000;
/// A window that closes this soon after it was picked was not the call.
const BRIEF_MS: u64 = 10_000;
/// When a call moves, its new window may open this long before the old one
/// closes.
const MOVE_MS: u64 = 10_000;
/// Smaller windows are controls and thumbnails.
const MIN_WIDTH: f64 = 320.0;
const MIN_HEIGHT: f64 = 240.0;

/// A window of the call app.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AppWindow {
    pub id: u32,
    /// An ordinary window, not a floating panel or an overlay.
    pub normal: bool,
    /// On the desktop the user sees, and not minimized.
    pub on_screen: bool,
    /// Has a title. Pop-ups don't; macOS tells only with the Screen
    /// Recording permission.
    pub titled: bool,
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Clone, Copy)]
struct Pick {
    id: u32,
    since_ms: u64,
    /// It came up in place of another pick, so it is the call: nothing that
    /// comes up after it replaces it.
    sure: bool,
}

/// Follows one call's window. Make a new one for every call.
#[derive(Debug, Clone, Default)]
pub struct CallWindow {
    /// Windows the app had when the call started, shown or not.
    old: Option<BTreeSet<u32>>,
    /// When each window was first seen on screen.
    shown: BTreeMap<u32, u64>,
    pick: Option<Pick>,
    /// When the call's window closed while the app was still in the call.
    closed_ms: Option<u64>,
}

impl CallWindow {
    /// The call's window, once one was found and while it exists.
    pub fn id(&self) -> Option<u32> {
        self.pick.map(|p| p.id)
    }

    /// Feeds the app's windows as they are now, the ones on screen from front
    /// to back. Call every second or so while the app is in the call, and
    /// not after: what it shows once it has hung up is not the call.
    pub fn observe(&mut self, now_ms: u64, windows: &[AppWindow]) {
        // Without any title (no permission to read them) size has to do.
        let titles = windows.iter().any(|w| w.titled);
        let on_screen: Vec<u32> = windows
            .iter()
            .filter(|w| w.normal && w.on_screen && (w.titled || !titles))
            .filter(|w| w.width >= MIN_WIDTH && w.height >= MIN_HEIGHT)
            .map(|w| w.id)
            .collect();
        let old = self
            .old
            .get_or_insert_with(|| windows.iter().map(|w| w.id).collect());
        for &id in &on_screen {
            self.shown.entry(id).or_insert(now_ms);
        }
        let shown = |id: u32| self.shown.get(&id).copied().unwrap_or(now_ms);

        if let Some(p) = self.pick
            && !windows.iter().any(|w| w.id == p.id)
        {
            self.pick = None;
            if now_ms.saturating_sub(p.since_ms) > BRIEF_MS {
                self.closed_ms = Some(now_ms);
            }
        }
        // The front window that can be the call.
        let front = on_screen.into_iter().find(|id| {
            self.closed_ms
                .is_none_or(|at| !old.contains(id) && shown(*id) + MOVE_MS >= at)
        });
        let Some(front) = front else {
            return;
        };
        match self.pick {
            None => {
                self.pick = Some(Pick {
                    id: front,
                    since_ms: now_ms,
                    sure: false,
                })
            }
            Some(p)
                if !p.sure
                    && now_ms.saturating_sub(p.since_ms) <= SETTLE_MS
                    && shown(front) > shown(p.id) =>
            {
                self.pick = Some(Pick {
                    id: front,
                    since_ms: now_ms,
                    sure: true,
                })
            }
            Some(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // As Zoom 7.2 numbers them: the meeting window is older than the home one.
    const HOME: u32 = 447;
    const MEETING: u32 = 444;
    const CHAT: u32 = 500;

    fn window(id: u32) -> AppWindow {
        AppWindow {
            id,
            normal: true,
            on_screen: true,
            titled: true,
            width: 1000.0,
            height: 660.0,
        }
    }

    fn hidden(id: u32) -> AppWindow {
        AppWindow {
            on_screen: false,
            ..window(id)
        }
    }

    fn untitled(id: u32) -> AppWindow {
        AppWindow {
            titled: false,
            ..window(id)
        }
    }

    /// Looks at several moments; returns the pick after the last.
    fn watch(c: &mut CallWindow, looks: &[(u64, &[AppWindow])]) -> Option<u32> {
        for (now_ms, windows) in looks {
            c.observe(*now_ms, windows);
        }
        c.id()
    }

    /// A Zoom meeting two seconds after its audio connected.
    fn in_meeting() -> CallWindow {
        let mut c = CallWindow::default();
        let connecting = AppWindow {
            normal: false,
            ..window(467)
        };
        c.observe(0, &[connecting, window(HOME), hidden(MEETING)]);
        assert_eq!(c.id(), Some(HOME));
        c.observe(2_000, &[window(MEETING), window(HOME)]);
        assert_eq!(c.id(), Some(MEETING));
        c
    }

    #[test]
    fn the_meeting_replaces_the_home_window_it_opens_over() {
        in_meeting();
        // Not a window that opens over the home window much later.
        let mut c = CallWindow::default();
        let looks: &[(u64, &[AppWindow])] = &[
            (0, &[window(HOME)]),
            (60_000, &[window(CHAT), window(HOME)]),
        ];
        assert_eq!(watch(&mut c, looks), Some(HOME));
    }

    #[test]
    fn the_meeting_can_open_on_a_full_screen_of_its_own() {
        // Zoom's setting to enter full screen when joining: the home window
        // stays on the desktop the user came from.
        let mut c = CallWindow::default();
        let looks: &[(u64, &[AppWindow])] = &[
            (0, &[window(HOME), hidden(MEETING)]),
            (3_000, &[window(MEETING), hidden(HOME)]),
            (60_000, &[window(HOME), hidden(MEETING)]),
        ];
        assert_eq!(watch(&mut c, looks), Some(MEETING));
    }

    #[test]
    fn a_splash_screen_is_not_the_call() {
        let mut c = CallWindow::default();
        let looks: &[(u64, &[AppWindow])] = &[
            (0, &[window(300), hidden(MEETING)]),
            (2_000, &[hidden(MEETING)]),
            (4_000, &[window(MEETING)]),
        ];
        assert_eq!(watch(&mut c, looks), Some(MEETING));
        // Over the home window, before the meeting shows.
        let mut c = CallWindow::default();
        let looks: &[(u64, &[AppWindow])] = &[
            (0, &[window(HOME), hidden(MEETING)]),
            (1_000, &[window(300), window(HOME), hidden(MEETING)]),
            (3_000, &[window(HOME), hidden(MEETING)]),
            (4_000, &[window(MEETING), window(HOME)]),
            (60_000, &[window(HOME), window(MEETING)]),
        ];
        assert_eq!(watch(&mut c, looks), Some(MEETING));
    }

    #[test]
    fn a_dialog_in_the_first_seconds_gives_the_call_back() {
        let mut c = CallWindow::default();
        let looks: &[(u64, &[AppWindow])] = &[
            (0, &[window(20), window(10)]),
            (4_000, &[window(CHAT), window(20), window(10)]),
            (9_000, &[window(20), window(10)]),
        ];
        assert_eq!(watch(&mut c, looks), Some(20));
    }

    #[test]
    fn a_call_window_already_in_front_is_it() {
        // Teams shows the meeting window before it connects the audio.
        let mut c = CallWindow::default();
        c.observe(0, &[window(20), window(10)]);
        assert_eq!(c.id(), Some(20));
        c.observe(1_000, &[window(10), window(20)]);
        assert_eq!(c.id(), Some(20));
    }

    #[test]
    fn looking_at_another_window_changes_nothing() {
        let mut c = in_meeting();
        // The home window, then a chat in its own window, also right after
        // the meeting opened.
        let looks: &[(u64, &[AppWindow])] = &[
            (3_000, &[window(HOME), window(MEETING)]),
            (4_000, &[window(CHAT), window(HOME), window(MEETING)]),
            (60_000, &[window(CHAT), window(HOME), window(MEETING)]),
            (90_000, &[window(HOME), window(MEETING)]),
        ];
        assert_eq!(watch(&mut c, looks), Some(MEETING));
    }

    #[test]
    fn minimized_or_on_another_desktop_it_is_still_the_call() {
        let mut c = in_meeting();
        let looks: &[(u64, &[AppWindow])] = &[
            (60_000, &[window(HOME), hidden(MEETING)]),
            (90_000, &[hidden(HOME), hidden(MEETING)]),
        ];
        assert_eq!(watch(&mut c, looks), Some(MEETING));
    }

    #[test]
    fn pop_ups_and_panels_are_not_the_call() {
        let tip = AppWindow {
            width: 400.0,
            height: 353.0,
            ..untitled(476)
        };
        let panel = AppWindow {
            normal: false,
            ..window(473)
        };
        let toast = AppWindow {
            width: 384.0,
            height: 64.0,
            ..window(475)
        };
        let mut c = CallWindow::default();
        // The tip is all there is on this desktop.
        c.observe(0, &[panel, toast, tip, hidden(MEETING)]);
        assert_eq!(c.id(), None);
        c.observe(1_000, &[panel, toast, tip, window(MEETING), window(HOME)]);
        assert_eq!(c.id(), Some(MEETING));
    }

    #[test]
    fn without_titles_every_window_counts() {
        let mut c = CallWindow::default();
        let looks: &[(u64, &[AppWindow])] = &[
            (0, &[untitled(HOME)]),
            (2_000, &[untitled(MEETING), untitled(HOME)]),
        ];
        assert_eq!(watch(&mut c, looks), Some(MEETING));
    }

    #[test]
    fn a_closed_call_does_not_give_way_to_what_was_open() {
        // The home window, which was minimized until now.
        let mut c = CallWindow::default();
        let looks: &[(u64, &[AppWindow])] = &[
            (0, &[window(MEETING), hidden(HOME)]),
            (60_000, &[window(HOME)]),
            (62_000, &[window(HOME)]),
        ];
        assert_eq!(watch(&mut c, looks), None);
        // A chat that has been open for a while.
        let mut c = in_meeting();
        let looks: &[(u64, &[AppWindow])] = &[
            (60_000, &[window(CHAT), window(MEETING), window(HOME)]),
            (90_000, &[window(CHAT), window(HOME)]),
        ];
        assert_eq!(watch(&mut c, looks), None);
    }

    #[test]
    fn a_call_that_moves_to_a_new_window_is_followed() {
        // The new window opens before the old one closes.
        let mut c = in_meeting();
        let looks: &[(u64, &[AppWindow])] = &[
            (60_000, &[window(600), window(MEETING), window(HOME)]),
            (62_000, &[window(HOME), window(600)]),
        ];
        assert_eq!(watch(&mut c, looks), Some(600));
        // Or a good while after it (joining a breakout room).
        let mut c = in_meeting();
        let looks: &[(u64, &[AppWindow])] = &[
            (60_000, &[window(HOME)]),
            (62_000, &[window(HOME), hidden(600)]),
            (85_000, &[window(600), window(HOME)]),
        ];
        assert_eq!(watch(&mut c, looks), Some(600));
        // With something else new on screen just before it.
        let mut c = in_meeting();
        let looks: &[(u64, &[AppWindow])] = &[
            (60_000, &[window(HOME)]),
            (65_000, &[window(CHAT), window(HOME)]),
            (70_000, &[window(600), window(CHAT), window(HOME)]),
            (90_000, &[window(CHAT), window(600), window(HOME)]),
        ];
        assert_eq!(watch(&mut c, looks), Some(600));
    }

    #[test]
    fn a_call_noticed_from_another_desktop_is_found_later() {
        let mut c = CallWindow::default();
        c.observe(0, &[hidden(MEETING), hidden(HOME)]);
        assert_eq!(c.id(), None);
        c.observe(60_000, &[window(MEETING), window(HOME)]);
        assert_eq!(c.id(), Some(MEETING));
    }
}
