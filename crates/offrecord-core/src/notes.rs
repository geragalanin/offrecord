//! Writes AI meeting notes from a transcript and a template, or the user's own
//! instructions. Where they are kept: [`crate::note_files`].

use std::fmt::Write as _;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::config::Config;
use crate::llm::{JsonRequest, LlmClient, LlmError};
use crate::meeting::{FailedAttempt, Meeting, NotesFrom, ProviderInfo, StageStatus};
use crate::note_files::{self, Written};
use crate::pipeline;
use crate::pricing::{self, TokenUsage};
use crate::providers::{ResolveError, llm_candidates};
use crate::secrets;
use crate::templates::{self, Template};
use crate::time::Timestamp;
use crate::transcript::{Transcript, format_timestamp, speaker_name};
use crate::usage::{UsageKind, UsageRecord};

/// The notes in `summary.md` as JSON, for apps and agents.
pub const NOTES_JSON: &str = "notes.json";

#[derive(Debug, thiserror::Error)]
pub enum NotesError {
    #[error(transparent)]
    Provider(#[from] ResolveError),
    #[error(transparent)]
    Llm(#[from] LlmError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("the meeting has no transcript yet")]
    NoTranscript,
    #[error("unknown template `{0}`")]
    UnknownTemplate(String),
    #[error("say what the notes should contain")]
    NoInstructions,
    #[error("credential store: {0}")]
    Secrets(String),
    #[error("the model's notes did not have the expected shape: {0}")]
    Shape(String),
    #[error("every notes provider failed: {0}")]
    AllFailed(String),
    /// The model answered with every field empty, twice.
    #[error("the model returned empty notes")]
    Empty,
}

impl NotesError {
    /// Whether another provider might succeed where this one failed.
    pub fn should_failover(&self) -> bool {
        match self {
            // Any answer that is an error, 400 included: Claude answers with it
            // when the account's spending limit is reached.
            Self::Llm(_) | Self::Shape(_) | Self::Secrets(_) | Self::Empty => true,
            _ => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActionItem {
    pub task: String,
    /// Empty when nobody was named.
    pub owner: String,
    /// Empty when no deadline was mentioned.
    pub due: String,
    /// `mm:ss` or `hh:mm:ss` where it was agreed; empty if unknown.
    pub timestamp: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Notes {
    pub title: String,
    pub overview: String,
    pub notes_markdown: String,
    pub action_items: Vec<ActionItem>,
}

impl Notes {
    /// Nothing written (a model's empty answer).
    pub fn is_empty(&self) -> bool {
        self.title.trim().is_empty()
            && self.overview.trim().is_empty()
            && self.notes_markdown.trim().is_empty()
            && self.action_items.is_empty()
    }
}

/// Without a word about Offrecord: in an email to a client, a model took it for
/// the product that the call was about.
const SYSTEM: &str = "You write notes from the transcript of a meeting.\n\
You receive a transcript in which every line is `[timestamp] Speaker: text`.\n\
Rules:\n\
- Use only information from the transcript. Never invent facts, names, numbers or decisions.\n\
- Refer to people by the speaker names used in the transcript.\n\
- Write in the language given in the instructions; by default, the main language of the meeting.\n\
- When pointing to a moment, use the transcript timestamp in square brackets, e.g. [12:05].\n\
- Notes are Markdown: level-2 headings, short bullets, no tables unless they clearly help.\n\
- The title is a short, specific name for the meeting (at most 8 words), without dates.";

fn schema() -> serde_json::Value {
    json!({
        "type": "object",
        "properties": {
            "title": { "type": "string", "description": "Short specific meeting title" },
            "overview": { "type": "string", "description": "2-4 sentence summary of the meeting" },
            "notes_markdown": { "type": "string", "description": "Notes following the template, in Markdown" },
            "action_items": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "task": { "type": "string" },
                        "owner": { "type": "string", "description": "Who will do it; empty if not said" },
                        "due": { "type": "string", "description": "Deadline as said; empty if none" },
                        "timestamp": { "type": "string", "description": "Transcript timestamp; empty if unknown" }
                    },
                    "required": ["task", "owner", "due", "timestamp"],
                    "additionalProperties": false
                }
            }
        },
        "required": ["title", "overview", "notes_markdown", "action_items"],
        "additionalProperties": false
    })
}

/// The transcript as compact lines for the model.
pub fn transcript_for_model(meeting: &Meeting, transcript: &Transcript) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "Meeting: {}", meeting.title);
    let _ = writeln!(
        out,
        "Date: {}",
        meeting.started_at.strftime("%Y-%m-%d %H:%M UTC")
    );
    if !meeting.participants.is_empty() {
        let names: Vec<&str> = meeting
            .participants
            .iter()
            .map(|p| p.name.as_str())
            .collect();
        let _ = writeln!(out, "Participants: {}", names.join(", "));
    }
    let _ = writeln!(out, "\nTranscript:");
    for s in &transcript.segments {
        let time = format_timestamp(s.start_ms);
        // Without a speaker there is no name to give: "Unknown" would end up
        // in the notes as one.
        let _ = match s.speaker.as_deref() {
            Some(id) => {
                let name = speaker_name(&meeting.speakers, Some(id));
                writeln!(out, "[{time}] {name}: {}", s.text)
            }
            None => writeln!(out, "[{time}] {}", s.text),
        };
    }
    out
}

fn language_name(code: &str) -> String {
    let name = match code.split(['-', '_']).next().unwrap_or(code) {
        "en" => "English",
        "ru" => "Russian",
        "uk" => "Ukrainian",
        "es" => "Spanish",
        "de" => "German",
        "fr" => "French",
        "pt" => "Portuguese",
        "it" => "Italian",
        "pl" => "Polish",
        "tr" => "Turkish",
        "nl" => "Dutch",
        "zh" => "Chinese",
        "ja" => "Japanese",
        "ko" => "Korean",
        "ar" => "Arabic",
        "hi" => "Hindi",
        other => return other.to_string(),
    };
    name.to_string()
}

/// What to ask for. A template of the user's own and instructions for one
/// meeting are asked for in the same words, so that instructions saved as a
/// template go on giving the same.
fn instruction(prompt: &Prompt, language: Option<&str>) -> String {
    let language = match language {
        Some(code) => language_name(code),
        None => "the main language of the meeting".into(),
    };
    let (language, only) = if prompt.is_builtin {
        (format!("Write everything in {language}."), "")
    } else {
        (
            format!("Write everything in {language}, unless the instructions above name another."),
            " The title names the meeting, whatever the instructions ask for. If they ask for one \
             particular text, such as an email or a post, or say what to leave out, put just that \
             in `notes_markdown` and leave the overview and the action items empty.",
        )
    };
    format!(
        "{}\n\n{}\n\n{language}\n\nReturn the title, a short overview, the notes in Markdown \
         (`notes_markdown`, without repeating the title or overview) and every action item.{only}",
        prompt.heading, prompt.text
    )
}

/// What notes are written from, looked up.
struct Prompt {
    heading: String,
    text: String,
    is_builtin: bool,
    /// Of the template.
    name: Option<String>,
}

impl Prompt {
    fn of(from: &NotesFrom) -> Result<Self, NotesError> {
        match from {
            NotesFrom::Template(id) => templates::get(id)
                .map(Self::from)
                .ok_or_else(|| NotesError::UnknownTemplate(id.clone())),
            NotesFrom::Instructions(text) if text.trim().is_empty() => {
                Err(NotesError::NoInstructions)
            }
            NotesFrom::Instructions(text) => Ok(Self {
                heading: "Instructions from the user:".into(),
                text: text.trim().to_string(),
                is_builtin: false,
                name: None,
            }),
        }
    }
}

impl From<Template> for Prompt {
    fn from(t: Template) -> Self {
        Self {
            heading: format!("Template: {}", t.name),
            text: t.prompt,
            is_builtin: t.builtin,
            name: Some(t.name),
        }
    }
}

/// The notes as people read them. Parts without text are left out: own
/// instructions may ask for a single text.
pub fn render_markdown(notes: &Notes) -> String {
    let mut parts = Vec::new();
    let title = notes.title.trim();
    if !title.is_empty() {
        parts.push(format!("# {title}\n"));
    }
    for text in [&notes.overview, &notes.notes_markdown] {
        if !text.trim().is_empty() {
            parts.push(format!("{}\n", text.trim()));
        }
    }
    if !notes.action_items.is_empty() {
        let mut md = String::from("## Action items\n\n");
        for a in &notes.action_items {
            let _ = write!(md, "- [ ] {}", a.task.trim());
            if !a.owner.trim().is_empty() {
                let _ = write!(md, " — **{}**", a.owner.trim());
            }
            if !a.due.trim().is_empty() {
                let _ = write!(md, " (due {})", a.due.trim());
            }
            if !a.timestamp.trim().is_empty() {
                let ts = a.timestamp.trim().trim_matches(['[', ']']);
                let _ = write!(md, " [{ts}]");
            }
            md.push('\n');
        }
        parts.push(md);
    }
    parts.join("\n")
}

fn has_key(provider: &str) -> bool {
    secrets::has_api_key(provider)
}

/// Writes notes for a transcribed meeting, one more version of their kind
/// (`from`: `None` as [`note_files::usual`] says). Returns the outcome with
/// every paid request (empty answers included, whether or not notes came out),
/// for the caller's usage log; `meeting.json` gets them too.
pub async fn summarize_meeting(
    dir: &Path,
    cfg: &Config,
    from: Option<NotesFrom>,
) -> (Result<Notes, NotesError>, Vec<UsageRecord>) {
    let started = Meeting::update(dir, |m| {
        let from = from.unwrap_or_else(|| note_files::usual(dir, m, cfg));
        let stages = &mut m.stages;
        stages.set_notes(StageStatus::Running, None, Some(from.clone()));
        from
    });
    let (meeting, from) = match started {
        Ok(started) => started,
        Err(e) => return (Err(e.into()), Vec::new()),
    };
    let mut usage = Vec::new();
    let result = summarize(dir, cfg, &from, meeting, &mut usage).await;
    (result, usage)
}

async fn summarize(
    dir: &Path,
    cfg: &Config,
    from: &NotesFrom,
    meeting: Meeting,
    usage: &mut Vec<UsageRecord>,
) -> Result<Notes, NotesError> {
    let result = run(dir, cfg, from, &meeting, usage).await;
    let dir = Meeting::whereabouts(dir, &meeting.id)?;
    let old_title = meeting.title.clone();
    let (meeting, result) = Meeting::update_or(&dir, meeting, |m| {
        let result = result.and_then(|(notes, written)| {
            note_files::add(&dir, m, &notes, written, cfg)?;
            Ok(notes)
        });
        if result.is_err() {
            note_files::keep_going(&dir, m);
        }
        // Under the name that the meeting has now: most notes don't give it one.
        for record in usage.iter_mut() {
            record.meeting_title = Some(m.title.clone());
        }
        m.usage.extend(usage.iter().cloned());
        let (status, error) = match &result {
            Ok(_) => (StageStatus::Done, None),
            Err(e) => (StageStatus::Failed, Some(e.to_string())),
        };
        // From what: an older MCP server that saved the meeting meanwhile left it
        // out.
        m.stages.set_notes(status, error, Some(from.clone()));
        result
    })?;
    // The heading of transcript.md has the title.
    if meeting.title != old_title {
        let _ = pipeline::rerender_transcript(&dir);
    }
    result
}

/// The usage record of one notes request (or of two, for an empty answer
/// asked again).
/// `model` answered when `asked` was asked for: the same one, its dated name
/// (which has no price of its own) or, after a fallback, another.
fn notes_usage(
    provider: &str,
    model: &str,
    asked: &str,
    meeting: &Meeting,
    tokens: &TokenUsage,
) -> UsageRecord {
    UsageRecord {
        at: Timestamp::now(),
        kind: UsageKind::Notes,
        provider: provider.to_string(),
        model: model.to_string(),
        meeting_id: Some(meeting.id.clone()),
        meeting_title: Some(meeting.title.clone()),
        audio_ms: None,
        input_tokens: Some(tokens.input),
        output_tokens: Some(tokens.output),
        cache_read_tokens: Some(tokens.cache_read),
        cache_write_tokens: Some(tokens.cache_write),
        cost_usd: pricing::llm_cost(provider, model, tokens)
            .or_else(|| pricing::llm_cost(provider, asked, tokens)),
        cost_reported: tokens.reported_cost_usd.is_some(),
    }
}

async fn run(
    dir: &Path,
    cfg: &Config,
    from: &NotesFrom,
    meeting: &Meeting,
    usage: &mut Vec<UsageRecord>,
) -> Result<(Notes, Written), NotesError> {
    let transcript = Transcript::load(dir).map_err(|_| NotesError::NoTranscript)?;
    if transcript.segments.is_empty() {
        return Err(NotesError::NoTranscript);
    }
    let prompt = Prompt::of(from)?;

    let candidates = llm_candidates(cfg, &has_key)?;
    let language = cfg.summary.language.as_deref();
    let req = JsonRequest {
        system: SYSTEM.to_string(),
        document: transcript_for_model(meeting, &transcript),
        images: Vec::new(),
        instruction: instruction(&prompt, language),
        schema_name: "meeting_notes",
        schema: schema(),
        max_tokens: 16_000,
    };

    let mut failed: Vec<FailedAttempt> = Vec::new();
    let last = candidates.len() - 1;
    let mut outcome = None;
    for (i, resolved) in candidates.into_iter().enumerate() {
        // Every answer that came back is paid for, whatever happens next (an
        // empty answer, one that is not notes, a failed second request), so
        // what was spent is kept apart from the outcome.
        let mut spent = TokenUsage::default();
        let result = async {
            let key = secrets::get_api_key(resolved.provider.id)
                .map_err(|e| NotesError::Secrets(e.to_string()))?;
            let client = LlmClient::new(&resolved, key)?;
            // Models now and then answer with every field empty: ask again
            // once, then let the next provider try.
            for attempt in 1..=2 {
                let resp = client.complete_json(&req, &mut spent).await?;
                let notes: Notes = serde_json::from_value(resp.value)
                    .map_err(|e| NotesError::Shape(e.to_string()))?;
                if !notes.is_empty() {
                    return Ok::<_, NotesError>((notes, resp.model));
                }
                tracing::warn!(attempt, "the model returned empty notes");
            }
            Err(NotesError::Empty)
        }
        .await;
        if result.is_err() && spent != TokenUsage::default() {
            usage.push(notes_usage(
                resolved.provider.id,
                &resolved.model,
                &resolved.model,
                meeting,
                &spent,
            ));
        }
        match result {
            Ok((notes, served_by)) => {
                outcome = Some((resolved, (notes, served_by, spent)));
                break;
            }
            Err(e) if i < last && e.should_failover() => {
                tracing::warn!(
                    provider = resolved.provider.id,
                    "notes failed, trying the next provider: {e}"
                );
                failed.push(FailedAttempt {
                    provider: resolved.provider.id.to_string(),
                    model: resolved.model.clone(),
                    error: e.to_string(),
                });
            }
            Err(e) => {
                if failed.is_empty() {
                    return Err(e);
                }
                let mut msg = String::new();
                for f in &failed {
                    msg.push_str(&format!("{}: {}; ", f.provider, f.error));
                }
                return Err(NotesError::AllFailed(format!(
                    "{msg}{}: {e}",
                    resolved.provider.id
                )));
            }
        }
    }
    let (resolved, (notes, served_by, tokens)) =
        outcome.expect("loop returns on the last candidate");

    let (template, instructions) = match from {
        NotesFrom::Template(id) => (Some(id.clone()), None),
        NotesFrom::Instructions(_) => (None, Some(prompt.text)),
    };
    let by = ProviderInfo {
        provider: resolved.provider.id.to_string(),
        model: if served_by.is_empty() {
            resolved.model.clone()
        } else {
            served_by
        },
        at: Timestamp::now(),
        template,
        failed,
    };
    usage.push(notes_usage(
        &by.provider,
        &by.model,
        &resolved.model,
        meeting,
        &tokens,
    ));
    let written = Written {
        by,
        template_name: prompt.name,
        instructions,
    };
    Ok((notes, written))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meeting::Source;

    #[test]
    fn the_model_gets_the_date_in_utc() {
        let at: Timestamp = "2026-12-08T23:59:59.999Z".parse().unwrap();
        let m = Meeting::new("Sync", Source::Recorded, at);
        let t = Transcript {
            schema_version: crate::transcript::SCHEMA_VERSION,
            language: None,
            provider: "openai".into(),
            model: "m".into(),
            segments: vec![],
        };
        let text = transcript_for_model(&m, &t);
        assert!(
            text.starts_with("Meeting: Sync\nDate: 2026-12-08 23:59 UTC\n"),
            "{text}"
        );
    }

    #[test]
    fn empty_notes_are_recognized() {
        let empty = Notes {
            title: " ".into(),
            overview: String::new(),
            notes_markdown: String::new(),
            action_items: vec![],
        };
        assert!(empty.is_empty());
        let titled = Notes {
            title: "Weekly sync".into(),
            ..empty
        };
        assert!(!titled.is_empty());
    }

    #[test]
    fn renders_summary_markdown() {
        let notes = Notes {
            title: "Budget review".into(),
            overview: "We agreed on Q1.".into(),
            notes_markdown: "## Decisions\n\n- Approve budget".into(),
            action_items: vec![
                ActionItem {
                    task: "Send the deck".into(),
                    owner: "Anna".into(),
                    due: "Friday".into(),
                    timestamp: "[12:05]".into(),
                },
                ActionItem {
                    task: "Book a room".into(),
                    owner: String::new(),
                    due: String::new(),
                    timestamp: String::new(),
                },
            ],
        };
        let md = render_markdown(&notes);
        assert!(md.starts_with("# Budget review\n\nWe agreed on Q1.\n\n## Decisions"));
        assert!(md.contains("- [ ] Send the deck — **Anna** (due Friday) [12:05]\n"));
        assert!(md.contains("- [ ] Book a room\n"));
    }

    #[test]
    fn schema_is_strict() {
        let s = schema();
        assert_eq!(s["additionalProperties"], false);
        assert_eq!(
            s["properties"]["action_items"]["items"]["additionalProperties"],
            false
        );
    }

    #[test]
    fn leaves_out_what_there_is_no_text_for() {
        let email = Notes {
            title: "Budget review".into(),
            notes_markdown: "Hi Anna,\n\nThank you.\n".into(),
            ..Notes::default()
        };
        assert_eq!(
            render_markdown(&email),
            "# Budget review\n\nHi Anna,\n\nThank you.\n"
        );
        let untitled = Notes {
            title: String::new(),
            ..email
        };
        assert_eq!(render_markdown(&untitled), "Hi Anna,\n\nThank you.\n");
    }

    fn template(builtin: bool) -> Prompt {
        Prompt::from(Template {
            id: "t".into(),
            name: "Follow-up".into(),
            description: String::new(),
            prompt: "Write an email in German.".into(),
            builtin,
            customized: false,
        })
    }

    #[test]
    fn instruction_names_the_language() {
        let t = template(true);
        assert!(instruction(&t, Some("ru")).contains("Write everything in Russian."));
        assert!(instruction(&t, None).contains("in the main language of the meeting."));
        // The user's own words may name one.
        let own = instruction(&template(false), Some("ru"));
        assert!(own.contains("in Russian, unless the instructions above name another."));
    }

    #[test]
    fn instructions_ask_for_the_same_once_they_are_a_template() {
        let words = NotesFrom::Instructions(" Write an email in German.\n".into());
        let once = instruction(&Prompt::of(&words).unwrap(), None);
        let saved = instruction(&template(false), None);
        let after_heading = |s: &str| s.split_once("\n\n").unwrap().1.to_string();
        assert_eq!(after_heading(&once), after_heading(&saved));
        assert!(once.contains("leave the overview and the action items empty"));
        for said in [SYSTEM, &once, &saved] {
            assert!(!said.contains("Offrecord"), "it would turn up in the text");
        }
        assert!(!instruction(&template(true), None).contains("leave the overview"));
        let unknown = Prompt::of(&NotesFrom::Template("no-such-template".into()));
        assert!(matches!(unknown, Err(NotesError::UnknownTemplate(_))));
        let nothing = Prompt::of(&NotesFrom::Instructions(" \n".into()));
        assert!(matches!(nothing, Err(NotesError::NoInstructions)));
    }
}
