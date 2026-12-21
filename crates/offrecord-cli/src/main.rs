//! Developer CLI: run Offrecord's pipeline without the desktop UI.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use offrecord_core::config::Config;
use offrecord_core::ffmpeg::Ffmpeg;
use offrecord_core::finalize::finalize_session;
use offrecord_core::import::{ImportMode, import_file};
use offrecord_core::meeting::{Meeting, NotesFrom};
use offrecord_core::staging::{SessionState, list_sessions};
use offrecord_core::time::{self, Timestamp};
use offrecord_core::{convert, index, native_host, paths, pipeline, providers, secrets};

#[derive(Parser)]
#[command(name = "offrecord", version, about = "Offrecord developer CLI")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Print app data locations, the config and which providers are usable.
    Info,
    /// Set the library folder (normally chosen in the app's onboarding).
    SetLibrary { path: PathBuf },
    /// Store an API key in the OS keychain (read from stdin or a prompt).
    SetKey {
        /// Provider id: xai, openai, anthropic, gemini, openrouter.
        provider: String,
    },
    /// Remove an API key from the OS keychain.
    DeleteKey { provider: String },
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
    /// Install the MCP server binary and print how to connect agents to it.
    InstallMcp {
        /// Path to the offrecord-mcp binary (default: next to this CLI).
        #[arg(long)]
        binary: Option<PathBuf>,
    },
    /// List recordings waiting in the staging folder.
    Staging,
    /// Finalize completed or interrupted recordings into the library.
    Finalize {
        /// Only this session.
        session: Option<String>,
    },
    /// Import an audio/video file into the library.
    Import {
        file: PathBuf,
        /// Move the file instead of copying it.
        #[arg(long = "move")]
        move_file: bool,
        #[arg(long)]
        title: Option<String>,
    },
    /// Transcribe a meeting folder (or every pending meeting with --pending).
    Transcribe {
        dir: Option<PathBuf>,
        #[arg(long)]
        pending: bool,
    },
    /// Write AI notes for a meeting folder (or every transcribed meeting
    /// without notes with --pending). Earlier notes stay as versions.
    Summarize {
        dir: Option<PathBuf>,
        #[arg(long)]
        pending: bool,
        /// Template id (see `templates`); by default that of the meeting's
        /// notes, or else the one in Settings.
        #[arg(long)]
        template: Option<String>,
        /// What to write, in your own words, instead of a template.
        #[arg(long, conflicts_with = "template")]
        instructions: Option<String>,
    },
    /// Name a video meeting's speakers from frames of its video (sent to
    /// the notes provider), joining speakers the frames show as one person;
    /// --pending: every transcribed video meeting not named yet.
    NameSpeakers {
        dir: Option<PathBuf>,
        #[arg(long)]
        pending: bool,
        /// Leave the changes for review in the app instead of applying them.
        #[arg(long)]
        review: bool,
    },
    /// List note templates.
    Templates,
    /// Rebuild the search index from the library folder.
    Reindex,
    /// List meetings in the index.
    List,
    /// Search titles, notes and transcripts.
    Search { query: Vec<String> },
}

fn library(config: &Config) -> Result<PathBuf> {
    config
        .library_dir
        .clone()
        .context("no library folder configured (run `set-library`)")
}

fn reindex_one(dir: &Path) -> Result<()> {
    let mut conn = index::open(&paths::index_db())?;
    index::index_meeting(&mut conn, dir)?;
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .init();
    let config = Config::load()?;
    match Cli::parse().command {
        Command::Info => {
            println!("app data:  {}", paths::app_data_dir().display());
            println!("config:    {}", paths::config_file().display());
            println!("index:     {}", paths::index_db().display());
            println!("staging:   {}", paths::staging_dir().display());
            let has_key = secrets::has_api_key;
            let chain = |c: Vec<providers::Resolved>| {
                c.iter()
                    .map(|r| format!("{} ({})", r.provider.name, r.model))
                    .collect::<Vec<_>>()
                    .join(" → ")
            };
            match providers::stt_candidates(&config, &has_key) {
                Ok(c) => println!("transcription: {}", chain(c)),
                Err(e) => println!("transcription: unavailable: {e}"),
            }
            match providers::llm_candidates(&config, &has_key) {
                Ok(c) => println!("notes:         {}", chain(c)),
                Err(e) => println!("notes:         unavailable: {e}"),
            }
            println!("{}", serde_json::to_string_pretty(&config)?);
        }
        Command::SetLibrary { path } => {
            std::fs::create_dir_all(&path)?;
            let path = path.canonicalize()?;
            let mut config = config;
            config.library_dir = Some(path.clone());
            config.save()?;
            println!("library: {}", path.display());
        }
        Command::SetKey { provider } => {
            if providers::spec(&provider).is_none() {
                bail!("unknown provider `{provider}`");
            }
            let key = rpassword::prompt_password(format!("{provider} API key: "))?;
            if key.trim().is_empty() {
                bail!("empty key");
            }
            secrets::set_api_key(&provider, &key)?;
            println!("saved {provider} key to the keychain");
        }
        Command::DeleteKey { provider } => {
            secrets::delete_api_key(&provider)?;
            println!("removed {provider} key");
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
        Command::InstallMcp { binary } => {
            let binary = match binary {
                Some(b) => b,
                None => std::env::current_exe()?
                    .parent()
                    .context("no parent dir")?
                    .join(if cfg!(windows) {
                        "offrecord-mcp.exe"
                    } else {
                        "offrecord-mcp"
                    }),
            };
            if !binary.is_file() {
                bail!(
                    "MCP binary not found at {} (run `cargo build -p offrecord-mcp` first)",
                    binary.display()
                );
            }
            let path = native_host::install_binary(&binary, "offrecord-mcp")?;
            let p = path.display();
            println!("installed: {p}\n");
            println!("Claude Code:\n  claude mcp add offrecord -- \"{p}\"\n");
            println!(
                "Claude Desktop / Cursor (mcpServers in claude_desktop_config.json or ~/.cursor/mcp.json):\n  \"offrecord\": {{ \"command\": \"{p}\" }}\n"
            );
            println!(
                "Codex (~/.codex/config.toml):\n  [mcp_servers.offrecord]\n  command = \"{p}\""
            );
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
        Command::Finalize { session } => {
            let library = library(&config)?;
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
                    Ok(dir) => {
                        reindex_one(&dir)?;
                        println!("{}: {}", s.id, dir.display());
                    }
                    Err(e) => println!("{}: failed: {e}", s.id),
                }
            }
        }
        Command::Import {
            file,
            move_file,
            title,
        } => {
            let library = library(&config)?;
            let ff = Ffmpeg::locate()?;
            let mode = if move_file {
                ImportMode::Move
            } else {
                ImportMode::Copy
            };
            if convert::is_needed(&file) {
                // Not on stdout: there only the folder is printed.
                eprintln!("Converting so it plays in the app. A long video takes minutes.");
            }
            let dir = import_file(&ff, &library, &file, mode, title.as_deref())?;
            reindex_one(&dir)?;
            println!("{}", dir.display());
        }
        Command::Transcribe { dir, pending } => {
            let ff = Ffmpeg::locate()?;
            let dirs: Vec<PathBuf> = match (dir, pending) {
                (Some(d), _) => vec![d],
                (None, true) => index::scan_library(&library(&config)?)
                    .into_iter()
                    .filter(|d| {
                        Meeting::load(d).is_ok_and(|m| {
                            m.stages.transcribe.status
                                == offrecord_core::meeting::StageStatus::Pending
                        })
                    })
                    .collect(),
                (None, false) => bail!("pass a meeting folder or --pending"),
            };
            for d in dirs {
                print!("{} … ", d.display());
                match pipeline::transcribe_meeting(&d, &config, &ff).await {
                    Ok(record) => {
                        offrecord_core::usage::append(&[record])?;
                        reindex_one(&d)?;
                        println!("done");
                    }
                    Err(e) => println!("failed: {e}"),
                }
            }
        }
        Command::Summarize {
            dir,
            pending,
            template,
            instructions,
        } => {
            let from = template
                .map(NotesFrom::Template)
                .or(instructions.map(NotesFrom::Instructions));
            let dirs: Vec<PathBuf> = match (dir, pending) {
                (Some(d), _) => vec![d],
                (None, true) => index::scan_library(&library(&config)?)
                    .into_iter()
                    .filter(|d| {
                        Meeting::load(d).is_ok_and(|m| {
                            use offrecord_core::meeting::StageStatus;
                            m.stages.transcribe.status == StageStatus::Done
                                && m.stages.summarize.status == StageStatus::Pending
                        })
                    })
                    .collect(),
                (None, false) => bail!("pass a meeting folder or --pending"),
            };
            for d in dirs {
                print!("{} … ", d.display());
                let (result, records) =
                    offrecord_core::notes::summarize_meeting(&d, &config, from.clone()).await;
                offrecord_core::usage::append(&records)?;
                match result {
                    Ok(n) => {
                        reindex_one(&d)?;
                        println!("done: {}", n.title);
                    }
                    Err(e) => println!("failed: {e}"),
                }
            }
        }
        Command::NameSpeakers {
            dir,
            pending,
            review,
        } => {
            let ff = Ffmpeg::locate()?;
            let dirs: Vec<PathBuf> = match (dir, pending) {
                (Some(d), _) => vec![d],
                (None, true) => index::scan_library(&library(&config)?)
                    .into_iter()
                    .filter(|d| {
                        Meeting::load(d).is_ok_and(|m| offrecord_core::naming::wants_names(d, &m))
                    })
                    .collect(),
                (None, false) => bail!("pass a meeting folder or --pending"),
            };
            for d in dirs {
                print!("{} … ", d.display());
                let mode = if review {
                    let id = Meeting::load(&d)?.id;
                    offrecord_core::naming::Mode::Review {
                        frames_dir: offrecord_core::naming::review_frames_dir(&id),
                    }
                } else {
                    offrecord_core::naming::Mode::Apply
                };
                let (result, records) =
                    offrecord_core::naming::name_speakers(&d, &config, &ff, &mode).await;
                offrecord_core::usage::append(&records)?;
                match result {
                    Ok(o) if review => {
                        reindex_one(&d)?;
                        println!(
                            "{} frames: {} changes to review in the app (see {})",
                            o.frames,
                            o.review,
                            offrecord_core::naming::RAW_FILE
                        );
                    }
                    Ok(o) => {
                        reindex_one(&d)?;
                        println!(
                            "{} frames: {} named, {} merged, {} split (see {})",
                            o.frames,
                            o.named,
                            o.merged,
                            o.split,
                            offrecord_core::naming::RAW_FILE
                        );
                    }
                    Err(e) => println!("failed: {e}"),
                }
            }
        }
        Command::Templates => {
            for t in offrecord_core::templates::list() {
                let kind = if t.builtin { "built-in" } else { "custom" };
                println!("{:<20} {:<24} {kind:<9} {}", t.id, t.name, t.description);
            }
        }
        Command::Reindex => {
            let mut conn = index::open(&paths::index_db())?;
            let n = index::rebuild(&mut conn, &library(&config)?)?;
            println!("indexed {n} meetings");
        }
        Command::List => {
            let conn = index::open(&paths::index_db())?;
            for m in index::list_meetings(&conn, &index::ListFilter::default())? {
                let started = Timestamp::from_millisecond(m.started_at_ms)
                    .map(|t| time::local(t).strftime("%Y-%m-%d %H:%M").to_string())
                    .unwrap_or_default();
                println!(
                    "{started}  {:<9} transcript:{:<8} {}  [{}]",
                    m.source, m.transcribe, m.title, m.id
                );
            }
        }
        Command::Search { query } => {
            let conn = index::open(&paths::index_db())?;
            for hit in index::search(&conn, &query.join(" "), 20)? {
                let at = hit
                    .start_ms
                    .map(|ms| offrecord_core::transcript::format_timestamp(ms as u64))
                    .unwrap_or_else(|| "notes".into());
                println!(
                    "{} [{at}] {}: {}",
                    hit.title,
                    hit.speaker.as_deref().unwrap_or_default(),
                    hit.plain_snippet()
                );
            }
        }
    }
    Ok(())
}
