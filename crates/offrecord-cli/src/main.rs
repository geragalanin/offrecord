//! Developer CLI: run Offrecord's pipeline without the desktop UI.

use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use offrecord_core::config::Config;
use offrecord_core::ffmpeg::Ffmpeg;
use offrecord_core::finalize::finalize_session;
use offrecord_core::staging::{SessionState, list_sessions};
use offrecord_core::{native_host, paths};

#[derive(Parser)]
#[command(name = "offrecord", version, about = "Offrecord developer CLI")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Print app data locations and the current config.
    Info,
    /// Set the library folder (normally chosen in the app's onboarding).
    SetLibrary { path: PathBuf },
    /// Install the native messaging host for Chromium-based browsers.
    InstallHost {
        /// Register the development host name used by `bun run dev:extension`.
        #[arg(long)]
        dev: bool,
        /// Path to the offrecord-host binary (default: next to this CLI).
        #[arg(long)]
        binary: Option<PathBuf>,
        /// Extra extension IDs allowed to connect (e.g. a Chrome Web Store ID).
        #[arg(long = "extension-id")]
        extension_ids: Vec<String>,
    },
    /// List recordings waiting in the staging folder.
    Staging,
    /// Finalize completed or interrupted recordings into the library.
    Finalize {
        /// Only this session.
        session: Option<String>,
        /// Override the library folder from the config.
        #[arg(long)]
        library: Option<PathBuf>,
    },
}

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .init();
    match Cli::parse().command {
        Command::Info => {
            println!("app data:  {}", paths::app_data_dir().display());
            println!("config:    {}", paths::config_file().display());
            println!("staging:   {}", paths::staging_dir().display());
            let config = Config::load()?;
            println!("{}", serde_json::to_string_pretty(&config)?);
        }
        Command::SetLibrary { path } => {
            std::fs::create_dir_all(&path)?;
            let path = path.canonicalize()?;
            let mut config = Config::load()?;
            config.library_dir = Some(path.clone());
            config.save()?;
            println!("library: {}", path.display());
        }
        Command::InstallHost {
            dev,
            binary,
            extension_ids,
        } => {
            let binary = match binary {
                Some(b) => b,
                None => std::env::current_exe()?
                    .parent()
                    .context("no parent dir")?
                    .join(native_host::host_binary_name(false)),
            };
            if !binary.is_file() {
                bail!(
                    "host binary not found at {} (run `cargo build -p offrecord-host` first)",
                    binary.display()
                );
            }
            let mut ids = vec![native_host::EXTENSION_ID];
            ids.extend(extension_ids.iter().map(String::as_str));
            let installed = native_host::install(&binary, &ids, dev)?;
            println!("host binary: {}", installed.binary.display());
            if installed.manifests.is_empty() {
                println!("no Chromium-based browser profile folders found");
            }
            for m in installed.manifests {
                println!("manifest:    {}", m.display());
            }
        }
        Command::Staging => {
            for s in list_sessions(&paths::staging_dir())? {
                println!(
                    "{}  {:?}  seq={}  segments={}",
                    s.id,
                    s.state,
                    s.progress.last_seq,
                    s.progress.segments.len()
                );
            }
        }
        Command::Finalize { session, library } => {
            let library = match library {
                Some(l) => l,
                None => Config::load()?
                    .library_dir
                    .context("no library folder configured (run `set-library`)")?,
            };
            let ff = Ffmpeg::locate()?;
            for s in list_sessions(&paths::staging_dir())? {
                if session.as_deref().is_some_and(|id| id != s.id) {
                    continue;
                }
                if s.state == SessionState::Recording {
                    println!("{}: still recording, skipped", s.id);
                    continue;
                }
                match finalize_session(&ff, &s, &library) {
                    Ok(dir) => println!("{}: {}", s.id, dir.display()),
                    Err(e) => println!("{}: failed: {e}", s.id),
                }
            }
        }
    }
    Ok(())
}
