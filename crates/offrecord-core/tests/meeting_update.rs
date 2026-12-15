//! Several processes changing one meeting, like the app and the MCP server.

use std::path::PathBuf;
use std::process::{Command, Stdio};

use offrecord_core::meeting::{Meeting, Source};
use offrecord_core::time::Timestamp;

const DIR: &str = "OFFRECORD_TEST_MEETING_DIR";
const WRITER: &str = "OFFRECORD_TEST_WRITER";
/// Few, because a writer that waits over 5 seconds saves without the lock: a
/// slow CI disk must get through all rounds sooner than that.
const ROUNDS: usize = 5;

/// One writer process: the test below starts this file's binary again with
/// the variables set. Without them (a normal test run) it does nothing.
#[test]
fn writer_process() {
    let (Ok(dir), Ok(writer)) = (std::env::var(DIR), std::env::var(WRITER)) else {
        return;
    };
    let dir = PathBuf::from(dir);
    for i in 0..ROUNDS {
        Meeting::update(&dir, |m| m.tags.push(format!("{writer}-{i}"))).unwrap();
    }
}

#[test]
fn processes_changing_one_meeting_lose_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let m = Meeting::new("M", Source::Recorded, Timestamp::now());
    m.save(tmp.path()).unwrap();

    let writers: Vec<_> = (0..3)
        .map(|n| {
            Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "writer_process"])
                .env(DIR, tmp.path())
                .env(WRITER, n.to_string())
                .stdout(Stdio::null())
                .spawn()
                .unwrap()
        })
        .collect();
    // This process writes too.
    for i in 0..ROUNDS {
        Meeting::update(tmp.path(), |m| m.title.push_str(&format!(" {i}"))).unwrap();
    }
    for mut w in writers {
        assert!(w.wait().unwrap().success());
    }

    let m = Meeting::load(tmp.path()).unwrap();
    assert_eq!(m.title, "M 0 1 2 3 4");
    assert_eq!(m.tags.len(), 3 * ROUNDS, "{:?}", m.tags);
}
