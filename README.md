# Offrecord

Local-first meeting recorder. Record Google Meet and Microsoft Teams calls from
Chrome, keep every
file on your own disk, transcribe with your own API keys, and let your AI agents
read your meetings through MCP.

> Status: early development (pre-v1). Not ready for everyday use yet.

## Install

1. Download `Offrecord_<version>_universal.dmg` from the
   [latest release](https://github.com/geragalanin/offrecord/releases/latest),
   open it and drag Offrecord onto the Applications folder next to it (opened
   straight from the disk image, it offers to move itself there). It is
   signed and notarized by Apple and runs on macOS 13 or later, on Apple
   silicon and Intel (recording calls in desktop apps needs macOS 14.2).
2. Install ffmpeg, which Offrecord uses for audio and video:
   `brew install ffmpeg`.
3. Add the Chrome extension, which comes with the app: open **Settings →
   Chrome extension** in Offrecord and follow the steps (**Load unpacked** on
   `chrome://extensions`). A Chrome Web Store listing comes later.

Offrecord updates itself: it asks GitHub for new versions at launch and once
a day, downloads them in the background and restarts to install them when it
is idle (never during a call or a recording). **Offrecord → Check for
Updates…** checks now. Both can be turned off in Settings → About.

Prefer to build it yourself? No certificate is needed: see
[docs/development.md](docs/development.md#building-from-source).

## Why

- **Your files, your folder.** Recordings, transcripts and notes live in a folder
  you choose, as plain video, audio, JSON and Markdown files.
- **Your keys, your models.** Bring an API key for speech-to-text (xAI, OpenAI,
  more coming) and for notes (Anthropic, OpenAI, xAI, Gemini, OpenRouter, or a
  local model). Auto mode picks the best provider and falls back when one fails.
- **Bot-free.** A Chrome extension records the call tab, and the app itself
  offers to record calls in the Microsoft Teams app: no bot joins your call.
- **Speaker-aware.** Diarization plus your own microphone track and the call
  page's participant names tell who said what.
- **Know what you spend.** Every request records its cost, so you can see
  spending per service, per meeting and per period, and set a monthly budget.
- **Out of the way.** Offrecord lives in the menu bar; closing the window keeps
  it ready for the next call.
- **Agent-ready.** A built-in MCP server lets Claude, Cursor, Codex and other
  agents list, search and read your meetings.

## How it works

```
Chrome (Meet / Teams tab) ──tabCapture──▶ Offrecord extension
        │ native messaging (chunks)
        ▼
offrecord-host ──▶ staging folder ──▶ Offrecord app: finalize ▶ transcribe ▶ summarize ▶ index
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
| `crates/offrecord-capture` | Call detection and recording for desktop call apps (Microsoft Teams, macOS) |
| `crates/offrecord-mcp` | MCP server (stdio) exposing your recordings to agents |
| `crates/offrecord-cli` | Developer CLI for processing recordings without the UI |
| `packages/protocol` | Message types shared by the extension and the host |

## Development

Requirements: Rust (stable), [Bun](https://bun.sh), ffmpeg on `PATH`, and on
macOS the Xcode command line tools.

```bash
bun install
bun run dev              # desktop app
bun run dev:extension    # extension in watch mode
cargo test --workspace
bun run lint && bun run typecheck
```

## License

[MIT](LICENSE)
