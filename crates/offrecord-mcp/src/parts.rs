//! Cuts a transcript into answers that AI apps take whole.
//!
//! Apps limit a tool's answer: Codex and ChatGPT cut it at about 10,000
//! tokens by default, Claude Code moves more than 50,000 characters to a
//! file. A cut answer looks like the whole meeting to the agent, so a long
//! transcript is returned in parts that say what they are.

use std::collections::BTreeMap;

use offrecord_core::meeting::Speaker;
use offrecord_core::transcript::{Transcript, format_timestamp, speaker_name};

/// Codex counts a token per 4 bytes; this leaves room for its JSON. In bytes,
/// because Cyrillic or CJK text takes more tokens per character.
pub const MAX_BYTES: usize = 32_000;
/// Some transcription models return minutes of speech as one line.
const MAX_LINE_BYTES: usize = 8_000;

#[derive(Debug)]
pub struct Line {
    pub start_ms: u64,
    pub end_ms: u64,
    /// `[time] Speaker: text`.
    pub text: String,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Part {
    /// Positions in the list of lines.
    pub lines: Vec<usize>,
    /// The first line that didn't fit.
    pub next: Option<usize>,
}

/// A line as agents read it. Without a speaker nobody is named: "Unknown"
/// would pass for one person who said it all.
pub fn line_text(start_ms: u64, speaker: Option<&str>, text: &str) -> String {
    let time = format_timestamp(start_ms);
    match speaker {
        Some(speaker) => format!("[{time}] {speaker}: {text}"),
        None => format!("[{time}] {text}"),
    }
}

/// The transcript as lines. Their numbers don't depend on what is asked for,
/// so a part can start where the last one ended: several lines can share a
/// second, so a time would repeat or lose some.
pub fn lines(
    t: &Transcript,
    speakers: &BTreeMap<String, Speaker>,
    duration_ms: Option<u64>,
) -> Vec<Line> {
    t.segments
        .iter()
        .enumerate()
        .flat_map(|(i, s)| {
            let id = s.speaker.as_deref();
            let speaker = id.map(|id| speaker_name(speakers, Some(id)));
            // Models that return only text give minutes of speech no end: it
            // lasts until the next line.
            let end_ms = if s.end_ms > s.start_ms {
                s.end_ms
            } else {
                let next = t.segments.get(i + 1).map(|n| n.start_ms);
                next.or(duration_ms).unwrap_or(0).max(s.start_ms)
            };
            split(&s.text, MAX_LINE_BYTES)
                .into_iter()
                .map(|text| Line {
                    start_ms: s.start_ms,
                    end_ms,
                    text: line_text(s.start_ms, speaker.as_deref(), text),
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

/// The lines between `start` and `end` from line `from` on, as many as fit.
pub fn part(
    lines: &[Line],
    from: Option<usize>,
    start_ms: u64,
    end_ms: u64,
    max_bytes: usize,
) -> Part {
    let mut part = Part {
        lines: Vec::new(),
        next: None,
    };
    let mut bytes = 0;
    for (i, line) in lines.iter().enumerate() {
        // Agents fill in parameters they don't need (`from_line: 0`), so each
        // one narrows the range and none replaces another.
        if from.is_some_and(|from| i < from) || line.end_ms < start_ms || line.start_ms > end_ms {
            continue;
        }
        bytes += line.text.len() + 1;
        if bytes > max_bytes && !part.lines.is_empty() {
            part.next = Some(i);
            break;
        }
        part.lines.push(i);
    }
    part
}

/// The beginning of a text that is over `max` bytes, marked as cut.
pub fn shorten(text: &str, max: usize) -> String {
    match split(text, max).as_slice() {
        [whole] => whole.to_string(),
        pieces => format!("{}…", pieces[0]),
    }
}

/// Cuts text at spaces into pieces of at most `max` bytes.
fn split(text: &str, max: usize) -> Vec<&str> {
    let mut pieces = Vec::new();
    let mut rest = text;
    while rest.len() > max {
        let mut cut = max;
        while !rest.is_char_boundary(cut) {
            cut -= 1;
        }
        // Languages without spaces are cut between characters.
        let at = rest[..cut].rfind(' ').filter(|&i| i > 0).unwrap_or(cut);
        pieces.push(&rest[..at]);
        rest = rest[at..].trim_start();
    }
    pieces.push(rest);
    pieces
}

#[cfg(test)]
mod tests {
    use super::*;
    use offrecord_core::transcript::{SCHEMA_VERSION, Segment};

    fn transcript(texts: &[(u64, u64, String)]) -> Transcript {
        Transcript {
            schema_version: SCHEMA_VERSION,
            language: None,
            provider: "x".into(),
            model: "m".into(),
            segments: texts
                .iter()
                .map(|(start_ms, end_ms, text)| Segment {
                    start_ms: *start_ms,
                    end_ms: *end_ms,
                    speaker: None,
                    original_speaker: None,
                    text: text.clone(),
                    words: vec![],
                })
                .collect(),
        }
    }

    #[test]
    fn a_line_without_a_speaker_names_nobody() {
        let t = transcript(&[(61_000, 62_000, "Hello.".into())]);
        let all = lines(&t, &BTreeMap::new(), None);
        assert_eq!(all[0].text, "[01:01] Hello.");
    }

    /// Follows `next` until the end, as an agent would.
    fn read_all(lines: &[Line], start_ms: u64, end_ms: u64, max: usize) -> Vec<Vec<usize>> {
        let mut parts = Vec::new();
        let mut from = None;
        loop {
            let p = part(lines, from, start_ms, end_ms, max);
            parts.push(p.lines);
            match p.next {
                Some(next) => from = Some(next),
                None => return parts,
            }
        }
    }

    #[test]
    fn parts_cover_every_line_once_and_fit() {
        // Ten lines in each second: a time could not tell them apart.
        let t = transcript(
            &(0..1000u64)
                .map(|i| {
                    (
                        i / 10 * 1000,
                        i / 10 * 1000 + 900,
                        format!("слово {i} ").repeat(5),
                    )
                })
                .collect::<Vec<_>>(),
        );
        let lines = lines(&t, &BTreeMap::new(), None);
        let parts = read_all(&lines, 0, u64::MAX, MAX_BYTES);
        assert!(parts.len() > 2);
        assert_eq!(parts.concat(), (0..1000).collect::<Vec<_>>());
        for p in &parts {
            let bytes: usize = p.iter().map(|&i| lines[i].text.len() + 1).sum();
            assert!(bytes <= MAX_BYTES, "{bytes}");
        }
    }

    #[test]
    fn a_range_is_cut_the_same_way() {
        let t = transcript(
            &(0..100u64)
                .map(|i| (i * 1000, i * 1000 + 900, "word ".repeat(10)))
                .collect::<Vec<_>>(),
        );
        let lines = lines(&t, &BTreeMap::new(), None);
        let parts = read_all(&lines, 10_000, 50_000, 500);
        assert!(parts.len() > 2);
        assert_eq!(parts.concat(), (10..=50).collect::<Vec<_>>());
    }

    #[test]
    fn from_line_narrows_the_range_and_does_not_replace_it() {
        let t = transcript(
            &(0..100u64)
                .map(|i| (i * 1000, i * 1000 + 900, "word".into()))
                .collect::<Vec<_>>(),
        );
        let lines = lines(&t, &BTreeMap::new(), None);
        let got = |from| part(&lines, from, 10_000, 12_000, MAX_BYTES).lines;
        assert_eq!(got(None), [10, 11, 12]);
        assert_eq!(got(Some(0)), [10, 11, 12]);
        assert_eq!(got(Some(11)), [11, 12]);
        assert!(got(Some(50)).is_empty());
    }

    #[test]
    fn a_line_without_an_end_lasts_until_the_next_one() {
        let ten = 600_000;
        let t = transcript(&[(0, 0, "first".into()), (ten, ten, "second".into())]);
        let lines = lines(&t, &BTreeMap::new(), Some(2 * ten));
        let at = |minute: u64| {
            let ms = minute * 60_000;
            part(&lines, None, ms, ms + 1000, MAX_BYTES).lines
        };
        assert_eq!(at(5), [0]);
        assert_eq!(at(15), [1]);
        assert!(at(25).is_empty());
    }

    #[test]
    fn shorten_marks_what_it_cut() {
        assert_eq!(shorten("short", 10), "short");
        assert_eq!(shorten("one two three", 8), "one two…");
        assert_eq!(shorten("会議会議", 7), "会議…");
    }

    #[test]
    fn an_hour_in_one_line_is_cut_too() {
        for text in ["word ".repeat(20_000), "会議".repeat(20_000)] {
            let t = transcript(&[(0, 3_600_000, text.clone())]);
            let lines = lines(&t, &BTreeMap::new(), None);
            assert!(lines.iter().all(|l| l.text.len() < MAX_LINE_BYTES + 100));
            assert!(read_all(&lines, 0, u64::MAX, MAX_BYTES).len() > 2);
            let letters = |s: &str| s.chars().filter(|c| !c.is_whitespace()).count();
            let prefix = letters("[00:00] Unknown: ").max(letters("[00:00] : "));
            let got: usize = lines.iter().map(|l| letters(&l.text)).sum();
            assert!(got >= letters(&text) && got <= letters(&text) + lines.len() * prefix);
        }
    }

    #[test]
    fn a_line_over_the_limit_is_returned_alone() {
        let t = transcript(&[(0, 1, "a".repeat(50)), (1, 2, "b".repeat(50))]);
        let lines = lines(&t, &BTreeMap::new(), None);
        assert_eq!(read_all(&lines, 0, u64::MAX, 10), vec![vec![0], vec![1]]);
    }
}
