//! The notes a meeting has, as files in its folder: several kinds (one per
//! template, and those by the user's own instructions), and of each kind a
//! version per time it was written.
//!
//! One version is the main one, `summary.md` with `notes.json`: what people
//! find in the folder, what agents read first and what names the meeting. It
//! is the newest of the kind the meeting got first. All others are in
//! `notes/`, two files each:
//!
//! ```text
//! notes/2026-12-22 15.12.40 Key takeaways.json   the notes, by whom and from what
//! notes/2026-12-22 15.12.40 Key takeaways.md     the same to read, or to edit
//! ```
//!
//! A version tells about itself, and there is no list of them elsewhere. One in
//! `meeting.json` would be lost as soon as an older Offrecord saves that file
//! (an agent's server that still runs after an update, another computer with
//! the same synced library).
//!
//! Versions are told apart by when they were written ([`ProviderInfo::at`]),
//! which stays the same when one moves between the two places. A version is
//! complete in `notes/` before it becomes the main one, and the main one before
//! it gives up the place. So whatever stops a change half-way (a crash, a full
//! disk, a program that holds `summary.md` open on Windows) loses nothing, and
//! the next change goes on from there ([`settle`]). A file that is there and
//! can't be read just now (still in the cloud, no permission) is never taken for
//! a missing one: it isn't moved, replaced or removed.

use std::cmp::Reverse;
use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config::Config;
use crate::fsutil;
use crate::index::SUMMARY_MD;
use crate::meeting::{Meeting, NotesFrom, ProviderInfo, StageStatus};
use crate::notes::{NOTES_JSON, Notes, render_markdown};
use crate::templates::{self, DEFAULT_TEMPLATE, Template};
use crate::time::{self, Timestamp};

/// Folder of the versions that are not the main one.
pub const NOTES_DIR: &str = "notes";
/// What notes by the user's own instructions are called.
pub const CUSTOM_NOTES: &str = "Custom notes";
/// Maximum characters of the kind's name in a file name.
const MAX_NAME_CHARS: usize = 40;

/// Who wrote notes, when and from what.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Written {
    /// Without a `template` for the user's own instructions.
    #[serde(flatten)]
    pub by: ProviderInfo,
    /// What the template was called: it may be deleted since.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template_name: Option<String>,
    /// The user's own words, in notes without a template.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
}

impl Written {
    pub fn from(&self) -> NotesFrom {
        match (&self.by.template, &self.instructions) {
            (Some(id), _) => NotesFrom::Template(id.clone()),
            (None, Some(text)) => NotesFrom::Instructions(text.clone()),
            // A `summary.md` that Offrecord didn't write.
            (None, None) => NotesFrom::Template(DEFAULT_TEMPLATE.into()),
        }
    }

    /// What this kind of notes is called.
    pub fn kind_name(&self) -> String {
        match self.from() {
            NotesFrom::Instructions(_) => CUSTOM_NOTES.into(),
            NotesFrom::Template(id) => templates::get(&id)
                .map(|t| t.name)
                .or_else(|| self.template_name.clone())
                .unwrap_or(id),
        }
    }
}

/// One version of a meeting's notes.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Version {
    #[serde(flatten)]
    pub written: Written,
    /// As in its file, with what the user changed there.
    pub markdown: String,
    /// It is `summary.md`.
    pub main: bool,
    /// The Markdown file as it is, to move it without touching what an editor
    /// made of it.
    #[serde(skip)]
    raw: Vec<u8>,
    #[serde(skip)]
    notes: Notes,
    /// Its name in `notes/`, without the extension.
    #[serde(skip)]
    stem: Option<String>,
    #[serde(skip)]
    files: Files,
}

/// What came out of reading the two files of a version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Files {
    Whole,
    /// There is no Markdown: the text is the one in the JSON.
    NoMarkdown,
    /// One of them can't be read just now. It shows as far as it goes, and stays
    /// as it is: moving it would lose the rest.
    Unreadable,
}

impl Version {
    fn new(notes: &Notes, written: Written) -> Self {
        let markdown = render_markdown(notes);
        Self {
            written,
            raw: markdown.clone().into_bytes(),
            markdown,
            main: false,
            notes: notes.clone(),
            stem: None,
            files: Files::NoMarkdown,
        }
    }

    /// The Markdown file, in the meeting's folder `dir`.
    pub fn path(&self, dir: &Path) -> PathBuf {
        match &self.stem {
            Some(stem) => dir.join(NOTES_DIR).join(format!("{stem}.md")),
            None => dir.join(SUMMARY_MD),
        }
    }

    fn at(&self) -> Timestamp {
        self.written.by.at
    }

    fn is_same_kind(&self, other: &Self) -> bool {
        self.written.from().is_same_kind(&other.written.from())
    }

    fn is_unreadable(&self) -> bool {
        self.files == Files::Unreadable
    }

    /// The same version with the same text, in another place. One without its
    /// Markdown is what a change left that stopped half-way.
    fn is_copy_of(&self, other: &Self) -> bool {
        let is_known = !self.is_unreadable() && !other.is_unreadable();
        let is_same_text = self.files == Files::NoMarkdown || self.raw == other.raw;
        is_known && self.at() == other.at() && is_same_text
    }

    fn standing(&self) -> Standing {
        match self.written.from() {
            NotesFrom::Instructions(_) => Standing::Custom,
            NotesFrom::Template(id) if templates::get(&id).is_none() => Standing::Orphaned,
            NotesFrom::Template(_) => Standing::Full,
        }
    }
}

/// How well notes can stand for the meeting, the least first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Standing {
    /// Own instructions can ask for anything, such as an email: these are the
    /// main notes only as long as there are no others.
    Custom,
    /// Their template was deleted, or is on another computer with the same
    /// library. Nothing here can write them again, and as the main ones they
    /// would stay with an old transcript for good. So they give up the place,
    /// but only to the notes that come by themselves ([`usual`]).
    Orphaned,
    Full,
}

/// `notes.json` and the JSON files in `notes/`.
#[derive(Serialize, Deserialize)]
struct NotesFile {
    #[serde(flatten)]
    notes: Notes,
    /// Missing in a `notes.json` from before there were versions, or by an
    /// older Offrecord: `meeting.json` tells then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    written: Option<Written>,
}

/// The version in `summary.md`. An error when that is there and can't be read
/// just now: it must not pass for none, and be written over.
fn main_version(dir: &Path, m: &Meeting) -> io::Result<Option<Version>> {
    let path = dir.join(SUMMARY_MD);
    let Some(raw) = read_file(&path)? else {
        return Ok(None);
    };
    let markdown = decode(&raw);
    if markdown.trim().is_empty() {
        return Ok(None);
    }
    let (notes, written, files) = match fsutil::read_json::<NotesFile>(&dir.join(NOTES_JSON)) {
        Ok(file) => (file.notes, file.written, Files::Whole),
        // Not there, or not by Offrecord.
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::InvalidData
            ) =>
        {
            (Notes::default(), None, Files::Whole)
        }
        // By whom and from what isn't known then.
        Err(_) => (Notes::default(), None, Files::Unreadable),
    };
    let known = || {
        m.summary.clone().map(|by| Written {
            by,
            template_name: None,
            instructions: None,
        })
    };
    // Neither knows about it: somebody put the file there.
    let found = || Written {
        by: ProviderInfo {
            provider: String::new(),
            model: String::new(),
            at: std::fs::metadata(&path)
                .and_then(|f| f.modified())
                .ok()
                .and_then(|t| Timestamp::try_from(t).ok())
                .unwrap_or(m.started_at),
            template: None,
            failed: Vec::new(),
        },
        template_name: None,
        instructions: None,
    };
    Ok(Some(Version {
        written: written.or_else(known).unwrap_or_else(found),
        markdown,
        main: true,
        raw,
        notes,
        stem: None,
        files,
    }))
}

/// `None` when there is no such file.
fn read_file(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Text as an editor may have saved it: in UTF-8, or in UTF-16 with a mark at
/// the beginning (Windows). In any other encoding some letters come out as `�`,
/// which is better than no notes, and the file itself stays as it is.
fn decode(bytes: &[u8]) -> String {
    let utf16 = |unit: fn([u8; 2]) -> u16| {
        let (pairs, _) = bytes[2..].as_chunks::<2>();
        let units: Vec<u16> = pairs.iter().map(|pair| unit(*pair)).collect();
        String::from_utf16_lossy(&units)
    };
    match bytes {
        [0xff, 0xfe, ..] => utf16(u16::from_le_bytes),
        [0xfe, 0xff, ..] => utf16(u16::from_be_bytes),
        [0xef, 0xbb, 0xbf, text @ ..] | text => String::from_utf8_lossy(text).into_owned(),
    }
}

/// A name as the folder lists it, in the form that leads to the file. On drives
/// such as HFS+ and exFAT a Mac lists "й" as two characters, whatever the file was
/// called: that compares as another name, and doesn't always open or remove it.
fn known_name(folder: &Path, listed: &str) -> String {
    let composed = fsutil::composed(listed);
    if composed != listed && folder.join(&composed).exists() {
        composed
    } else {
        listed.to_string()
    }
}

/// The versions in `notes/`, by file name.
fn stored(dir: &Path) -> Vec<Version> {
    let folder = dir.join(NOTES_DIR);
    let Ok(entries) = std::fs::read_dir(&folder) else {
        return Vec::new();
    };
    let mut stems: Vec<String> = entries
        .flatten()
        .filter_map(|e| {
            let name = known_name(&folder, &e.file_name().to_string_lossy());
            // A dot starts the names of files that a system or a sync tool adds.
            let stem = name.strip_suffix(".json").filter(|s| !s.starts_with('.'))?;
            Some(stem.to_string())
        })
        .collect();
    stems.sort();
    stems
        .into_iter()
        .filter_map(|stem| {
            let path = folder.join(format!("{stem}.json"));
            let file: NotesFile = fsutil::read_json(&path)
                .inspect_err(|e| tracing::warn!(file = %path.display(), "skipping notes: {e}"))
                .ok()?;
            let mut version = Version::new(&file.notes, file.written?);
            match read_file(&folder.join(format!("{stem}.md"))) {
                Ok(Some(raw)) => {
                    let markdown = decode(&raw);
                    if !markdown.trim().is_empty() {
                        version.raw = raw;
                        version.markdown = markdown;
                        version.files = Files::Whole;
                    }
                }
                // The JSON has it all.
                Ok(None) => {}
                Err(_) => version.files = Files::Unreadable,
            }
            version.stem = Some(stem);
            Some(version)
        })
        .collect()
}

/// All of them, the oldest first.
fn together(main: Option<Version>, stored: Vec<Version>) -> Vec<Version> {
    let mut out: Vec<Version> = main.into_iter().collect();
    for v in stored {
        // A version can be in both places after a change that stopped half-way,
        // and a sync tool may leave copies. One without its Markdown may lack
        // what the user changed.
        match out.iter_mut().find(|known| known.at() == v.at()) {
            None => out.push(v),
            Some(known) if known.files == Files::NoMarkdown => *known = v,
            Some(_) => {}
        }
    }
    out.sort_by_key(Version::at);
    out
}

/// Every version of every kind, the oldest first.
pub fn versions(dir: &Path, m: &Meeting) -> Vec<Version> {
    let main = main_version(dir, m).unwrap_or_else(|e| {
        tracing::warn!(dir = %dir.display(), "{SUMMARY_MD} can't be read: {e}");
        None
    });
    together(main, stored(dir))
}

/// Whether there are any notes, without reading the main ones.
pub fn exist(dir: &Path) -> bool {
    dir.join(SUMMARY_MD).is_file() || !stored(dir).is_empty()
}

/// The template that the meeting's notes are of: that of the main ones, or as
/// `meeting.json` has it when `summary.md` is missing (a change that stopped
/// half-way, a file deleted in Finder), or still has the user's own instructions
/// that others should have replaced. None when there are only those: they never
/// have the place for good.
fn template_of(main: Option<&Version>, m: &Meeting) -> Option<String> {
    match main.map(|main| main.written.from()) {
        Some(NotesFrom::Template(id)) => Some(id),
        _ => m.summary.as_ref()?.template.clone(),
    }
}

/// Which version is the main one: the newest from the `template` that the
/// meeting's notes are of, or else of those that can stand for the meeting best.
fn lead<'a>(all: &'a [Version], template: Option<&str>) -> Option<&'a Version> {
    let is_of_it = |v: &&Version| {
        let from = v.written.from();
        matches!(from, NotesFrom::Template(id) if Some(id.as_str()) == template)
    };
    all.iter()
        .filter(is_of_it)
        .max_by_key(|v| v.at())
        .or_else(|| all.iter().max_by_key(|v| (v.standing(), v.at())))
}

/// The main notes among all of them, also when `summary.md` is missing.
fn main_of<'a>(all: &'a [Version], m: &Meeting) -> Option<&'a Version> {
    let template = template_of(all.iter().find(|v| v.main), m);
    lead(all, template.as_deref())
}

/// The notes to read, the newest of each kind: first the main ones, then the
/// others from the newest on.
pub fn current(dir: &Path, m: &Meeting) -> Vec<Version> {
    let mut all = versions(dir, m);
    let first = main_of(&all, m).map(Version::at);
    all.sort_by_key(|v| Reverse((Some(v.at()) == first, v.at())));
    let mut out: Vec<Version> = Vec::new();
    for v in all {
        if !out.iter().any(|known| known.is_same_kind(&v)) {
            out.push(v);
        }
    }
    out
}

/// How the meeting stands with its notes, `current` ones. Another kind that
/// failed next to the main notes is no trouble with the meeting: its page tells
/// about it where that kind is.
pub fn status(m: &Meeting, current: &[Version]) -> StageStatus {
    let status = m.stages.summarize.status;
    match (&m.stages.summarize_from, current.first()) {
        (Some(failed), Some(main))
            if status == StageStatus::Failed && !failed.is_same_kind(&main.written.from()) =>
        {
            StageStatus::Done
        }
        _ => status,
    }
}

/// What to write notes from when nobody said, as after a new transcript: the
/// template of the meeting's main notes, so that they stay of their kind, or
/// else the one in Settings.
pub fn usual(dir: &Path, m: &Meeting, cfg: &Config) -> NotesFrom {
    usual_of(&versions(dir, m), m, cfg)
}

/// [`usual`] for a meeting with these `versions`.
pub fn usual_of(versions: &[Version], m: &Meeting, cfg: &Config) -> NotesFrom {
    let of_main = main_of(versions, m).and_then(|v| v.written.by.template.clone());
    let id = of_main
        .into_iter()
        .chain([cfg.summary.template.clone()])
        // Either may have been deleted since.
        .find(|id| templates::get(id).is_some())
        .unwrap_or_else(|| DEFAULT_TEMPLATE.into());
    NotesFrom::Template(id)
}

/// What to write the main notes again from, for a meeting with these `versions`.
pub fn again_of(versions: &[Version], m: &Meeting, cfg: &Config) -> NotesFrom {
    match main_of(versions, m).map(|v| v.written.from()) {
        Some(from @ NotesFrom::Instructions(_)) => from,
        _ => usual_of(versions, m, cfg),
    }
}

/// Saves notes that were just written as the newest version of their kind; the
/// earlier ones stay. Only the main notes name the meeting: with several kinds
/// its title would change with each. To be called in [`Meeting::update`],
/// which keeps others away from these files meanwhile.
pub fn add(
    dir: &Path,
    m: &mut Meeting,
    notes: &Notes,
    written: Written,
    cfg: &Config,
) -> io::Result<()> {
    let mut new = Version::new(notes, written);
    // What is written last is the newest, also after notes from a computer
    // whose clock is ahead.
    if let Some(last) = versions(dir, m).last().map(Version::at)
        && new.at() <= last
    {
        new.written.by.at = time::plus_ms(last, 1);
    }
    // Before anything else changes: they were paid for.
    store(dir, &new)?;
    let main = match main_version(dir, m) {
        Ok(main) if !main.as_ref().is_some_and(Version::is_unreadable) => main,
        _ => {
            tracing::warn!(dir = %dir.display(), "{SUMMARY_MD} stays, it can't be read just now");
            return Ok(());
        }
    };
    let mut template = template_of(main.as_ref(), m);
    let is_orphaned = |id: &String| templates::get(id).is_none();
    if template.as_ref().is_some_and(is_orphaned) && new.written.from() == usual(dir, m, cfg) {
        template = new.written.by.template.clone();
    }
    let title = notes.title.trim();
    let all = versions(dir, m);
    let is_main = lead(&all, template.as_deref()).is_some_and(|v| v.at() == new.at());
    if is_main && !m.title_is_custom && !title.is_empty() {
        m.title = title.to_string();
    }
    settle_or_warn(dir, m, template.as_deref());
    // Also when the user's own couldn't be replaced just now: the next change
    // does it then. Not for others, whose file may be from before versions and
    // have only this to tell about them.
    if is_main && main.is_some_and(|main| main.standing() == Standing::Custom) {
        m.summary = Some(new.written.by);
    }
    Ok(())
}

/// Deletes one version for good. After the main one, another takes its place:
/// an earlier version of the same kind, or else one of the others ([`lead`]).
/// Returns whether there was such a version.
pub fn delete(dir: &Path, at: Timestamp) -> io::Result<bool> {
    let (_, deleted) = Meeting::update(dir, |m| delete_in_turn(dir, m, at))?;
    deleted
}

fn delete_in_turn(dir: &Path, m: &mut Meeting, at: Timestamp) -> io::Result<bool> {
    let main = main_version(dir, m)?;
    let template = template_of(main.as_ref(), m);
    let mut rest = together(main, stored(dir));
    let version = rest.iter().position(|v| v.at() == at);
    let version = version.map(|i| rest.remove(i));
    if let Some(version) = &version {
        if version.is_unreadable() {
            return Err(io::Error::other(
                "A file of these notes can't be read just now. It may still be in the cloud.",
            ));
        }
        if version.main {
            // Before the rest: when another program holds it, nothing changed.
            disk::remove(&dir.join(SUMMARY_MD))?;
        }
        // Only what the user saw: a copy with another text shows up then.
        remove_stored(dir, |v| v.is_copy_of(version))?;
        // Writing them again may have failed: the words go along.
        let words = &version.written.instructions;
        if words.is_some() && m.stages.unwritten == *words && !m.stages.are_notes_coming() {
            m.stages.unwritten = None;
        }
    }
    if !dir.join(SUMMARY_MD).exists() {
        disk::remove(&dir.join(NOTES_JSON))?;
    }
    // While the next notes of the kind are on their way, it keeps the place.
    // Any others would have it for good ([`keep_going`] gives it to them when
    // nothing comes).
    let kind = template.clone().map(NotesFrom::Template);
    let is_of_it = |from: &NotesFrom| kind.as_ref() == Some(from);
    let is_awaited = kind.is_some()
        && m.stages.are_notes_coming()
        && m.stages.summarize_from.as_ref().is_none_or(is_of_it);
    if !is_awaited || rest.iter().any(|v| is_of_it(&v.written.from())) {
        settle_or_warn(dir, m, template.as_deref());
    }
    if !exist(dir) {
        // Not before: it has the kind when `summary.md` couldn't be replaced.
        m.summary = None;
        // Nothing writes them again by itself: the user wants none. Unless some
        // are being written, or wait for it.
        if !m.stages.are_notes_coming() {
            m.stages.set_notes(StageStatus::Skipped, None, None);
        }
    }
    Ok(version.is_some())
}

/// Finishes what an earlier change left: it couldn't replace `summary.md`, or
/// kept the place for notes that didn't come.
pub fn keep_going(dir: &Path, m: &mut Meeting) {
    if let Ok(main) = main_version(dir, m) {
        let template = template_of(main.as_ref(), m);
        settle_or_warn(dir, m, template.as_deref());
    }
}

/// Makes the notes by these instructions the first ones of `template`, which
/// the user made of them. Returns how many versions it now has. When it stops
/// half-way, calling it again does the rest.
pub fn move_to_template(dir: &Path, instructions: &str, template: &Template) -> io::Result<usize> {
    let words = NotesFrom::Instructions(instructions.into());
    let is_by_them = |v: &Version| v.written.from() == words && !v.is_unreadable();
    let moved = |v: &Version| {
        let mut v = v.clone();
        v.written.by.template = Some(template.id.clone());
        v.written.template_name = Some(template.name.clone());
        v.written.instructions = None;
        v
    };
    let (_, count) = Meeting::update(dir, |m| {
        // Notes by them that failed are of the new kind now, too.
        let stages = &mut m.stages;
        if stages.summarize.status != StageStatus::Running {
            if stages.summarize_from.as_ref() == Some(&words) {
                stages.summarize_from = Some(NotesFrom::Template(template.id.clone()));
            }
            if stages.unwritten.as_deref() == Some(instructions) {
                stages.unwritten = None;
            }
        }
        let mut done = BTreeSet::new();
        if let Some(main) = main_version(dir, m)?.filter(is_by_them) {
            // Its text stays as it is.
            let main = moved(&main);
            disk::write_json(&dir.join(NOTES_JSON), &file_of(&main))?;
            m.summary = Some(main.written.by.clone());
            done.insert(main.at());
        }
        // File by file, as a sync tool may have left a copy with another text.
        for old in stored(dir).iter().filter(|v| is_by_them(v)) {
            let is_whole = |v: &Version| v.at() == old.at() && v.files == Files::Whole;
            // The last try may have stopped while it removed this one.
            let is_moved = old.files == Files::NoMarkdown && stored(dir).iter().any(is_whole);
            if !is_moved {
                // The new one is named after its kind.
                store(dir, &moved(old))?;
            }
            remove_files(dir, old)?;
            done.insert(old.at());
        }
        // Notes from a template go before the user's own.
        let template = template_of(main_version(dir, m)?.as_ref(), m);
        settle_or_warn(dir, m, template.as_deref());
        io::Result::Ok(done.len())
    })?;
    count
}

/// Whether the notes that the stage says are being written are there: the end of
/// that job couldn't be saved in `meeting.json`. The stage is done then, and
/// nobody pays for them again.
pub fn finish(dir: &Path, m: &mut Meeting) -> bool {
    let stages = &m.stages;
    let (Some(began), Some(from)) = (stages.summarize.updated_at, &stages.summarize_from) else {
        return false;
    };
    let from = from.clone();
    let is_it = |v: &Version| v.at() >= began && v.written.from() == from;
    let is_there =
        stages.summarize.status == StageStatus::Running && versions(dir, m).iter().any(is_it);
    if is_there {
        m.stages.set_notes(StageStatus::Done, None, Some(from));
    }
    is_there
}

/// Forgets the user's own instructions that gave no notes.
pub fn discard_unwritten(dir: &Path) -> io::Result<()> {
    Meeting::update(dir, |m| {
        let is_last = matches!(m.stages.summarize_from, Some(NotesFrom::Instructions(_)));
        if is_last && m.stages.are_notes_coming() {
            return;
        }
        m.stages.unwritten = None;
        // That they failed goes with them.
        if is_last && m.stages.summarize.status == StageStatus::Failed {
            let status = if exist(dir) {
                StageStatus::Done
            } else {
                StageStatus::Skipped
            };
            m.stages.set_notes(status, None, None);
        }
    })
    .map(drop)
}

/// Puts the version into `summary.md` that belongs there (see [`lead`]), if it
/// is another one.
fn settle(dir: &Path, m: &mut Meeting, template: Option<&str>) -> io::Result<()> {
    let main = main_version(dir, m)?;
    let all = together(main.clone(), stored(dir));
    let Some(next) = lead(&all, template) else {
        return Ok(());
    };
    if next.main {
        // The last change may have stopped before it removed the copy.
        return remove_stored(dir, |v| v.is_copy_of(next));
    }
    if next.is_unreadable() || main.as_ref().is_some_and(Version::is_unreadable) {
        return Err(io::Error::other("a file can't be read just now"));
    }
    if let Some(main) = &main {
        store(dir, main)?;
    }
    let summary = dir.join(SUMMARY_MD);
    // Without it there are no main notes. So the two files never say different
    // things, when `notes.json` is new and the text of it isn't there yet.
    disk::remove(&summary)?;
    disk::write_json(&dir.join(NOTES_JSON), &file_of(next))?;
    disk::write(&summary, &next.raw)?;
    m.summary = Some(next.written.by.clone());
    remove_stored(dir, |v| v.is_copy_of(next))
}

/// [`settle`] after a change that is done, whether or not this works: every
/// version is in `notes/` as long as it isn't in `summary.md`.
fn settle_or_warn(dir: &Path, m: &mut Meeting, template: Option<&str>) {
    if let Err(e) = settle(dir, m, template) {
        tracing::warn!(dir = %dir.display(), "{SUMMARY_MD} is not the newest: {e}");
    }
}

/// Writes a version into `notes/`, or over the copy of it that is there. One
/// with another text is no copy: somebody changed it on another computer.
fn store(dir: &Path, v: &Version) -> io::Result<()> {
    let is_copy = |s: &Version| s.is_same_kind(v) && s.is_copy_of(v);
    let there = stored(dir).into_iter().find(is_copy);
    let stem = there
        .and_then(|s| s.stem)
        .unwrap_or_else(|| free_stem(&dir.join(NOTES_DIR), v));
    write_stored(dir, &stem, v)
}

fn write_stored(dir: &Path, stem: &str, v: &Version) -> io::Result<()> {
    let folder = dir.join(NOTES_DIR);
    let (json, md) = (format!("{stem}.json"), format!("{stem}.md"));
    let (json, md) = (folder.join(json), folder.join(md));
    // With its JSON a version is there. That comes first when it has all of the
    // text, and last when somebody changed the text: a version without the
    // change would pass for the whole one.
    if v.raw == render_markdown(&v.notes).into_bytes() {
        disk::write_json(&json, &file_of(v))?;
        return disk::write(&md, &v.raw);
    }
    let is_new = !json.exists();
    disk::write(&md, &v.raw)?;
    disk::write_json(&json, &file_of(v)).inspect_err(|_| {
        if is_new {
            let _ = disk::remove(&md);
        }
    })
}

fn file_of(v: &Version) -> NotesFile {
    NotesFile {
        notes: v.notes.clone(),
        written: Some(v.written.clone()),
    }
}

/// `2026-12-22 15.12.40 Key takeaways`, in local time like the meeting's own
/// folder, with ` (2)` and so on when the name is taken.
fn free_stem(folder: &Path, v: &Version) -> String {
    let at = time::local(v.at()).strftime("%Y-%m-%d %H.%M.%S");
    let name = fsutil::composed(&v.written.kind_name());
    let name = fsutil::sanitize_file_name(&name, MAX_NAME_CHARS);
    let base = format!("{at} {name}");
    let is_taken = |stem: &str| {
        let md = folder.join(format!("{stem}.md"));
        // One with this text and no JSON is from a change that stopped half-way.
        let is_ours = || std::fs::read(&md).is_ok_and(|raw| raw == v.raw);
        folder.join(format!("{stem}.json")).exists() || (md.exists() && !is_ours())
    };
    let mut stem = base.clone();
    let mut n = 2;
    while is_taken(&stem) {
        stem = format!("{base} ({n})");
        n += 1;
    }
    stem
}

/// Removes versions from `notes/`, and the folder once it is empty.
fn remove_stored(dir: &Path, is_gone: impl Fn(&Version) -> bool) -> io::Result<()> {
    for v in stored(dir).iter().filter(|v| is_gone(v)) {
        remove_files(dir, v)?;
    }
    let _ = std::fs::remove_dir(dir.join(NOTES_DIR));
    Ok(())
}

/// Removes the files of a version in `notes/`.
fn remove_files(dir: &Path, v: &Version) -> io::Result<()> {
    let Some(stem) = &v.stem else {
        return Ok(());
    };
    let folder = dir.join(NOTES_DIR);
    // The JSON last: until it is gone, trying again finds the rest.
    disk::remove(&folder.join(format!("{stem}.md")))?;
    disk::remove(&folder.join(format!("{stem}.json")))
}

/// What changes files here, one at a time: a test stops a change at each of them.
mod disk {
    use super::*;

    pub fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
        #[cfg(test)]
        super::tests::step(path)?;
        fsutil::write_atomic(path, bytes)
    }

    pub fn write_json(path: &Path, value: &NotesFile) -> io::Result<()> {
        #[cfg(test)]
        super::tests::step(path)?;
        fsutil::write_json_atomic(path, value)
    }

    /// Fine when the file is gone already.
    pub fn remove(path: &Path) -> io::Result<()> {
        #[cfg(test)]
        super::tests::step(path)?;
        match std::fs::remove_file(path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::panic::{AssertUnwindSafe, catch_unwind, panic_any};

    use super::*;
    use crate::meeting::Source;

    /// What goes wrong with the files.
    #[derive(Debug, Clone, PartialEq)]
    enum Trouble {
        /// The app ends before this operation, by number.
        CrashAt(usize),
        /// This one fails, and the others work.
        FailAt(usize),
        /// Another program holds this file open, as on Windows.
        Held(&'static str),
    }

    struct Crash;

    thread_local! {
        static TROUBLE: RefCell<Option<Trouble>> = const { RefCell::new(None) };
        static STEPS: Cell<usize> = const { Cell::new(0) };
    }

    /// Called by [`disk`] before it touches a file.
    pub(super) fn step(path: &Path) -> io::Result<()> {
        let n = STEPS.replace(STEPS.get() + 1);
        match TROUBLE.with_borrow(Clone::clone) {
            Some(Trouble::CrashAt(at)) if at == n => panic_any(Crash),
            Some(Trouble::FailAt(at)) if at == n => Err(io::Error::other("no room left")),
            Some(Trouble::Held(name)) if path.ends_with(name) && path.exists() => {
                Err(io::Error::other("held open"))
            }
            _ => Ok(()),
        }
    }

    /// Does something with that trouble, and tells how many operations it took.
    fn in_trouble(trouble: Option<Trouble>, change: impl FnOnce()) -> usize {
        TROUBLE.replace(trouble);
        STEPS.set(0);
        if let Err(e) = catch_unwind(AssertUnwindSafe(change)) {
            assert!(e.is::<Crash>(), "it failed by itself");
        }
        TROUBLE.replace(None);
        STEPS.get()
    }

    const GENERAL: &str = "general-notes";
    const ACTIONS: &str = "action-items";
    /// No template has this id.
    const GONE: &str = "test-sales-call";

    fn at(minute: i64) -> Timestamp {
        Timestamp::from_second(1_798_000_000 + minute * 60).unwrap()
    }

    fn notes(title: &str) -> Notes {
        Notes {
            title: title.into(),
            overview: format!("About {title}."),
            ..Notes::default()
        }
    }

    fn by(minute: i64, template: Option<&str>) -> ProviderInfo {
        ProviderInfo {
            provider: "anthropic".into(),
            model: "m".into(),
            at: at(minute),
            template: template.map(String::from),
            failed: vec![],
        }
    }

    fn from_template(minute: i64, id: &str) -> Written {
        Written {
            by: by(minute, Some(id)),
            template_name: Some("Sales call".into()),
            instructions: None,
        }
    }

    fn from_words(minute: i64, text: &str) -> Written {
        Written {
            by: by(minute, None),
            template_name: None,
            instructions: Some(text.into()),
        }
    }

    fn meeting() -> (tempfile::TempDir, std::path::PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("2026/Call");
        std::fs::create_dir_all(&dir).unwrap();
        Meeting::new("Google Meet call", Source::Recorded, at(0))
            .save(&dir)
            .unwrap();
        (tmp, dir)
    }

    fn write(dir: &Path, title: &str, written: Written) {
        try_to_write(dir, title, written).unwrap();
    }

    /// As at the end of a job.
    fn try_to_write(dir: &Path, title: &str, written: Written) -> io::Result<()> {
        let from = Some(written.from());
        let update = Meeting::update(dir, |m| {
            let saved = add(dir, m, &notes(title), written, &Config::default());
            let status = match saved {
                Ok(()) => StageStatus::Done,
                Err(_) => StageStatus::Failed,
            };
            m.stages.set_notes(status, None, from);
            saved
        });
        update.unwrap().1
    }

    fn saved_as(id: &str, name: &str) -> Template {
        Template {
            id: id.into(),
            name: name.into(),
            description: String::new(),
            prompt: "Write an email.".into(),
            builtin: false,
            customized: false,
        }
    }

    fn titles(versions: &[Version]) -> Vec<&str> {
        let title = |v: &'_ Version| v.markdown.lines().next().map(str::len).unwrap_or(0);
        versions
            .iter()
            .map(|v| v.markdown[..title(v)].trim_start_matches("# "))
            .collect()
    }

    fn all(dir: &Path) -> Vec<Version> {
        versions(dir, &Meeting::load(dir).unwrap())
    }

    fn summary(dir: &Path) -> String {
        std::fs::read_to_string(dir.join(SUMMARY_MD)).unwrap()
    }

    fn files(dir: &Path) -> Vec<String> {
        let Ok(entries) = std::fs::read_dir(dir.join(NOTES_DIR)) else {
            return vec![];
        };
        let mut names: Vec<String> = entries
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn writing_again_keeps_the_earlier_version_with_its_edits() {
        let (_tmp, dir) = meeting();
        write(&dir, "First", from_template(1, GENERAL));
        assert!(!dir.join(NOTES_DIR).exists(), "one version is one file");
        let edited = summary(&dir) + "\nMy own line.\n";
        std::fs::write(dir.join(SUMMARY_MD), &edited).unwrap();

        write(&dir, "Second", from_template(2, GENERAL));
        let found = all(&dir);
        assert_eq!(titles(&found), ["First", "Second"]);
        assert_eq!(found[0].markdown, edited);
        assert_eq!([found[0].main, found[1].main], [false, true]);
        assert!(summary(&dir).starts_with("# Second\n"));
        let m = Meeting::load(&dir).unwrap();
        assert_eq!(m.summary.unwrap().at, at(2));
        assert_eq!(m.title, "Second");

        // A file for people and one for programs, named by when and what.
        let day = time::local(at(1)).strftime("%Y-%m-%d %H.%M.%S");
        let name = format!("{day} {}", found[0].written.kind_name());
        assert_eq!(files(&dir), [format!("{name}.json"), format!("{name}.md")]);
        assert!(found.iter().all(|v| v.path(&dir).is_file()));
    }

    #[test]
    fn another_kind_leaves_the_main_notes_and_the_title_alone() {
        let (_tmp, dir) = meeting();
        write(&dir, "Release planning", from_template(1, GENERAL));
        let before = summary(&dir);
        write(&dir, "Hiring", from_template(2, ACTIONS));
        write(&dir, "An email", from_words(3, "Write an email."));
        assert_eq!(summary(&dir), before);
        let m = Meeting::load(&dir).unwrap();
        assert_eq!(m.title, "Release planning");
        assert_eq!(
            m.summary.as_ref().unwrap().template.as_deref(),
            Some(GENERAL)
        );

        // Of each kind the newest, and the main one first.
        write(&dir, "Hiring again", from_template(4, ACTIONS));
        let m = Meeting::load(&dir).unwrap();
        let now = current(&dir, &m);
        assert_eq!(
            titles(&now),
            ["Release planning", "Hiring again", "An email"]
        );
        assert_eq!(now[2].written.kind_name(), CUSTOM_NOTES);
        assert_eq!(all(&dir).len(), 4);
    }

    #[test]
    fn a_title_the_user_gave_stays() {
        let (_tmp, dir) = meeting();
        Meeting::update(&dir, |m| {
            m.title = "Mine".into();
            m.title_is_custom = true;
        })
        .unwrap();
        write(&dir, "First", from_template(1, GENERAL));
        assert_eq!(Meeting::load(&dir).unwrap().title, "Mine");
    }

    #[test]
    fn own_instructions_stand_in_until_there_are_other_notes() {
        let (_tmp, dir) = meeting();
        write(&dir, "An email", from_words(1, "Write an email."));
        assert!(summary(&dir).starts_with("# An email\n"));
        // Other words are a new version, not another kind.
        write(&dir, "A post", from_words(2, "Write a post."));
        assert!(summary(&dir).starts_with("# A post\n"));

        write(&dir, "Release planning", from_template(3, GENERAL));
        assert!(summary(&dir).starts_with("# Release planning\n"));
        write(&dir, "A poem", from_words(4, "Write a poem."));
        assert!(summary(&dir).starts_with("# Release planning\n"));
        let found = all(&dir);
        let words: Vec<_> = found
            .iter()
            .filter_map(|v| v.written.instructions.as_deref())
            .collect();
        assert_eq!(words, ["Write an email.", "Write a post.", "Write a poem."]);
    }

    #[test]
    fn notes_from_before_versions_are_the_first_one() {
        let (_tmp, dir) = meeting();
        // As Offrecord 0.1.1 left them.
        std::fs::write(dir.join(SUMMARY_MD), "# Old\n\nText.\n").unwrap();
        std::fs::write(
            dir.join(NOTES_JSON),
            r#"{"title":"Old","overview":"Text.","notes_markdown":"","action_items":[]}"#,
        )
        .unwrap();
        Meeting::update(&dir, |m| m.summary = Some(by(1, Some(GENERAL)))).unwrap();
        let found = all(&dir);
        assert_eq!(found.len(), 1);
        assert_eq!(
            found[0].written.from(),
            NotesFrom::Template(GENERAL.to_string())
        );

        write(&dir, "New", from_template(2, GENERAL));
        let found = all(&dir);
        assert_eq!(titles(&found), ["Old", "New"]);
        assert_eq!(found[0].written.by, by(1, Some(GENERAL)));
        assert_eq!(found[0].notes.overview, "Text.");
    }

    #[test]
    fn a_file_that_somebody_put_there_is_kept_too() {
        let (_tmp, dir) = meeting();
        std::fs::write(dir.join(SUMMARY_MD), "What I wrote down.\n").unwrap();
        let found = all(&dir);
        assert_eq!(
            found[0].written.from(),
            NotesFrom::Template(DEFAULT_TEMPLATE.into())
        );
        write(&dir, "New", from_template(1, DEFAULT_TEMPLATE));
        assert_eq!(all(&dir)[0].markdown, "What I wrote down.\n");
        // Nothing in it is no notes.
        let (_tmp, dir) = meeting();
        std::fs::write(dir.join(SUMMARY_MD), " \n").unwrap();
        assert!(all(&dir).is_empty());
    }

    #[test]
    fn deleting_the_main_notes_brings_up_the_next() {
        let (_tmp, dir) = meeting();
        write(&dir, "Sales 1", from_template(1, GENERAL));
        write(&dir, "Sales 2", from_template(2, GENERAL));
        write(&dir, "Hiring", from_template(3, ACTIONS));
        write(&dir, "An email", from_words(4, "Write an email."));

        // Not the newest, but of the same kind.
        assert!(delete(&dir, at(2)).unwrap());
        assert!(summary(&dir).starts_with("# Sales 1\n"));
        assert_eq!(titles(&all(&dir)), ["Sales 1", "Hiring", "An email"]);
        assert_eq!(files(&dir).len(), 4, "it left notes/");
        // Then a template's before an email.
        assert!(delete(&dir, at(1)).unwrap());
        assert!(summary(&dir).starts_with("# Hiring\n"));
        let m = Meeting::load(&dir).unwrap();
        assert_eq!(m.summary.unwrap().template.as_deref(), Some(ACTIONS));
        // One that is not the main one.
        assert!(delete(&dir, at(4)).unwrap());
        assert!(summary(&dir).starts_with("# Hiring\n"));
        assert!(!dir.join(NOTES_DIR).exists());
        assert!(!delete(&dir, at(4)).unwrap(), "it is gone already");
        assert_eq!(
            Meeting::load(&dir).unwrap().stages.summarize.status,
            StageStatus::Done
        );

        assert!(delete(&dir, at(3)).unwrap());
        assert!(all(&dir).is_empty());
        for file in [SUMMARY_MD, NOTES_JSON] {
            assert!(!dir.join(file).exists(), "{file}");
        }
        let m = Meeting::load(&dir).unwrap();
        assert_eq!(m.summary, None);
        // The user wants none, so nothing writes them by itself.
        assert_eq!(m.stages.summarize.status, StageStatus::Skipped);
        assert_eq!(m.title, "Sales 2", "the title stays");
    }

    #[test]
    fn deleting_during_a_run_leaves_the_run_alone() {
        let general = NotesFrom::Template(GENERAL.into());
        // Waiting for its turn, as usual or because the user asked, and running.
        for (status, from) in [
            (StageStatus::Pending, None),
            (StageStatus::Pending, Some(general.clone())),
            (StageStatus::Running, Some(general.clone())),
        ] {
            let (_tmp, dir) = meeting();
            write(&dir, "First", from_template(1, GENERAL));
            write(&dir, "Hiring", from_template(2, ACTIONS));
            let stage = |status| {
                let from = from.clone();
                Meeting::update(&dir, |m| m.stages.set_notes(status, None, from)).unwrap();
            };
            stage(status);
            assert!(delete(&dir, at(1)).unwrap());
            let m = Meeting::load(&dir).unwrap();
            assert_eq!(m.stages.summarize.status, status);
            assert_eq!(m.stages.summarize_from, from);
            // The kind keeps the place, and another doesn't get it for good.
            assert_eq!(titles(&all(&dir)), ["Hiring"]);
            assert!(!dir.join(SUMMARY_MD).exists());
            write(&dir, "Second", from_template(3, GENERAL));
            assert!(summary(&dir).starts_with("# Second\n"));
            let m = Meeting::load(&dir).unwrap();
            assert_eq!(usual(&dir, &m, &Config::default()), general);

            // Unless nothing comes.
            stage(status);
            assert!(delete(&dir, at(3)).unwrap());
            Meeting::update(&dir, |m| keep_going(&dir, m)).unwrap();
            assert!(summary(&dir).starts_with("# Hiring\n"));
        }
    }

    #[test]
    fn a_version_in_both_places_counts_once() {
        let (_tmp, dir) = meeting();
        write(&dir, "First", from_template(1, GENERAL));
        // The app ended after the copy, before the main notes changed.
        let main = all(&dir).remove(0);
        store(&dir, &main).unwrap();
        assert_eq!(files(&dir).len(), 2);
        let found = all(&dir);
        assert_eq!(found.len(), 1);
        assert!(found[0].main);
        // A sync tool's copy.
        let name = files(&dir).remove(0);
        let copy = name.replace(".json", " (conflicted copy).json");
        let folder = dir.join(NOTES_DIR);
        std::fs::copy(folder.join(&name), folder.join(copy)).unwrap();
        assert_eq!(all(&dir).len(), 1);

        write(&dir, "Second", from_template(2, GENERAL));
        assert_eq!(titles(&all(&dir)), ["First", "Second"]);
        delete(&dir, at(1)).unwrap();
        assert_eq!(files(&dir), [""; 0], "every copy is gone");
        assert_eq!(titles(&all(&dir)), ["Second"]);
    }

    /// Every change, stopped at every operation, and another one after it.
    #[test]
    fn a_change_that_stops_half_way_loses_nothing() {
        #[derive(Debug, Clone, Copy, PartialEq)]
        enum Change {
            Write(i64, Option<&'static str>),
            Delete(i64),
            Move,
        }
        use Change::*;
        let make = |dir: &Path, change: Change| match change {
            Write(minute, Some(id)) => {
                try_to_write(dir, &format!("N{minute}"), from_template(minute, id)).is_ok()
            }
            Write(minute, None) => {
                let words = from_words(minute, "Write an email.");
                try_to_write(dir, &format!("N{minute}"), words).is_ok()
            }
            Delete(minute) => delete(dir, at(minute)).is_ok(),
            Move => {
                let template = saved_as("test-email", "Follow-up");
                move_to_template(dir, "Write an email.", &template).is_ok()
            }
        };
        let set_up = |notes: &[Change]| {
            let (tmp, dir) = meeting();
            for change in notes {
                assert!(make(&dir, *change));
                // The user adds a line to the main notes.
                let edited = summary(&dir) + "Mine.\n";
                std::fs::write(dir.join(SUMMARY_MD), edited).unwrap();
            }
            (tmp, dir)
        };
        let seen = |dir: &Path| -> Vec<(Timestamp, String)> {
            let all = all(dir).into_iter();
            all.map(|v| (v.at(), v.markdown)).collect()
        };
        for (before, change) in [
            (vec![Write(1, Some(GENERAL))], Write(9, Some(GENERAL))),
            (vec![Write(1, None)], Write(9, Some(GENERAL))),
            (
                vec![Write(1, Some(GENERAL)), Write(2, Some(GENERAL))],
                Delete(2),
            ),
            (
                vec![Write(1, Some(GENERAL)), Write(2, Some(ACTIONS))],
                Delete(1),
            ),
            (vec![Write(1, None), Write(2, None)], Move),
            (vec![Write(1, Some(GENERAL)), Write(2, None)], Move),
        ] {
            let steps = in_trouble(None, || {
                make(&set_up(&before).1, change);
            });
            let troubles = (0..steps)
                .flat_map(|n| [Trouble::CrashAt(n), Trouble::FailAt(n)])
                .chain([Trouble::Held(SUMMARY_MD), Trouble::Held(NOTES_JSON)]);
            for trouble in troubles {
                for next in [Write(10, Some(GENERAL)), Write(10, None), Delete(77), Move] {
                    let what = format!("{before:?}, {change:?} with {trouble:?}, then {next:?}");
                    let (_tmp, dir) = set_up(&before);
                    let had = seen(&dir);
                    let mut worked = false;
                    in_trouble(Some(trouble.clone()), || worked = make(&dir, change));
                    let is_gone = |minute: Timestamp| {
                        change == Delete(9) || matches!(change, Delete(n) if at(n) == minute)
                    };
                    for (minute, text) in had {
                        let found = seen(&dir).into_iter().find(|(at, _)| *at == minute);
                        match found {
                            Some((_, now)) => assert_eq!(now, text, "{what}"),
                            None => assert!(is_gone(minute), "{what}: lost"),
                        }
                    }
                    let left = seen(&dir);
                    if worked && let Write(minute, _) = change {
                        assert!(left.iter().any(|(t, _)| *t == at(minute)), "{what}: no new");
                    }

                    assert!(make(&dir, next), "{what}: stuck");
                    let now = seen(&dir);
                    let is_there = |v: &(Timestamp, String)| now.contains(v);
                    assert!(left.iter().all(is_there), "{what}: {left:?} became {now:?}");
                    let mains = all(&dir).iter().filter(|v| v.main).count();
                    assert_eq!(mains, 1.min(now.len()), "{what}");
                    // One JSON for each of the others: only moving them again
                    // removes the copy that a move left. And no other Markdown,
                    // unless the app ended before it wrote the JSON for one.
                    let names = files(&dir);
                    let of = |ext: &str| names.iter().filter(|f| f.ends_with(ext)).count();
                    let copies = usize::from(change == Move && next != Move);
                    let strays = usize::from(matches!(trouble, Trouble::CrashAt(_)));
                    let wanted = now.len() - mains;
                    assert!(of(".json") - wanted <= copies, "{what}: {names:?}");
                    assert!(of(".md") <= of(".json") + strays, "{what}: {names:?}");
                }
            }
        }
    }

    #[test]
    fn main_notes_that_cannot_be_read_are_not_written_over() {
        let (_tmp, dir) = meeting();
        // As good as a file without permission, or one still in the cloud.
        let path = dir.join(SUMMARY_MD);
        std::fs::create_dir(&path).unwrap();
        std::fs::write(path.join("x"), "").unwrap();
        write(&dir, "New", from_template(1, GENERAL));
        assert!(path.is_dir());
        assert_eq!(titles(&all(&dir)), ["New"]);
        std::fs::remove_dir_all(&path).unwrap();
        write(&dir, "Newer", from_template(2, GENERAL));
        assert!(summary(&dir).starts_with("# Newer\n"));
        assert_eq!(titles(&all(&dir)), ["New", "Newer"]);
    }

    #[test]
    fn what_an_editor_made_of_the_file_is_kept_as_it_is() {
        let utf16 = |mark: [u8; 2], bytes: fn(u16) -> [u8; 2]| {
            let text = "# Заметки\n".encode_utf16().flat_map(bytes);
            mark.into_iter().chain(text).collect::<Vec<u8>>()
        };
        for (raw, text) in [
            (utf16([0xff, 0xfe], u16::to_le_bytes), "# Заметки\n"),
            (utf16([0xfe, 0xff], u16::to_be_bytes), "# Заметки\n"),
            ("\u{feff}# Заметки\n".into(), "# Заметки\n"),
            // Windows-1251, which nothing in the file tells.
            (b"# \xc7\xe0 notes\n".to_vec(), "# \u{fffd}\u{fffd} notes\n"),
        ] {
            let (_tmp, dir) = meeting();
            write(&dir, "First", from_template(1, GENERAL));
            std::fs::write(dir.join(SUMMARY_MD), &raw).unwrap();
            assert_eq!(all(&dir)[0].markdown, text);
            write(&dir, "Second", from_template(2, GENERAL));
            let old = &all(&dir)[0];
            assert_eq!(old.markdown, text);
            assert_eq!(std::fs::read(old.path(&dir)).unwrap(), raw);
        }
    }

    #[cfg(unix)]
    #[test]
    fn files_that_cannot_be_read_just_now_stay_as_they_are() {
        use std::fs::{Permissions, set_permissions};
        use std::os::unix::fs::PermissionsExt as _;
        let readable = |path: &Path, yes: bool| {
            let mode = if yes { 0o644 } else { 0o000 };
            set_permissions(path, Permissions::from_mode(mode)).unwrap();
        };
        let (_tmp, dir) = meeting();
        write(&dir, "First", from_template(1, GENERAL));
        std::fs::write(dir.join(SUMMARY_MD), "# First\n\nMy own text.\n").unwrap();
        write(&dir, "Second", from_template(2, GENERAL));
        let first = all(&dir)[0].path(&dir);
        readable(&first, false);
        if std::fs::read(&first).is_ok() {
            return; // root reads everything
        }
        // Its text without the changes doesn't become the main notes.
        assert!(delete(&dir, at(2)).unwrap());
        assert!(!dir.join(SUMMARY_MD).exists());
        assert!(delete(&dir, at(1)).is_err());
        readable(&first, true);
        Meeting::update(&dir, |m| keep_going(&dir, m)).unwrap();
        assert_eq!(summary(&dir), "# First\n\nMy own text.\n");

        // Nor are the user's words forgotten.
        let (_tmp, dir) = meeting();
        write(&dir, "An email", from_words(1, "Write an email."));
        readable(&dir.join(NOTES_JSON), false);
        write(&dir, "Release planning", from_template(2, GENERAL));
        assert!(summary(&dir).starts_with("# An email\n"));
        readable(&dir.join(NOTES_JSON), true);
        Meeting::update(&dir, |m| keep_going(&dir, m)).unwrap();
        assert!(summary(&dir).starts_with("# Release planning\n"));
        let words = all(&dir).remove(0).written.instructions;
        assert_eq!(words.as_deref(), Some("Write an email."));
    }

    #[test]
    fn a_copy_that_somebody_changed_is_kept() {
        let (_tmp, dir) = meeting();
        write(&dir, "First", from_template(1, GENERAL));
        // Another computer has written the second version already, and added a
        // line to the first. Of that only the folder `notes/` is here yet.
        let mut copy = all(&dir).remove(0);
        copy.raw = b"# First\n\nFrom the laptop.\n".to_vec();
        store(&dir, &copy).unwrap();
        write(&dir, "Third", from_template(3, GENERAL));
        let is_there = |text: &str| {
            let of = |name: &String| std::fs::read_to_string(dir.join(NOTES_DIR).join(name));
            files(&dir).iter().any(|f| of(f).unwrap().contains(text))
        };
        assert!(is_there("From the laptop.") && is_there("About First."));

        // Also when their words become a template.
        let (_tmp, dir) = meeting();
        write(&dir, "Release planning", from_template(1, GENERAL));
        write(&dir, "An email", from_words(2, "Write an email."));
        let mut copy = all(&dir).remove(1);
        copy.raw = b"# An email\n\nFrom the laptop.\n".to_vec();
        store(&dir, &copy).unwrap();
        let template = saved_as("test-email", "Follow-up");
        assert_eq!(
            move_to_template(&dir, "Write an email.", &template).unwrap(),
            1
        );
        let names = files(&dir);
        assert!(names.len() == 4 && names.iter().all(|f| f.contains(" Follow-up")));
        let texts: Vec<_> = names.iter().map(|f| dir.join(NOTES_DIR).join(f)).collect();
        let texts: String = texts
            .iter()
            .map(|p| std::fs::read_to_string(p).unwrap())
            .collect();
        assert!(texts.contains("From the laptop.") && texts.contains("About An email."));
    }

    #[test]
    fn a_name_is_known_in_either_form() {
        let tmp = tempfile::tempdir().unwrap();
        // "Отчёт" with one character for "ё", and as some drives list it.
        let (one, two) = ("Отч\u{451}т.json", "Отч\u{435}\u{308}т.json");
        std::fs::write(tmp.path().join(one), "").unwrap();
        assert_eq!(known_name(tmp.path(), two), one);
        assert_eq!(known_name(tmp.path(), "Other.json"), "Other.json");
        // A new file has it whole, however the template's name was typed.
        let mut v = Version::new(&notes("Report"), from_template(1, GONE));
        v.written.template_name = Some("Отч\u{435}\u{308}т".into());
        assert!(free_stem(tmp.path(), &v).ends_with(" Отч\u{451}т"));
    }

    #[test]
    fn notes_of_a_template_that_is_not_here_give_up_the_place() {
        let (_tmp, dir) = meeting();
        write(&dir, "Sales", from_template(1, GONE));
        // Not to what somebody asks for as well: on another computer the
        // template may be there.
        write(&dir, "An email", from_words(2, "Write an email."));
        write(&dir, "Hiring", from_template(3, ACTIONS));
        assert!(summary(&dir).starts_with("# Sales\n"));
        assert_eq!(Meeting::load(&dir).unwrap().title, "Sales");
        // They can't be written again after a new transcript: the usual ones
        // come then.
        write(&dir, "Release planning", from_template(4, GENERAL));
        assert!(summary(&dir).starts_with("# Release planning\n"));
        assert_eq!(Meeting::load(&dir).unwrap().title, "Release planning");
        assert_eq!(all(&dir).len(), 4);

        // Nor do they get it back while there are others from a template.
        write(&dir, "Sales again", from_template(5, GONE));
        write(&dir, "A post", from_words(6, "Write a post."));
        assert!(delete(&dir, at(4)).unwrap());
        assert!(summary(&dir).starts_with("# Hiring\n"));
        assert!(delete(&dir, at(3)).unwrap());
        assert!(summary(&dir).starts_with("# Sales again\n"));
    }

    #[test]
    fn a_place_that_could_not_be_taken_is_not_forgotten() {
        let (_tmp, dir) = meeting();
        write(&dir, "An email", from_words(1, "Write an email."));
        in_trouble(Some(Trouble::Held(SUMMARY_MD)), || {
            write(&dir, "Release planning", from_template(2, GENERAL));
        });
        assert!(summary(&dir).starts_with("# An email\n"));
        // These would be the newest from a template.
        write(&dir, "Hiring", from_template(3, ACTIONS));
        assert!(summary(&dir).starts_with("# Release planning\n"));
        assert_eq!(Meeting::load(&dir).unwrap().title, "Release planning");
    }

    #[test]
    fn the_kind_of_the_main_notes_is_known_without_them() {
        let (_tmp, dir) = meeting();
        write(&dir, "Release planning", from_template(1, GENERAL));
        // `notes.json` is held open: `summary.md` is gone already then.
        in_trouble(Some(Trouble::Held(NOTES_JSON)), || {
            write(&dir, "Release planning 2", from_template(2, GENERAL));
        });
        assert!(!dir.join(SUMMARY_MD).exists());
        write(&dir, "Who does what", from_template(3, ACTIONS));
        assert!(summary(&dir).starts_with("# Release planning 2\n"));
        let m = Meeting::load(&dir).unwrap();
        assert_eq!(m.title, "Release planning 2");
        let general = NotesFrom::Template(GENERAL.into());
        assert_eq!(usual(&dir, &m, &Config::default()), general);
    }

    #[test]
    fn own_words_stay_until_there_are_notes_from_them() {
        let (_tmp, dir) = meeting();
        let words = |text: &str| Some(NotesFrom::Instructions(text.into()));
        let set = |status, from: Option<NotesFrom>| {
            Meeting::update(&dir, |m| m.stages.set_notes(status, None, from)).unwrap();
        };
        let left = || Meeting::load(&dir).unwrap().stages.unwritten;
        write(&dir, "An email", from_words(1, "Write an email."));
        set(StageStatus::Failed, words(" Write a post. "));
        assert_eq!(left().as_deref(), Some("Write a post."));
        // Others are written, and the only version is deleted.
        write(&dir, "Release planning", from_template(2, GENERAL));
        assert!(delete(&dir, at(1)).unwrap() && delete(&dir, at(2)).unwrap());
        assert_eq!(left().as_deref(), Some("Write a post."));
        write(&dir, "A post", from_words(3, "Write a post."));
        assert_eq!(left(), None);

        // Writing them again failed. They go with the notes there are.
        set(StageStatus::Failed, words("Write a post."));
        assert!(delete(&dir, at(3)).unwrap());
        assert_eq!(left(), None);

        // Nobody wants them any more.
        set(StageStatus::Running, words("Write a poem."));
        discard_unwritten(&dir).unwrap();
        assert!(left().is_some(), "they are being written from");
        set(StageStatus::Failed, words("Write a poem."));
        discard_unwritten(&dir).unwrap();
        let stages = Meeting::load(&dir).unwrap().stages;
        assert_eq!((stages.unwritten, stages.summarize_from), (None, None));
        assert_eq!(stages.summarize.status, StageStatus::Skipped);
    }

    #[test]
    fn notes_that_are_there_are_not_written_twice() {
        let (_tmp, dir) = meeting();
        let general = Some(NotesFrom::Template(GENERAL.into()));
        let finish = || Meeting::update(&dir, |m| finish(&dir, m)).unwrap().1;
        let began = Timestamp::now();
        let run = |from: &Option<NotesFrom>| {
            Meeting::update(&dir, |m| {
                m.stages.set_notes(StageStatus::Running, None, from.clone());
                m.stages.summarize.updated_at = Some(began);
            })
            .unwrap();
        };
        let mut written = from_template(0, GENERAL);
        written.by.at = began - time::SignedDuration::from_secs(60);
        write(&dir, "Earlier", written.clone());
        run(&general);
        assert!(!finish(), "those were there before");
        // The end of the job can't be saved in `meeting.json`.
        written.by.at = began + time::SignedDuration::from_secs(60);
        store(&dir, &Version::new(&notes("Now"), written)).unwrap();
        run(&Some(NotesFrom::Template(ACTIONS.into())));
        assert!(!finish(), "those are others");
        run(&general);
        assert!(finish());
        let stage = Meeting::load(&dir).unwrap().stages.summarize;
        assert_eq!(stage.status, StageStatus::Done);
    }

    #[test]
    fn what_is_written_last_is_the_newest() {
        let (_tmp, dir) = meeting();
        // By a computer whose clock is an hour ahead.
        write(&dir, "Ahead", from_template(60, GENERAL));
        write(&dir, "Now", from_template(1, GENERAL));
        assert_eq!(titles(&all(&dir)), ["Ahead", "Now"]);
        assert!(summary(&dir).starts_with("# Now\n"));
    }

    #[test]
    fn deleting_removes_only_the_text_that_was_shown() {
        let (_tmp, dir) = meeting();
        write(&dir, "First", from_template(1, GENERAL));
        // A copy from another computer, with a line of its own.
        let mut copy = all(&dir).remove(0);
        copy.raw = b"# First\n\nFrom the laptop.\n".to_vec();
        store(&dir, &copy).unwrap();
        assert_eq!(all(&dir).len(), 1);
        delete(&dir, at(1)).unwrap();
        assert_eq!(all(&dir)[0].markdown, "# First\n\nFrom the laptop.\n");
        delete(&dir, at(1)).unwrap();
        assert!(all(&dir).is_empty());
    }

    #[test]
    fn what_is_not_a_version_is_skipped() {
        let (_tmp, dir) = meeting();
        write(&dir, "First", from_template(1, GENERAL));
        write(&dir, "Second", from_template(2, GENERAL));
        let folder = dir.join(NOTES_DIR);
        for (name, text) in [
            ("._x.json", "\0"),
            ("broken.json", "{"),
            ("other.json", r#"{"title":"No idea by whom"}"#),
            ("mine.md", "Text."),
        ] {
            std::fs::write(folder.join(name), text).unwrap();
        }
        assert_eq!(titles(&all(&dir)), ["First", "Second"]);
        // Without the Markdown, the JSON has all it needs.
        std::fs::remove_file(all(&dir)[0].path(&dir)).unwrap();
        assert_eq!(all(&dir)[0].markdown, "# First\n\nAbout First.\n");
        // The folder is the user's too: it stays with what they put there.
        delete(&dir, at(1)).unwrap();
        assert!(folder.join("mine.md").is_file());
    }

    #[test]
    fn versions_of_the_same_second_get_names_of_their_own() {
        let (_tmp, dir) = meeting();
        write(&dir, "Sales", from_template(0, GENERAL));
        for (i, title) in ["One", "Two"].into_iter().enumerate() {
            let mut written = from_template(1, ACTIONS);
            written.by.at = at(1) + time::SignedDuration::from_millis(i as i64);
            write(&dir, title, written);
        }
        assert_eq!(files(&dir).len(), 4);
        assert_eq!(titles(&all(&dir)), ["Sales", "One", "Two"]);
    }

    #[test]
    fn instructions_saved_as_a_template_take_their_notes_along() {
        let (_tmp, dir) = meeting();
        write(&dir, "Email 1", from_words(1, "Write an email."));
        write(&dir, "Email 2", from_words(2, "Write an email."));
        write(&dir, "A post", from_words(3, "Write a post."));
        let template = saved_as("test-email", "Follow-up");
        let words = NotesFrom::Instructions("Write an email.".into());
        Meeting::update(&dir, |m| {
            m.stages.set_notes(StageStatus::Failed, None, Some(words));
        })
        .unwrap();
        assert_eq!(
            move_to_template(&dir, "Write an email.", &template).unwrap(),
            2
        );
        let stages = Meeting::load(&dir).unwrap().stages;
        let of_template = Some(NotesFrom::Template("test-email".into()));
        assert_eq!(
            (stages.summarize_from, stages.unwritten),
            (of_template, None)
        );
        let of = |v: &Version| v.written.from();
        let found = all(&dir);
        assert_eq!(titles(&found), ["Email 1", "Email 2", "A post"]);
        assert_eq!(of(&found[0]), NotesFrom::Template("test-email".into()));
        assert_eq!(of(&found[1]), NotesFrom::Template("test-email".into()));
        assert_eq!(
            of(&found[2]),
            NotesFrom::Instructions("Write a post.".into())
        );
        // A template's notes go before the user's own.
        assert!(found[1].main);
        // Named after what they are now, and nothing left of the old names.
        let names = files(&dir);
        let of = |name: &str| names.iter().filter(|f| f.contains(name)).count();
        assert_eq!(
            (of(" Follow-up."), of(" Custom notes."), names.len()),
            (2, 2, 4)
        );
    }

    #[test]
    fn automatic_notes_stay_of_the_kind_the_meeting_has() {
        let (_tmp, dir) = meeting();
        let mut cfg = Config::default();
        cfg.summary.template = "key-takeaways".into();
        let kinds = |cfg: &Config| {
            let m = Meeting::load(&dir).unwrap();
            let all = versions(&dir, &m);
            (usual_of(&all, &m, cfg), again_of(&all, &m, cfg))
        };
        let template = |id: &str| NotesFrom::Template(id.into());
        assert_eq!(kinds(&cfg).0, template("key-takeaways"));
        // Written once for this meeting: not what comes by itself.
        write(&dir, "An email", from_words(1, "Write an email."));
        let words = NotesFrom::Instructions("Write an email.".into());
        assert_eq!(kinds(&cfg), (template("key-takeaways"), words));

        write(&dir, "To do", from_template(2, "action-items"));
        let both = (template("action-items"), template("action-items"));
        assert_eq!(kinds(&cfg), both);
        // A template that was deleted can't be used again, here or in Settings.
        delete(&dir, at(2)).unwrap();
        delete(&dir, at(1)).unwrap();
        write(&dir, "Sales", from_template(3, GONE));
        let both = (template("key-takeaways"), template("key-takeaways"));
        assert_eq!(kinds(&cfg), both);
        cfg.summary.template = GONE.into();
        assert_eq!(kinds(&cfg).0, template(DEFAULT_TEMPLATE));
    }
}
