//! Chrome native messaging host for Offrecord.
//!
//! Chrome starts this process when the extension calls `connectNative` and
//! talks to it over stdin/stdout with length-prefixed JSON messages. The host
//! writes recordings into the staging folder; it must never print anything
//! else to stdout. Logs go to `<app data>/logs/host.log`.

mod framing;
mod host;

use std::io::{self, BufReader, BufWriter, Write};
use std::sync::Mutex;

use offrecord_core::paths;

fn init_logging() {
    let dir = paths::logs_dir();
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let Ok(file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("host.log"))
    else {
        return;
    };
    let filter = tracing_subscriber::EnvFilter::try_from_env("OFFRECORD_LOG")
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_ansi(false)
        .with_writer(Mutex::new(file))
        .try_init();
}

fn main() {
    init_logging();
    // Chrome passes the calling extension origin as the first argument.
    let caller = std::env::args().nth(1).unwrap_or_default();
    tracing::info!(version = env!("CARGO_PKG_VERSION"), %caller, "host started");

    // Read fresh for every connection: Chrome starts the host per connection.
    let config = offrecord_core::config::Config::load().ok();
    let library = config.as_ref().and_then(|c| c.library_dir.clone());
    let modes = config.map(|c| c.calls.modes).unwrap_or_default();
    let mut host = host::Host::new(paths::staging_dir(), library).with_modes(modes);
    let mut input = BufReader::new(io::stdin().lock());
    let mut output = BufWriter::new(io::stdout().lock());

    loop {
        let bytes = match framing::read_message(&mut input) {
            Ok(Some(b)) => b,
            Ok(None) => break,
            Err(e) => {
                tracing::error!("read failed: {e}");
                break;
            }
        };
        for reply in host.handle_bytes(&bytes) {
            let json = serde_json::to_vec(&reply).expect("host messages serialize");
            if let Err(e) = framing::write_message(&mut output, &json).and_then(|()| output.flush())
            {
                tracing::error!("write failed: {e}");
                return;
            }
        }
        if host.take_completed() {
            wake_app();
        }
    }
    tracing::info!(session = ?host.session_id(), "connection closed");
}

/// Asks the desktop app to finalize the recording. The app also watches the
/// staging folder, so failure here only delays processing until it runs.
fn wake_app() {
    #[cfg(target_os = "macos")]
    {
        let result = std::process::Command::new("open")
            .args(["-g", "-j", "-b", "app.offrecord.desktop"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
        tracing::info!(?result, "asked the app to finalize");
    }
}
