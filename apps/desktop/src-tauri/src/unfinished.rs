//! Which jobs wait or run, kept in the app's own folder: many can be in the
//! queue when the app quits (a pile of imports, calls back to back), and the
//! next launch goes on with them. Not in `meeting.json`, because another
//! computer with the same synced library would do, and pay for, the same work.

use std::path::PathBuf;

use offrecord_core::fsutil;
use serde::{Deserialize, Serialize};

use crate::jobs::Job;

#[derive(Debug, Default, Serialize, Deserialize)]
struct Saved {
    /// The app quit as it should. A job that was running then is not what
    /// ended it.
    #[serde(default)]
    quit: bool,
    #[serde(default)]
    jobs: Vec<Job>,
}

#[derive(Debug)]
pub struct Unfinished {
    file: PathBuf,
    /// What the last launch left. A job stays here until it is queued again or
    /// not needed any more, so that a crash in between, or a library on a disk
    /// that isn't connected yet, doesn't lose it.
    left: Saved,
    /// There was a list at launch, so every job of this computer is known.
    is_known: bool,
    jobs: Vec<Job>,
}

impl Unfinished {
    pub fn open(file: PathBuf) -> Self {
        let (left, is_known) = match fsutil::read_json(&file) {
            Ok(saved) => (saved, true),
            Err(e) => {
                if e.kind() != std::io::ErrorKind::NotFound {
                    tracing::warn!("the waiting jobs can't be read: {e}");
                }
                (Saved::default(), false)
            }
        };
        Self {
            file,
            left,
            is_known,
            jobs: Vec::new(),
        }
    }

    /// The jobs of the last launch that are still to be queued, and whether it
    /// quit as it should.
    pub fn left(&self) -> (Vec<Job>, bool) {
        (self.left.jobs.clone(), self.left.quit)
    }

    /// Whether the last launch kept a list, also an empty one.
    pub fn is_known(&self) -> bool {
        self.is_known
    }

    pub fn add(&mut self, job: &Job) {
        // In place of one the last launch left for the same meeting.
        self.left
            .jobs
            .retain(|left| left.meeting() != job.meeting());
        self.jobs.push(job.clone());
        self.save(false);
    }

    /// A job of the last launch isn't needed any more. One that was queued for
    /// the same meeting since stays.
    pub fn forget_left(&mut self, id: &str) {
        self.left.jobs.retain(|job| job.meeting() != Some(id));
        self.save(false);
    }

    /// The meeting's job is done, or not wanted any more. A meeting has one at
    /// a time.
    pub fn remove(&mut self, id: &str) {
        for jobs in [&mut self.jobs, &mut self.left.jobs] {
            jobs.retain(|job| job.meeting() != Some(id));
        }
        self.save(false);
    }

    pub fn quit(&mut self) {
        self.save(true);
    }

    fn save(&self, quit: bool) {
        let saved = Saved {
            quit,
            jobs: self.left.jobs.iter().chain(&self.jobs).cloned().collect(),
        };
        if let Err(e) = fsutil::write_json_atomic(&self.file, &saved) {
            tracing::warn!("the next launch won't know about waiting jobs: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use offrecord_core::meeting::NotesFrom;

    use super::*;
    use crate::jobs::NamingRun;

    #[test]
    fn the_next_launch_gets_what_was_left_as_it_was_asked_for() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("queue.json");
        let transcribe = |id: &str| Job::Transcribe {
            id: id.into(),
            dir: PathBuf::from("/lib").join(id),
        };
        let notes = Job::Summarize {
            id: "c".into(),
            dir: "/lib/c".into(),
            from: Some(NotesFrom::Template("sales-call".into())),
        };
        let names = Job::NameSpeakers {
            id: "d".into(),
            dir: "/lib/d".into(),
            run: NamingRun::AfterTranscript { notes: true },
        };
        let mut first = Unfinished::open(file.clone());
        assert!(!first.is_known());
        for job in [&transcribe("a"), &transcribe("b"), &notes, &names] {
            first.add(job);
        }
        first.remove("a");

        let mut second = Unfinished::open(file.clone());
        assert!(second.is_known());
        let left = vec![transcribe("b"), notes.clone(), names.clone()];
        assert_eq!(second.left(), (left, false));
        // Queued again one by one: a crash in the middle loses none.
        second.add(&transcribe("b"));
        assert_eq!(second.left().0, [notes.clone(), names.clone()]);
        let mut third = Unfinished::open(file.clone());
        assert_eq!(third.left().0.len(), 3);
        // Done by hand before anything was queued again (the library's disk
        // was not there at launch): it isn't left over.
        third.add(&transcribe("b"));
        third.remove("b");
        third.remove("c");
        // Forgetting what was left doesn't touch what was queued since.
        third.add(&transcribe("f"));
        third.forget_left("f");
        assert_eq!(Unfinished::open(file.clone()).left().0.len(), 2);
        third.remove("f");
        third.quit();
        assert_eq!(Unfinished::open(file).left(), (vec![names], true));
    }
}
