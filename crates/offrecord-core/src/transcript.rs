//! `transcript.json` (canonical) and `transcript.md` (human-readable).
//!
//! Segments reference speakers by id (`s1`, `s2`, `me`...). Display names live
//! in `meeting.json` (`speakers`), so renaming a speaker never rewrites the
//! transcript itself; only `transcript.md` is re-rendered.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::fsutil;
use crate::meeting::{Meeting, Speaker};
use crate::time;

pub const TRANSCRIPT_JSON: &str = "transcript.json";
pub const TRANSCRIPT_MD: &str = "transcript.md";
pub const SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Word {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Segment {
    pub start_ms: u64,
    pub end_ms: u64,
    /// Speaker id; see `Meeting::speakers` for display names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speaker: Option<String>,
    /// The speaker the transcription gave this line, once it was merged
    /// into another one (see `Meeting::merges`), so the two can be
    /// separated again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_speaker: Option<String>,
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub words: Vec<Word>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Transcript {
    pub schema_version: u32,
    /// Detected or requested language (BCP-47).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    pub provider: String,
    pub model: String,
    pub segments: Vec<Segment>,
}

impl Transcript {
    pub fn load(dir: &Path) -> std::io::Result<Self> {
        fsutil::read_json(&dir.join(TRANSCRIPT_JSON))
    }

    pub fn save(&self, dir: &Path) -> std::io::Result<()> {
        fsutil::write_json_atomic(&dir.join(TRANSCRIPT_JSON), self)
    }

    /// Gives the lines of `from` (`None`: lines without a speaker) to
    /// `into`, for one person the transcript split in two (a long
    /// recording is transcribed in parts). Moved lines keep their first
    /// speaker in `original_speaker`. Returns how many lines moved.
    pub fn merge_speaker(&mut self, from: Option<&str>, into: &str) -> usize {
        let mut moved = 0;
        for s in &mut self.segments {
            if s.speaker.as_deref() == from && from != Some(into) {
                if let Some(from) = from {
                    s.original_speaker.get_or_insert_with(|| from.to_string());
                }
                s.speaker = Some(into.to_string());
                moved += 1;
            }
        }
        moved
    }

    /// Gives the lines that the transcription gave to any of `originals`
    /// back to `to`: undoes merges. Returns how many lines moved.
    pub fn separate_speaker(&mut self, originals: &[&str], to: &str) -> usize {
        let mut moved = 0;
        for s in &mut self.segments {
            let Some(original) = s.original_speaker.as_deref() else {
                continue;
            };
            if !originals.contains(&original) {
                continue;
            }
            if s.speaker.as_deref() != Some(to) {
                s.speaker = Some(to.to_string());
                moved += 1;
            }
            if original == to {
                s.original_speaker = None;
            }
        }
        moved
    }

    /// Gives the lines of `from` that start at `starts` a speaker of their
    /// own. Returns how many lines moved.
    pub fn split_speaker(&mut self, from: &str, starts: &[u64], id: &str) -> usize {
        let mut moved = 0;
        for s in &mut self.segments {
            if s.speaker.as_deref() == Some(from) && starts.contains(&s.start_ms) {
                s.speaker = Some(id.to_string());
                s.original_speaker = None;
                moved += 1;
            }
        }
        moved
    }

    /// Speaker ids in order of first appearance.
    pub fn speaker_ids(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for s in &self.segments {
            if let Some(id) = &s.speaker
                && !out.contains(id)
            {
                out.push(id.clone());
            }
        }
        out
    }

    /// Total speaking time per speaker id.
    pub fn talk_time_ms(&self) -> BTreeMap<String, u64> {
        let mut out = BTreeMap::new();
        for s in &self.segments {
            if let Some(id) = &s.speaker {
                *out.entry(id.clone()).or_insert(0) += s.end_ms.saturating_sub(s.start_ms);
            }
        }
        out
    }
}

/// A word with an optional speaker, as returned by word-level providers.
#[derive(Debug, Clone, PartialEq)]
pub struct SpeakerWord {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
    pub speaker: Option<String>,
}

/// Groups words into readable segments: a new segment starts when the
/// speaker changes, after a long pause, or when a sentence ends and the
/// segment is already long.
pub fn segments_from_words(words: &[SpeakerWord]) -> Vec<Segment> {
    const PAUSE_MS: u64 = 1500;
    const SOFT_MAX_MS: u64 = 25_000;
    const HARD_MAX_MS: u64 = 60_000;

    let mut out: Vec<Segment> = Vec::new();
    for w in words {
        let text = w.text.trim();
        if text.is_empty() {
            continue;
        }
        let start_new = match out.last() {
            None => true,
            Some(cur) => {
                let duration = w.end_ms.saturating_sub(cur.start_ms);
                let ends_sentence = cur.text.ends_with(['.', '!', '?', '…', '。', '？', '！']);
                cur.speaker != w.speaker
                    || w.start_ms.saturating_sub(cur.end_ms) > PAUSE_MS
                    || (duration > SOFT_MAX_MS && ends_sentence)
                    || duration > HARD_MAX_MS
            }
        };
        if start_new {
            out.push(Segment {
                start_ms: w.start_ms,
                end_ms: w.end_ms,
                speaker: w.speaker.clone(),
                original_speaker: None,
                text: String::new(),
                words: Vec::new(),
            });
        }
        let cur = out.last_mut().expect("pushed above");
        if !cur.text.is_empty() && !starts_with_punctuation(text) {
            cur.text.push(' ');
        }
        cur.text.push_str(text);
        cur.end_ms = cur.end_ms.max(w.end_ms);
        cur.words.push(Word {
            start_ms: w.start_ms,
            end_ms: w.end_ms,
            text: text.to_string(),
        });
    }
    out
}

fn starts_with_punctuation(s: &str) -> bool {
    s.starts_with([',', '.', '!', '?', ';', ':', '…', '、', '。'])
}

/// Words as one line of text (no space before punctuation).
pub(crate) fn join_words<'a>(words: impl IntoIterator<Item = &'a str>) -> String {
    let mut text = String::new();
    for w in words {
        let w = w.trim();
        if w.is_empty() {
            continue;
        }
        if !text.is_empty() && !starts_with_punctuation(w) {
            text.push(' ');
        }
        text.push_str(w);
    }
    text
}

/// `hh:mm:ss` (or `mm:ss` under an hour).
pub fn format_timestamp(ms: u64) -> String {
    let total = ms / 1000;
    let (h, m, s) = (total / 3600, (total % 3600) / 60, total % 60);
    if h > 0 {
        format!("{h:02}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

/// Display name of a speaker id.
pub fn speaker_name(speakers: &BTreeMap<String, Speaker>, id: Option<&str>) -> String {
    match id {
        Some(id) => speakers
            .get(id)
            .map(|s| s.name.clone())
            .unwrap_or_else(|| id.to_string()),
        None => "Unknown".to_string(),
    }
}

/// Renders `transcript.md`; consecutive segments of the same speaker merge
/// into one paragraph block, lines without a speaker stand alone.
pub fn render_markdown(meeting: &Meeting, transcript: &Transcript) -> String {
    let mut md = String::new();
    let _ = writeln!(md, "# {}", meeting.title);
    let local = time::local(meeting.started_at);
    let _ = write!(md, "\n{}", local.strftime("%Y-%m-%d %H:%M"));
    if let Some(d) = meeting.duration_ms {
        let _ = write!(md, " · {}", format_timestamp(d));
    }
    let _ = writeln!(md);

    let mut last_speaker: Option<&str> = None;
    for seg in &transcript.segments {
        let speaker = seg.speaker.as_deref();
        match speaker {
            // Nobody to name: every line keeps its time instead.
            None => {
                let _ = writeln!(md, "\n[{}] {}", format_timestamp(seg.start_ms), seg.text);
            }
            Some(_) => {
                if last_speaker != speaker {
                    let _ = write!(
                        md,
                        "\n**{}** [{}]\n",
                        speaker_name(&meeting.speakers, speaker),
                        format_timestamp(seg.start_ms)
                    );
                }
                let _ = writeln!(md, "{}", seg.text);
            }
        }
        last_speaker = speaker;
    }
    md
}

/// Writes `transcript.md` next to `transcript.json`.
pub fn write_markdown(
    dir: &Path,
    meeting: &Meeting,
    transcript: &Transcript,
) -> std::io::Result<()> {
    fsutil::write_atomic(
        &dir.join(TRANSCRIPT_MD),
        render_markdown(meeting, transcript).as_bytes(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merging_a_speaker_moves_its_lines() {
        let seg = |speaker: Option<&str>| Segment {
            start_ms: 0,
            end_ms: 1,
            speaker: speaker.map(Into::into),
            original_speaker: None,
            text: "x".into(),
            words: vec![],
        };
        let mut t = Transcript {
            schema_version: SCHEMA_VERSION,
            language: None,
            provider: "openai".into(),
            model: "m".into(),
            segments: vec![seg(Some("s1")), seg(Some("s3")), seg(None), seg(Some("s3"))],
        };
        assert_eq!(t.merge_speaker(Some("s3"), "s1"), 2);
        assert_eq!(t.speaker_ids(), ["s1"]);
        assert_eq!(t.merge_speaker(None, "s1"), 1);
        assert_eq!(t.merge_speaker(Some("s1"), "s1"), 0);
        assert!(
            t.segments
                .iter()
                .all(|s| s.speaker.as_deref() == Some("s1"))
        );
    }
    use crate::meeting::Source;
    use crate::time::Timestamp;

    fn w(start: u64, end: u64, text: &str, speaker: &str) -> SpeakerWord {
        SpeakerWord {
            start_ms: start,
            end_ms: end,
            text: text.into(),
            speaker: Some(speaker.into()),
        }
    }

    #[test]
    fn groups_words_by_speaker_and_pause() {
        let words = vec![
            w(0, 300, "Hello", "s1"),
            w(300, 600, "everyone", "s1"),
            w(600, 700, ".", "s1"),
            w(800, 1000, "Hi", "s2"),
            w(5000, 5300, "Again", "s2"),
        ];
        let segs = segments_from_words(&words);
        assert_eq!(segs.len(), 3);
        assert_eq!(segs[0].text, "Hello everyone.");
        assert_eq!(segs[0].end_ms, 700);
        assert_eq!(segs[1].speaker.as_deref(), Some("s2"));
        assert_eq!(segs[2].start_ms, 5000);
    }

    #[test]
    fn lines_without_a_speaker_keep_their_times() {
        let line = |start_ms, text: &str| Segment {
            start_ms,
            end_ms: start_ms + 1000,
            speaker: None,
            original_speaker: None,
            text: text.into(),
            words: vec![],
        };
        let t = Transcript {
            schema_version: SCHEMA_VERSION,
            language: None,
            provider: "openai".into(),
            model: "gpt-transcribe".into(),
            segments: vec![line(1_000, "One."), line(65_000, "Two.")],
        };
        let md = render_markdown(
            &Meeting::new("Import", Source::Imported, Timestamp::now()),
            &t,
        );
        assert!(md.ends_with("\n[00:01] One.\n\n[01:05] Two.\n"), "{md}");
    }

    #[test]
    fn the_heading_has_the_local_date() {
        let at = jiff::civil::date(2026, 12, 8)
            .at(14, 30, 59, 999_000_000)
            .to_zoned_datetime(crate::time::TimeZone::system())
            .unwrap()
            .timestamp();
        let mut m = Meeting::new("Sync", Source::Recorded, at);
        m.duration_ms = Some(65_000);
        let t = Transcript {
            schema_version: SCHEMA_VERSION,
            language: None,
            provider: "openai".into(),
            model: "m".into(),
            segments: vec![],
        };
        let md = render_markdown(&m, &t);
        assert!(
            md.starts_with("# Sync\n\n2026-12-08 14:30 · 01:05\n"),
            "{md}"
        );
    }

    #[test]
    fn markdown_uses_speaker_names_and_merges_blocks() {
        let mut m = Meeting::new("Sync", Source::Recorded, Timestamp::now());
        m.speakers.insert("s1".into(), Speaker::new("Anna", false));
        let t = Transcript {
            schema_version: SCHEMA_VERSION,
            language: Some("en".into()),
            provider: "test".into(),
            model: "m".into(),
            segments: vec![
                Segment {
                    start_ms: 0,
                    end_ms: 1000,
                    speaker: Some("s1".into()),
                    original_speaker: None,
                    text: "One.".into(),
                    words: vec![],
                },
                Segment {
                    start_ms: 1000,
                    end_ms: 2000,
                    speaker: Some("s1".into()),
                    original_speaker: None,
                    text: "Two.".into(),
                    words: vec![],
                },
                Segment {
                    start_ms: 65_000,
                    end_ms: 66_000,
                    speaker: Some("s2".into()),
                    original_speaker: None,
                    text: "Three.".into(),
                    words: vec![],
                },
            ],
        };
        let md = render_markdown(&m, &t);
        assert!(md.contains("**Anna** [00:00]\nOne.\nTwo.\n"));
        assert!(md.contains("**s2** [01:05]\nThree."));
        assert_eq!(t.talk_time_ms()["s1"], 2000);
        assert_eq!(t.speaker_ids(), vec!["s1", "s2"]);
    }
}
