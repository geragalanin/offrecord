//! Desktop call apps Offrecord knows how to notice and record.
//!
//! An app is matched by the bundle identifiers of its processes. Call apps
//! often do their audio in helper processes (Teams plays and records calls in
//! `com.microsoft.teams2.modulehost`), so a bundle id matches an entry when it
//! equals one of `bundle_ids` or starts with it followed by a dot.
//!
//! Detection is the same for every app (see [`crate::apps_in_call`]): an
//! app is in a call while one of its processes records from a microphone
//! and plays audio. No app-specific rules, so app updates don't break it;
//! adding an app is a matter of listing its bundle ids here. That also
//! means a call can be offered on the app's join screen, where it already
//! uses the microphone. Browsers are never listed: calls in the browser are
//! recorded by the extension.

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
}

pub const TEAMS: CallApp = CallApp {
    id: "microsoft-teams",
    name: "Microsoft Teams",
    short_name: "Teams",
    call_noun: "call",
    // `com.microsoft.teams2.modulehost` (media) and `.helper` (WebView) are
    // covered by the prefix rule.
    bundle_ids: &["com.microsoft.teams2"],
};

pub const ZOOM: CallApp = CallApp {
    id: "zoom",
    name: "Zoom",
    short_name: "Zoom",
    call_noun: "meeting",
    // Meetings run in `us.zoom.xos` (Zoom 7.2). The app also carries helpers
    // with ids of their own that can hold a call (`us.zoom.ZoomMeeting`,
    // `.ZoomHybridConf`, `.ZoomPhone`) or its devices (`.caphost`,
    // `.CptHost`), so the prefix covers them all. The first id is the app
    // itself: its icon shows in the prompt.
    bundle_ids: &["us.zoom.xos", "us.zoom"],
};

pub const WEBEX: CallApp = CallApp {
    id: "webex",
    name: "Webex",
    short_name: "Webex",
    call_noun: "meeting",
    bundle_ids: &["Cisco-Systems.Spark", "com.webex.meetingmanager"],
};

pub const SLACK: CallApp = CallApp {
    id: "slack",
    name: "Slack",
    short_name: "Slack",
    call_noun: "huddle",
    bundle_ids: &["com.tinyspeck.slackmacgap"],
};

/// Every supported app, in the order Settings lists them.
///
/// FaceTime is not listed yet: its audio runs in `com.apple.avconferenced`,
/// which also serves phone calls relayed from an iPhone, so it needs its own
/// rules before it can be added.
pub const CALL_APPS: &[CallApp] = &[ZOOM, TEAMS, WEBEX, SLACK];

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
    fn zoom_and_its_helpers_match() {
        for id in [
            "us.zoom.xos",
            "us.zoom.ZoomMeeting",
            "us.zoom.ZoomPhone",
            "us.zoom.caphost",
        ] {
            assert_eq!(app_for_bundle(id).map(|a| a.id), Some("zoom"));
        }
        assert!(app_for_bundle("us.zoomer").is_none());
    }

    #[test]
    fn browsers_never_match() {
        assert!(is_browser("com.google.Chrome.helper"));
        assert!(is_browser("com.apple.Safari"));
        assert!(!is_browser("us.zoom.xos"));
        assert!(app_for_bundle("com.google.Chrome").is_none());
    }

    #[test]
    fn ids_are_unique_and_lookup_works() {
        for (i, a) in CALL_APPS.iter().enumerate() {
            assert!(CALL_APPS[i + 1..].iter().all(|b| b.id != a.id));
            assert_eq!(app_by_id(a.id), Some(a));
        }
    }
}
