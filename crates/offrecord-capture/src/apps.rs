//! Desktop call apps Offrecord knows how to notice and record.
//!
//! An app is matched by the bundle identifiers of its processes. Call apps
//! often do their audio in helper processes (Teams plays and records calls in
//! `com.microsoft.teams2.modulehost`), so a bundle id matches an entry when it
//! equals one of `bundle_ids` or starts with it followed by a dot.
//!
//! Adding an app is a matter of listing it here. Browsers are never listed:
//! calls in the browser are recorded by the extension.

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct CallApp {
    /// Stable id, also used as `StartInfo.platform` and in `config.json`.
    pub id: &'static str,
    /// Full display name ("Microsoft Teams").
    pub name: &'static str,
    /// Short name used in sentences ("Record this Teams call?").
    pub short_name: &'static str,
    /// What a call is called in this app ("call", "huddle").
    pub call_noun: &'static str,
    /// Bundle ids of the app and its helpers (prefix match on `id.` too).
    pub bundle_ids: &'static [&'static str],
    /// Window title prefixes of the app's "join meeting" screen. The app
    /// already uses the microphone there, but the call has not started.
    /// Only readable with the Screen Recording permission.
    pub lobby_titles: &'static [&'static str],
}

pub const TEAMS: CallApp = CallApp {
    id: "microsoft-teams",
    name: "Microsoft Teams",
    short_name: "Teams",
    call_noun: "call",
    // `com.microsoft.teams2.modulehost` (media) and `.helper` (WebView) are
    // covered by the prefix rule.
    bundle_ids: &["com.microsoft.teams2"],
    // "Meeting join | <meeting name>"; becomes "<meeting name>" once joined.
    // Other UI languages are not known yet: there the offer comes on the
    // join screen.
    lobby_titles: &["Meeting join |"],
};

pub const ZOOM: CallApp = CallApp {
    id: "zoom",
    name: "Zoom",
    short_name: "Zoom",
    call_noun: "meeting",
    bundle_ids: &["us.zoom.xos"],
    lobby_titles: &[],
};

pub const WEBEX: CallApp = CallApp {
    id: "webex",
    name: "Webex",
    short_name: "Webex",
    call_noun: "meeting",
    bundle_ids: &["Cisco-Systems.Spark", "com.webex.meetingmanager"],
    lobby_titles: &[],
};

pub const SLACK: CallApp = CallApp {
    id: "slack",
    name: "Slack",
    short_name: "Slack",
    call_noun: "huddle",
    bundle_ids: &["com.tinyspeck.slackmacgap"],
    lobby_titles: &[],
};

/// Every supported app, in the order Settings lists them.
///
/// FaceTime is not listed yet: its audio runs in `com.apple.avconferenced`,
/// which also serves phone calls relayed from an iPhone, so it needs its own
/// rules before it can be added.
pub const CALL_APPS: &[CallApp] = &[TEAMS, ZOOM, WEBEX, SLACK];

/// Bundle id prefixes that are never treated as call apps, even if a future
/// entry would match them by accident.
const BROWSERS: &[&str] = &[
    "com.google.Chrome",
    "com.microsoft.edgemac",
    "com.apple.Safari",
    "com.apple.WebKit",
    "org.mozilla.firefox",
    "com.brave.Browser",
    "company.thebrowser.Browser",
    "org.chromium.Chromium",
    "com.operasoftware.Opera",
    "com.vivaldi.Vivaldi",
];

fn matches_prefix(bundle_id: &str, prefix: &str) -> bool {
    bundle_id == prefix
        || bundle_id
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.starts_with('.'))
}

impl CallApp {
    /// Whether a process with this bundle id belongs to the app.
    pub fn matches(&self, bundle_id: &str) -> bool {
        !is_browser(bundle_id) && self.bundle_ids.iter().any(|p| matches_prefix(bundle_id, p))
    }

    /// Whether a window title is the app's "join meeting" screen.
    pub fn is_lobby_title(&self, title: &str) -> bool {
        self.lobby_titles.iter().any(|p| title.starts_with(p))
    }
}

pub fn is_browser(bundle_id: &str) -> bool {
    BROWSERS.iter().any(|p| matches_prefix(bundle_id, p))
}

/// The call app a process belongs to, if any.
pub fn app_for_bundle(bundle_id: &str) -> Option<&'static CallApp> {
    CALL_APPS.iter().find(|a| a.matches(bundle_id))
}

pub fn app_by_id(id: &str) -> Option<&'static CallApp> {
    CALL_APPS.iter().find(|a| a.id == id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn teams_and_its_helpers_match() {
        for id in [
            "com.microsoft.teams2",
            "com.microsoft.teams2.modulehost",
            "com.microsoft.teams2.helper",
        ] {
            assert_eq!(app_for_bundle(id).map(|a| a.id), Some("microsoft-teams"));
        }
        // Classic Teams and lookalike ids are not the new Teams app.
        assert!(app_for_bundle("com.microsoft.teams2x").is_none());
        assert!(app_for_bundle("com.microsoft.teams").is_none());
        assert!(app_for_bundle("com.microsoft.edgemac").is_none());
    }

    #[test]
    fn browsers_never_match() {
        assert!(is_browser("com.google.Chrome.helper"));
        assert!(is_browser("com.apple.Safari"));
        assert!(!is_browser("us.zoom.xos"));
        assert_eq!(app_for_bundle("us.zoom.xos").map(|a| a.id), Some("zoom"));
        assert!(app_for_bundle("com.google.Chrome").is_none());
    }

    #[test]
    fn teams_join_screen_is_recognized_by_its_title() {
        assert!(TEAMS.is_lobby_title("Meeting join | Weekly sync"));
        assert!(!TEAMS.is_lobby_title("Weekly sync"));
        assert!(!TEAMS.is_lobby_title("Chat | Microsoft Teams"));
        assert!(!ZOOM.is_lobby_title("Meeting join | Weekly sync"));
    }

    #[test]
    fn ids_are_unique_and_lookup_works() {
        for (i, a) in CALL_APPS.iter().enumerate() {
            assert!(CALL_APPS[i + 1..].iter().all(|b| b.id != a.id));
            assert_eq!(app_by_id(a.id), Some(a));
        }
    }
}
