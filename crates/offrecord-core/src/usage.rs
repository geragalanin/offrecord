//! What AI processing cost, per request. Each successful request is stored
//! in the meeting's `meeting.json` and in `<app data>/usage.jsonl`, so the
//! history survives deleting meetings.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;

use jiff::ToSpan;
use jiff::civil::Date;
use serde::{Deserialize, Serialize};

use crate::paths;
use crate::time::{Timestamp, ZonedDateTime};

pub const USAGE_FILE: &str = "usage.jsonl";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UsageKind {
    Transcription,
    Notes,
    /// Reading speakers' names from the video: a request to the notes
    /// provider, so it counts with notes in the totals.
    SpeakerNames,
}

/// One billed request (or a group of parts sent for one meeting).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UsageRecord {
    #[serde(with = "crate::time::rfc3339")]
    pub at: Timestamp,
    pub kind: UsageKind,
    pub provider: String,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meeting_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meeting_title: Option<String>,
    /// Audio sent for transcription.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_read_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write_tokens: Option<u64>,
    /// Estimated cost in USD; `None` when the model's price is unknown.
    pub cost_usd: Option<f64>,
    /// The provider reported the cost itself (not an estimate).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cost_reported: bool,
}

/// Appends records to a usage log (one JSON object per line).
pub fn append_to(path: &Path, records: &[UsageRecord]) -> std::io::Result<()> {
    if records.is_empty() {
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut buf = Vec::new();
    for r in records {
        serde_json::to_writer(&mut buf, r).map_err(std::io::Error::other)?;
        buf.push(b'\n');
    }
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    f.write_all(&buf)
}

/// Appends records to the app's usage log.
pub fn append(records: &[UsageRecord]) -> std::io::Result<()> {
    append_to(&paths::app_data_dir().join(USAGE_FILE), records)
}

pub fn read_from(path: &Path) -> Vec<UsageRecord> {
    std::fs::read_to_string(path)
        .map(|text| {
            text.lines()
                .filter_map(|l| serde_json::from_str(l).ok())
                .collect()
        })
        .unwrap_or_default()
}

pub fn read() -> Vec<UsageRecord> {
    read_from(&paths::app_data_dir().join(USAGE_FILE))
}

/// Reporting periods offered in the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Period {
    Last7Days,
    Last30Days,
    ThisMonth,
    ThisYear,
    All,
}

impl Period {
    /// Start of the period (inclusive); `None` for all time. Days are those
    /// of `now`'s time zone: the period starts when its first day does,
    /// which after a change of the clocks is not a multiple of 24 hours ago.
    pub fn start(self, now: &ZonedDateTime) -> Option<Timestamp> {
        let today = now.date();
        let first = match self {
            Self::Last7Days => today.checked_sub(6.days()).ok()?,
            Self::Last30Days => today.checked_sub(29.days()).ok()?,
            Self::ThisMonth => today.first_of_month(),
            Self::ThisYear => today.first_of_year(),
            Self::All => return None,
        };
        start_of(first, now)
    }
}

/// When `day` begins in `now`'s time zone: at midnight; where the clocks
/// skip midnight, when they stop skipping, and where they pass it twice, the
/// first time.
fn start_of(day: Date, now: &ZonedDateTime) -> Option<Timestamp> {
    let day = day.to_zoned_datetime(now.time_zone().clone()).ok()?;
    Some(day.timestamp())
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ProviderTotal {
    pub provider: String,
    pub transcription_usd: f64,
    pub notes_usd: f64,
    pub audio_ms: u64,
    pub tokens: u64,
    pub requests: u64,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct MeetingTotal {
    pub meeting_id: String,
    pub title: String,
    #[serde(with = "crate::time::rfc3339::option")]
    pub last_at: Option<Timestamp>,
    pub transcription_usd: f64,
    pub notes_usd: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct DayTotal {
    /// Local date, `YYYY-MM-DD`.
    pub date: String,
    pub usd: f64,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Summary {
    pub total_usd: f64,
    pub transcription_usd: f64,
    pub notes_usd: f64,
    pub audio_ms: u64,
    pub tokens: u64,
    pub meetings: usize,
    /// Requests whose price is unknown (not included in the totals).
    pub unpriced_requests: u64,
    pub by_provider: Vec<ProviderTotal>,
    pub by_meeting: Vec<MeetingTotal>,
    pub by_day: Vec<DayTotal>,
    /// Spend in the current calendar month (for the budget).
    pub this_month_usd: f64,
}

/// Aggregates records from `since` (inclusive) until now.
pub fn summarize(
    records: &[UsageRecord],
    since: Option<Timestamp>,
    now: &ZonedDateTime,
) -> Summary {
    let month_start = Period::ThisMonth.start(now);
    let tz = now.time_zone();
    let mut s = Summary::default();
    let mut providers: BTreeMap<String, ProviderTotal> = BTreeMap::new();
    let mut meetings: BTreeMap<String, MeetingTotal> = BTreeMap::new();
    let mut days: BTreeMap<String, f64> = BTreeMap::new();

    for r in records {
        if month_start.is_some_and(|m| r.at >= m) {
            s.this_month_usd += r.cost_usd.unwrap_or(0.0);
        }
        if since.is_some_and(|start| r.at < start) {
            continue;
        }
        let cost = r.cost_usd.unwrap_or(0.0);
        if r.cost_usd.is_none() {
            s.unpriced_requests += 1;
        }
        let tokens = r.input_tokens.unwrap_or(0)
            + r.output_tokens.unwrap_or(0)
            + r.cache_read_tokens.unwrap_or(0)
            + r.cache_write_tokens.unwrap_or(0);
        s.total_usd += cost;
        s.audio_ms += r.audio_ms.unwrap_or(0);
        s.tokens += tokens;
        let p = providers
            .entry(r.provider.clone())
            .or_insert_with(|| ProviderTotal {
                provider: r.provider.clone(),
                ..Default::default()
            });
        p.requests += 1;
        p.audio_ms += r.audio_ms.unwrap_or(0);
        p.tokens += tokens;
        match r.kind {
            UsageKind::Transcription => {
                s.transcription_usd += cost;
                p.transcription_usd += cost;
            }
            UsageKind::Notes | UsageKind::SpeakerNames => {
                s.notes_usd += cost;
                p.notes_usd += cost;
            }
        }
        if let Some(id) = &r.meeting_id {
            let m = meetings.entry(id.clone()).or_insert_with(|| MeetingTotal {
                meeting_id: id.clone(),
                ..Default::default()
            });
            if let Some(t) = &r.meeting_title {
                m.title = t.clone();
            }
            m.last_at = Some(m.last_at.map_or(r.at, |a| a.max(r.at)));
            match r.kind {
                UsageKind::Transcription => m.transcription_usd += cost,
                UsageKind::Notes | UsageKind::SpeakerNames => m.notes_usd += cost,
            }
        }
        let day = tz.to_datetime(r.at).date().strftime("%Y-%m-%d").to_string();
        *days.entry(day).or_insert(0.0) += cost;
    }

    s.meetings = meetings.len();
    s.by_provider = providers.into_values().collect();
    s.by_provider.sort_by(|a, b| {
        (b.transcription_usd + b.notes_usd).total_cmp(&(a.transcription_usd + a.notes_usd))
    });
    s.by_meeting = meetings.into_values().collect();
    s.by_meeting.sort_by_key(|m| std::cmp::Reverse(m.last_at));
    s.by_day = days
        .into_iter()
        .map(|(date, usd)| DayTotal { date, usd })
        .collect();
    s
}

#[cfg(test)]
mod tests {
    use jiff::SignedDuration;

    use super::*;
    use crate::time::TimeZone;

    fn rec(
        days_ago: i64,
        kind: UsageKind,
        provider: &str,
        cost: Option<f64>,
        meeting: &str,
    ) -> UsageRecord {
        UsageRecord {
            at: Timestamp::now() - SignedDuration::from_hours(24 * days_ago),
            kind,
            provider: provider.into(),
            model: "m".into(),
            meeting_id: Some(meeting.into()),
            meeting_title: Some(format!("Meeting {meeting}")),
            audio_ms: (kind == UsageKind::Transcription).then_some(3_600_000),
            input_tokens: (kind == UsageKind::Notes).then_some(1000),
            output_tokens: (kind == UsageKind::Notes).then_some(200),
            cache_read_tokens: None,
            cache_write_tokens: None,
            cost_usd: cost,
            cost_reported: false,
        }
    }

    #[test]
    fn log_round_trip_and_totals() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(USAGE_FILE);
        let records = vec![
            rec(0, UsageKind::Transcription, "xai", Some(0.10), "a"),
            rec(0, UsageKind::Notes, "anthropic", Some(0.05), "a"),
            rec(1, UsageKind::Notes, "gemini", None, "b"),
            rec(100, UsageKind::Transcription, "openai", Some(0.36), "c"),
        ];
        append_to(&path, &records[..2]).unwrap();
        append_to(&path, &records[2..]).unwrap();
        let read = read_from(&path);
        assert_eq!(read, records);

        let now = crate::time::now_local();
        let week = summarize(&read, Period::Last7Days.start(&now), &now);
        assert!((week.total_usd - 0.15).abs() < 1e-9);
        assert!((week.transcription_usd - 0.10).abs() < 1e-9);
        assert_eq!(week.unpriced_requests, 1);
        assert_eq!(week.meetings, 2);
        assert_eq!(week.by_provider[0].provider, "xai");
        assert_eq!(week.audio_ms, 3_600_000);
        assert_eq!(week.tokens, 2400);

        let all = summarize(&read, None, &now);
        assert!((all.total_usd - 0.51).abs() < 1e-9);
        assert_eq!(all.meetings, 3);
        assert_eq!(all.by_meeting[0].meeting_id, "a", "newest first");
    }

    #[test]
    fn missing_log_is_empty() {
        assert!(read_from(Path::new("/nonexistent/usage.jsonl")).is_empty());
    }

    #[test]
    fn reads_a_log_written_before_jiff() {
        // Times as chrono wrote them: a fraction of 0, 3, 6 or 9 digits,
        // `Z` or `+00:00`. A line that doesn't parse is skipped, so each must
        // count.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(USAGE_FILE);
        let lines = [
            r#"{"at":"2026-11-02T09:15:00Z","kind":"transcription","provider":"openai","model":"m","audio_ms":60000,"cost_usd":0.01}"#,
            r#"{"at":"2026-11-02T09:16:00.120Z","kind":"notes","provider":"anthropic","model":"m","cost_usd":0.02}"#,
            r#"{"at":"2026-11-02T09:17:00.123456Z","kind":"speaker_names","provider":"anthropic","model":"m","cost_usd":0.03,"cost_reported":true}"#,
            r#"{"at":"2026-11-02T09:18:00.123456789Z","kind":"notes","provider":"gemini","model":"m","cost_usd":null}"#,
            r#"{"at":"2026-11-02T09:19:00.500+00:00","kind":"notes","provider":"gemini","model":"m","cost_usd":0.04}"#,
        ];
        std::fs::write(&path, lines.join("\n") + "\n").unwrap();
        let read = read_from(&path);
        assert_eq!(read.len(), lines.len());
        assert_eq!(read[2].at, "2026-11-02T09:17:00.123456Z".parse().unwrap());
        assert_eq!(read[4].at, "2026-11-02T09:19:00.500Z".parse().unwrap());

        // Appending keeps the old lines as they are and writes the new one
        // as chrono would have.
        let mut more = read[1].clone();
        more.at = "2026-11-03T10:00:00.250Z".parse().unwrap();
        append_to(&path, &[more]).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with(&(lines.join("\n") + "\n")));
        assert!(
            text.contains(r#""at":"2026-11-03T10:00:00.250Z""#),
            "{text}"
        );
        assert_eq!(read_from(&path).len(), lines.len() + 1);
    }

    fn at(s: &str) -> Timestamp {
        s.parse().unwrap()
    }

    /// `now` given as a local time in a POSIX time zone, which needs no
    /// time zone database.
    fn local(posix: &str, now: &str) -> ZonedDateTime {
        let tz = TimeZone::posix(posix).unwrap();
        now.parse::<jiff::civil::DateTime>()
            .unwrap()
            .to_zoned_datetime(tz)
            .unwrap()
    }

    const NEW_YORK: &str = "EST5EDT,M3.2.0,M11.1.0";

    #[test]
    fn periods_start_at_local_midnight() {
        let now = local(NEW_YORK, "2026-12-15T21:30");
        assert_eq!(Period::Last7Days.start(&now), Some(at("2026-12-09T05:00Z")));
        assert_eq!(
            Period::Last30Days.start(&now),
            Some(at("2026-11-16T05:00Z"))
        );
        assert_eq!(Period::ThisMonth.start(&now), Some(at("2026-12-01T05:00Z")));
        assert_eq!(Period::ThisYear.start(&now), Some(at("2026-01-01T05:00Z")));
        assert_eq!(Period::All.start(&now), None);
        // Already next year in UTC, still this year here.
        let late = local(NEW_YORK, "2026-12-31T23:30");
        assert_eq!(Period::ThisYear.start(&late), Some(at("2026-01-01T05:00Z")));
        assert_eq!(
            Period::ThisMonth.start(&late),
            Some(at("2026-12-01T05:00Z"))
        );
    }

    #[test]
    fn days_are_calendar_days_across_a_change_of_the_clocks() {
        // The clocks went forward on March 8: six days back from the 10th is
        // midnight of the 4th in winter time, not 144 hours before midnight.
        let now = local(NEW_YORK, "2026-03-10T12:00");
        assert_eq!(Period::Last7Days.start(&now), Some(at("2026-03-04T05:00Z")));
        let now = local(NEW_YORK, "2026-11-03T12:00");
        assert_eq!(Period::Last7Days.start(&now), Some(at("2026-10-28T04:00Z")));
        assert_eq!(Period::ThisMonth.start(&now), Some(at("2026-11-01T04:00Z")));
    }

    #[test]
    fn a_day_without_midnight_starts_when_the_clocks_jump() {
        // Chile: 2026-09-06 begins at 01:00, the clocks skip midnight.
        let now = local("<-04>4<-03>,M9.1.6/24,M4.1.6/24", "2026-09-12T12:00");
        assert_eq!(Period::Last7Days.start(&now), Some(at("2026-09-06T04:00Z")));
    }

    #[test]
    fn a_day_with_two_midnights_starts_at_the_first() {
        // Cuba: on 2026-11-01 the clocks go back from 01:00 to midnight.
        let now = local("CST5CDT,M3.2.0/0,M11.1.0/1", "2026-11-07T12:00");
        assert_eq!(Period::Last7Days.start(&now), Some(at("2026-11-01T04:00Z")));
    }

    #[test]
    fn days_and_the_month_are_local() {
        let berlin = "CET-1CEST,M3.5.0,M10.5.0/3";
        let spent = |at_utc: &str, cost: f64| UsageRecord {
            at: at(at_utc),
            ..rec(0, UsageKind::Notes, "anthropic", Some(cost), "a")
        };
        let records = [
            // February 28, 23:30 in Berlin.
            spent("2026-02-28T22:30Z", 1.0),
            // March 1, 00:30 in Berlin, still February in UTC.
            spent("2026-02-28T23:30Z", 2.0),
            spent("2026-03-01T12:00:00.123456Z", 4.0),
        ];
        let now = local(berlin, "2026-03-01T18:00");
        let s = summarize(&records, Period::Last7Days.start(&now), &now);
        assert!((s.this_month_usd - 6.0).abs() < 1e-9);
        let days: Vec<_> = s.by_day.iter().map(|d| (d.date.as_str(), d.usd)).collect();
        assert_eq!(days, [("2026-02-28", 1.0), ("2026-03-01", 6.0)]);
        assert_eq!(
            s.by_meeting[0].last_at,
            Some(at("2026-03-01T12:00:00.123456Z"))
        );
        let json = serde_json::to_value(&s).unwrap();
        assert_eq!(
            json["by_meeting"][0]["last_at"],
            "2026-03-01T12:00:00.123456Z"
        );
    }
}
