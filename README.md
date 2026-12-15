# Offrecord

Local-first meeting recorder. Record Google Meet, Zoom and Microsoft Teams
calls, keep every file on your own disk, transcribe with your own API keys, and
let your AI agents read your meetings through MCP.

> Status: early development (pre-v1). Not ready for everyday use yet.

## What it records

| Calls in | How | Where |
| --- | --- | --- |
| Google Meet | Chrome extension | macOS, Windows, Linux |
| Zoom | The Zoom app, no extension needed | macOS 14.2 or later |
| Microsoft Teams | The Teams app, or Chrome with the extension | App: macOS 14.2 or later; Chrome: macOS, Windows, Linux |
| Webex, Slack huddles | Their apps, no extension needed (not tested on real calls yet) | macOS 14.2 or later |
| Any other Chrome tab | Chrome extension, from its icon in the toolbar | macOS, Windows, Linux |

## Install

Download Offrecord from the
[releases page](https://github.com/geragalanin/offrecord/releases).

**macOS** (13 or later, Apple silicon and Intel)

1. Download `Offrecord_<version>_universal.dmg`, open it and drag Offrecord
   onto the Applications folder next to it (opened straight from the disk
   image, it offers to move itself there). It is signed and notarized by
   Apple.
2. Install ffmpeg, which Offrecord uses for audio and video:
   `brew install ffmpeg`.

**Windows** (10 and 11, x64)

1. Download and run `Offrecord_<version>_x64-setup.exe`. It installs for your
   user, without administrator rights. Until the installer is code-signed,
   Windows may say it protected your PC: choose **More info → Run anyway**.
2. Install ffmpeg: `winget install Gyan.FFmpeg`.

**Linux** (x86_64; Ubuntu 22.04 or later, or another distribution with glibc
2.35 or newer)

- Ubuntu, Debian and their relatives: download
  `Offrecord_<version>_amd64.deb` and run
  `sudo apt install ./Offrecord_<version>_amd64.deb`, which installs ffmpeg
  too.
- Anywhere else: download `Offrecord_<version>_amd64.AppImage`, make it
  executable (`chmod +x`), keep it in a folder of your own such as
  `~/Applications` and start it. Install ffmpeg with your package manager
  (not as a snap, which can't read Offrecord's files).
  The tray icon needs AppIndicator support (on GNOME, the AppIndicator
  extension).

Then add the Chrome extension, which comes with the app: open **Settings →
Chrome extension** in Offrecord and follow the steps (**Load unpacked** on
`chrome://extensions`). A Chrome Web Store listing comes later.

Recording calls in desktop apps (Zoom, Microsoft Teams and others) works on
macOS 14.2 or later. On Windows and Linux, join the call in Chrome and record
it with the extension; everything else (import, transcription, notes, search,
MCP) works the same on all three.

Offrecord updates itself: it asks GitHub for new versions at launch and once
a day, downloads them in the background and restarts to install them when it
is idle (never during a call or a recording). **Settings → About** checks now,
and both can be turned off there. On Windows the installer runs for a moment
and starts the new version; the AppImage replaces itself; the .deb asks for
your password, so it waits for you to choose **Restart to update**.

Pre-releases (versions with a dash, such as 0.1.0-rc.4) don't update
themselves: GitHub offers only full releases as the latest one, so install the
next pre-release by hand. Automatic updates start with the first full release.

Prefer to build it yourself? No certificate is needed: see
[docs/development.md](docs/development.md#building-from-source).

## Why

- **Your files, your folder.** Recordings, transcripts and notes live in a folder
  you choose, as plain video, audio, JSON and Markdown files.
- **Your keys, your models.** Bring an API key for speech-to-text (xAI, OpenAI
  or OpenRouter, more coming) and for notes (Anthropic, OpenAI, xAI, Gemini,
  OpenRouter, or a local model). Auto mode picks the best provider and falls
  back when one fails.
- **Bot-free.** A Chrome extension records the call tab, and on macOS the app
  itself offers to record calls in the Zoom, Microsoft Teams, Webex and Slack
  apps: no bot joins your call.
- **Speaker-aware.** Diarization (xAI, OpenRouter) plus your own microphone
  track and the call page's participant names tell who said what.
- **Know what you spend.** Every request records its cost, so you can see
  spending per service, per meeting and per period, and set a monthly budget.
- **Out of the way.** Offrecord lives in the menu bar (the tray on Windows and
  Linux); closing the window keeps it ready for the next call.
- **Agent-ready.** A built-in MCP server lets Claude, ChatGPT, Cursor, Codex
  and other agents list, search, read and tag your meetings.

## How it works

```
Chrome (Meet / Teams tab)          Zoom / Teams app (macOS)
        │ extension, tabCapture             │ recorded by the Offrecord app
        ▼ native messaging                  │
offrecord-host ──▶ staging folder ◀─────────┘
                         │
                         ▼
       Offrecord app: finalize ▶ transcribe ▶ summarize ▶ index
                         │
       your library folder (video, transcript.md, summary.md)
                         │
       offrecord-mcp ◀── your AI agents
```

Start with [docs/getting-started.md](docs/getting-started.md). See
[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for details,
[docs/mcp.md](docs/mcp.md) to connect your AI agents,
[docs/development.md](docs/development.md) to build and try it, and
[docs/ROADMAP.md](docs/ROADMAP.md) for what is planned.

## Repository layout

| Path | What |
| --- | --- |
| `apps/desktop` | Tauri v2 desktop app (Rust shell + React UI) |
| `apps/extension` | Chrome MV3 extension (WXT) |
| `crates/offrecord-core` | Shared library: paths, config, library layout, pipeline, providers |
| `crates/offrecord-host` | Chrome native messaging host that writes recordings to disk |
| `crates/offrecord-capture` | Call detection and recording for desktop call apps (Zoom, Microsoft Teams, Webex and Slack; macOS) |
| `crates/offrecord-mcp` | MCP server (stdio) exposing your recordings to agents |
| `crates/offrecord-cli` | Developer CLI for processing recordings without the UI |
| `packages/protocol` | Message types shared by the extension and the host |

## Development

Requirements: Rust (stable), [Bun](https://bun.sh), ffmpeg on `PATH`, and on
macOS the Xcode command line tools (Windows and Linux:
[docs/development.md](docs/development.md#prerequisites)).

```bash
bun install
bun run dev              # desktop app
bun run dev:extension    # extension in watch mode
cargo test --workspace
bun run lint && bun run typecheck
```

## License

[MIT](LICENSE)
