//! Transcript export formats.

use std::fmt::Write as _;

use crate::meeting::Meeting;
use crate::transcript::{Segment, Transcript, format_timestamp, render_markdown, speaker_name};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Markdown,
    Text,
    Srt,
    Vtt,
}

impl Format {
    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "md" | "markdown" => Some(Self::Markdown),
            "txt" | "text" => Some(Self::Text),
            "srt" => Some(Self::Srt),
            "vtt" | "webvtt" => Some(Self::Vtt),
            _ => None,
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Markdown => "md",
            Self::Text => "txt",
            Self::Srt => "srt",
            Self::Vtt => "vtt",
        }
    }
}

fn subtitle_time(ms: u64, sep: char) -> String {
    let (h, m, s, milli) = (
        ms / 3_600_000,
        (ms / 60_000) % 60,
        (ms / 1000) % 60,
        ms % 1000,
    );
    format!("{h:02}:{m:02}:{s:02}{sep}{milli:03}")
}

/// The name in front of a line, with what separates them; nothing when the
/// transcript doesn't say who spoke.
fn named(meeting: &Meeting, s: &Segment, name: impl Fn(&str) -> String) -> String {
    match s.speaker.as_deref() {
        Some(id) => name(&speaker_name(&meeting.speakers, Some(id))),
        None => String::new(),
    }
}

pub fn render(format: Format, meeting: &Meeting, transcript: &Transcript) -> String {
    let mut out = String::new();
    match format {
        Format::Markdown => out = render_markdown(meeting, transcript),
        Format::Text => {
            for s in &transcript.segments {
                let _ = writeln!(
                    out,
                    "[{}] {}{}",
                    format_timestamp(s.start_ms),
                    named(meeting, s, |n| format!("{n}: ")),
                    s.text
                );
            }
        }
        Format::Srt => {
            for (i, s) in transcript.segments.iter().enumerate() {
                let _ = write!(
                    out,
                    "{}\n{} --> {}\n{}{}\n\n",
                    i + 1,
                    subtitle_time(s.start_ms, ','),
                    subtitle_time(s.end_ms.max(s.start_ms + 500), ','),
                    named(meeting, s, |n| format!("{n}: ")),
                    s.text
                );
            }
        }
        Format::Vtt => {
            out.push_str("WEBVTT\n\n");
            for s in &transcript.segments {
                let _ = write!(
                    out,
                    "{} --> {}\n{}{}\n\n",
                    subtitle_time(s.start_ms, '.'),
                    subtitle_time(s.end_ms.max(s.start_ms + 500), '.'),
                    named(meeting, s, |n| format!("<v {n}>")),
                    s.text
                );
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meeting::{Source, Speaker};
    use crate::time::Timestamp;
    use crate::transcript::SCHEMA_VERSION;

    #[test]
    fn subtitles() {
        let mut m = Meeting::new("T", Source::Imported, Timestamp::now());
        m.speakers.insert("s1".into(), Speaker::new("Anna", false));
        let mut t = Transcript {
            schema_version: SCHEMA_VERSION,
            language: None,
            provider: "x".into(),
            model: "m".into(),
            segments: vec![Segment {
                start_ms: 3_723_456,
                end_ms: 3_725_000,
                speaker: Some("s1".into()),
                original_speaker: None,
                text: "Hi".into(),
                words: vec![],
            }],
        };
        assert_eq!(
            render(Format::Srt, &m, &t),
            "1\n01:02:03,456 --> 01:02:05,000\nAnna: Hi\n\n"
        );
        assert!(render(Format::Vtt, &m, &t).contains("01:02:03.456 --> 01:02:05.000\n<v Anna>Hi"));
        assert_eq!(render(Format::Text, &m, &t), "[01:02:03] Anna: Hi\n");
        assert_eq!(Format::parse("SRT"), Some(Format::Srt));

        // A transcript that doesn't say who spoke.
        t.segments[0].speaker = None;
        assert!(render(Format::Srt, &m, &t).ends_with("05,000\nHi\n\n"));
        assert!(render(Format::Vtt, &m, &t).ends_with("05.000\nHi\n\n"));
        assert_eq!(render(Format::Text, &m, &t), "[01:02:03] Hi\n");
    }
}
