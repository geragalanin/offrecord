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
    /// What the last launch left, until it is taken.
    left: Saved,
    jobs: Vec<Job>,
}

impl Unfinished {
    pub fn open(file: PathBuf) -> Self {
        let left = match fsutil::read_json(&file) {
            Ok(saved) => saved,
            Err(e) => {
                if e.kind() != std::io::ErrorKind::NotFound {
                    tracing::warn!("the waiting jobs can't be read: {e}");
                }
                Saved::default()
            }
        };
        Self {
            file,
            left,
            jobs: Vec::new(),
        }
    }

    /// The jobs of the last launch, and whether it quit as it should.
    pub fn take_left(&mut self) -> (Vec<Job>, bool) {
        let left = std::mem::take(&mut self.left);
        (left.jobs, left.quit)
    }

    pub fn add(&mut self, job: &Job) {
        self.jobs.push(job.clone());
        self.save(false);
    }

    /// The meeting's job is done. A meeting has one at a time.
    pub fn remove(&mut self, id: &str) {
        self.jobs.retain(|job| job.meeting() != Some(id));
        self.save(false);
    }

    pub fn quit(&mut self) {
        self.save(true);
    }

    fn save(&self, quit: bool) {
        let saved = Saved {
            quit,
            // Those not taken yet are still to be done.
            jobs: self.left.jobs.iter().chain(&self.jobs).cloned().collect(),
        };
        if let Err(e) = fsutil::write_json_atomic(&self.file, &saved) {
            tracing::warn!("the next launch won't know about waiting jobs: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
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
            template: Some("sales-call".into()),
        };
        let names = Job::NameSpeakers {
            id: "d".into(),
            dir: "/lib/d".into(),
            run: NamingRun::AfterTranscript { notes: true },
        };
        let mut first = Unfinished::open(file.clone());
        assert_eq!(first.take_left(), (vec![], false));
        for job in [&transcribe("a"), &transcribe("b"), &notes, &names] {
            first.add(job);
        }
        first.remove("a");

        let mut crashed = Unfinished::open(file.clone());
        let left = vec![transcribe("b"), notes, names];
        // One that is added before the rest is taken doesn't replace it.
        crashed.add(&transcribe("e"));
        assert_eq!(Unfinished::open(file.clone()).take_left().0.len(), 4);
        assert_eq!(crashed.take_left(), (left, false));
        crashed.quit();
        assert_eq!(
            Unfinished::open(file).take_left(),
            (vec![transcribe("e")], true)
        );
    }
}
