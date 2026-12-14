//! What AI processing cost, per request. Each successful request is stored
//! in the meeting's `meeting.json` and in `<app data>/usage.jsonl`, so the
//! history survives deleting meetings.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;

use chrono::{DateTime, Datelike, Local, NaiveDate, TimeZone, Utc};
use serde::{Deserialize, Serialize};

use crate::paths;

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
    pub at: DateTime<Utc>,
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
    /// Start of the period (inclusive) in UTC; `None` for all time.
    pub fn start(self, now: DateTime<Local>) -> Option<DateTime<Utc>> {
        let midnight = |d: NaiveDate| {
            Local
                .from_local_datetime(&d.and_hms_opt(0, 0, 0).expect("valid"))
                .earliest()
                .map(|t| t.with_timezone(&Utc))
        };
        let today = now.date_naive();
        match self {
            Self::Last7Days => midnight(today - chrono::Days::new(6)),
            Self::Last30Days => midnight(today - chrono::Days::new(29)),
            Self::ThisMonth => midnight(today.with_day(1).expect("day 1")),
            Self::ThisYear => midnight(NaiveDate::from_ymd_opt(today.year(), 1, 1).expect("jan 1")),
            Self::All => None,
        }
    }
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
    pub last_at: Option<DateTime<Utc>>,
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
    since: Option<DateTime<Utc>>,
    now: DateTime<Local>,
) -> Summary {
    let month_start = Period::ThisMonth.start(now);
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
        let day = r.at.with_timezone(&Local).format("%Y-%m-%d").to_string();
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
    use super::*;

    fn rec(
        days_ago: i64,
        kind: UsageKind,
        provider: &str,
        cost: Option<f64>,
        meeting: &str,
    ) -> UsageRecord {
        UsageRecord {
            at: Utc::now() - chrono::Duration::days(days_ago),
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

        let now = Local::now();
        let week = summarize(&read, Period::Last7Days.start(now), now);
        assert!((week.total_usd - 0.15).abs() < 1e-9);
        assert!((week.transcription_usd - 0.10).abs() < 1e-9);
        assert_eq!(week.unpriced_requests, 1);
        assert_eq!(week.meetings, 2);
        assert_eq!(week.by_provider[0].provider, "xai");
        assert_eq!(week.audio_ms, 3_600_000);
        assert_eq!(week.tokens, 2400);

        let all = summarize(&read, None, now);
        assert!((all.total_usd - 0.51).abs() < 1e-9);
        assert_eq!(all.meetings, 3);
        assert_eq!(all.by_meeting[0].meeting_id, "a", "newest first");
    }

    #[test]
    fn missing_log_is_empty() {
        assert!(read_from(Path::new("/nonexistent/usage.jsonl")).is_empty());
    }
}
