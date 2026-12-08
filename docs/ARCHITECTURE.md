# Architecture

Offrecord is a local-first meeting recorder. Everything it produces is a plain
file in a folder the user chooses; the app never uploads anything except audio
sent to the speech-to-text provider, and the transcript sent to the language
model provider, using the user's own API keys.

## Components

| Component | Tech | Responsibility |
| --- | --- | --- |
| Desktop app (`apps/desktop`) | Tauri v2, Rust + React 19 | Library UI, settings, onboarding, finalization and processing pipeline, installs helper binaries |
| Extension (`apps/extension`) | Chrome MV3, WXT, TypeScript | Record button on Meet and Teams pages, tab + microphone capture, speaker hints, streams chunks to the host |
| Native host (`crates/offrecord-host`) | Rust | Spawned by Chrome via native messaging; writes chunks to the staging folder with acknowledgements |
| Core (`crates/offrecord-core`) | Rust | Paths, config, `meeting.json`, library scan/import, SQLite index, ffmpeg, providers, attribution, templates |
| MCP server (`crates/offrecord-mcp`) | Rust, `rmcp` | Read-only stdio MCP server over the index and library files |
| CLI (`crates/offrecord-cli`) | Rust | Developer entry point to run the pipeline without the UI |
| Protocol (`packages/protocol`) | TypeScript | Versioned extension ↔ host messages (mirrored by Rust types in core) |

No Node.js runtime ships with the app: provider APIs are plain HTTPS + JSON and
are called from Rust with `reqwest`. API keys never reach the webview.

## Locations

Resolved by `offrecord_core::paths` (not Tauri's resolver) so every binary agrees.
`OFFRECORD_HOME` overrides the root for tests and development.

```
<app data>/                    macOS: ~/Library/Application Support/Offrecord
  config.json                  library path, provider/model choices, theme, budget (no secrets)
  usage.jsonl                  one line per billed AI request (see "Usage and costs")
  index.db                     SQLite index (WAL, FTS5) — rebuildable cache
  staging/<id>/                recordings in progress, written by offrecord-host
  bin/                         stable copies of offrecord-host and offrecord-mcp
  logs/
```

API keys live in the OS keychain (macOS Keychain, Windows Credential Manager,
Secret Service on Linux).

## Library

The user picks the library folder during onboarding and can change it later in
Settings (move recordings, start a new empty library, or adopt an existing one).
Files are the source of truth; `index.db` can always be rebuilt from them.

```
<library>/
  2026/
    2026-12-08 14.30 Weekly product sync/
      meeting.json          metadata, source (recorded|imported), stage statuses
      video.mp4             or audio.m4a, or the original imported file
                            (audio.m4a after "Keep audio only")
      tracks/mic.opus       recorded meetings only: the user's microphone
      tracks/remote.opus    recorded meetings only: the meeting tab audio
      timeline.jsonl        recording clock, pauses, gaps, mute changes
      speaker-hints.jsonl   participants and active speaker from the call page
      raw/stt-<provider>.json
      transcript.json       canonical transcript (segments, speakers, words)
      transcript.md         human-readable transcript
      summary.md            AI notes
```

Rules:

- A folder is named once, when the recording is finalized or imported. Renaming
  a meeting only changes `meeting.json`.
- Only one process writes a given `meeting.json` at a time (the host while
  recording, the app afterwards), always via write-to-temp + rename.
- Processing state lives in `meeting.json`, so it survives an index rebuild.

## Recording flow (calls in Chrome)

Call pages are read by small adapters in `apps/extension/lib/platforms/`
(Google Meet, Microsoft Teams on teams.microsoft.com, teams.live.com and
teams.cloud.microsoft). Each reports whether a call is active, the mute state,
the title and participants, and returns `null` when unsure. Any other tab can be
recorded from the toolbar popup; it has no mute button to follow, so the
microphone is recorded the whole time and the popup says so.

1. The content script adds a **Record** button to the call page; a confirmation popover
   picks video+audio or audio only, microphone and language. The toolbar popup and
   a keyboard shortcut start recording too (Chrome requires the extension to be
   invoked before `tabCapture` is allowed).
2. An offscreen document builds one audio graph: tab audio goes back to the
   speakers and to the right channel; the microphone goes through a mute gate
   (silent while the user is muted in the call, or while the mute state is
   unknown) to the left channel. One
   `MediaRecorder` records the tab video plus this stereo audio, in 1-second chunks.
3. Chunks travel over native messaging to `offrecord-host` with a versioned
   protocol (`hello`, `chunk`, `ack`, `stop`). The host appends them to segment
   files in `staging/<id>/`, truncates to the last acknowledged chunk on reconnect,
   and marks a session `interrupted` (not finished) if the connection drops.
4. On stop the host marks the session complete and wakes the app. The app joins
   segments, remuxes to MP4 with `faststart`, splits the stereo audio into
   `mic.opus` and `remote.opus`, writes a mono mix for playback, creates a
   thumbnail and moves the folder into the library.
5. The pipeline then transcribes, attributes speakers, summarizes and indexes.

## Transcription and speakers

`Transcriber` adapters normalize provider output into one `Transcript` type and
declare capabilities (diarization, word timestamps, upload and duration limits).

- **Mixed + diarization** (e.g. xAI): one mono file, diarized speakers, then
  attribution.
- **Split tracks** (providers without diarization): the mic track is "Me", the
  remote track is everyone else, named with the call page's speaker hints.

Attribution compares microphone and remote loudness per segment to find the
user ("Me", or "Room 1..n" when several voices share the microphone), then names
remaining speakers by overlap with the call page's speaker hints. Raw provider
responses are kept so attribution can be re-run without paying again.

## Choosing providers

Every provider works on its own (with only an OpenAI or only an xAI key, that
provider transcribes and writes notes). For each step Offrecord builds an
ordered list of candidates (`offrecord_core::providers`):

- **Auto**: the best provider the user has a key for, then the rest
  (transcription: xAI, OpenAI; notes: Anthropic, OpenAI, xAI, Gemini,
  OpenRouter).
- **Explicit** provider and model: tried first; the others follow unless the
  user turned fallback off.

A candidate that fails with a key, balance, quota, outage, refusal or
malformed-answer error hands over to the next one. The provider that did the
work and the failed attempts are recorded in `meeting.json`.

## Notes (summaries)

Templates are Markdown files with front matter. Two clients cover all providers:
Anthropic Messages and OpenAI-compatible Chat Completions (OpenAI, xAI, Gemini,
OpenRouter, Ollama, LM Studio).

## Usage and costs

Every successful transcription or notes request becomes a `UsageRecord`
(`offrecord_core::usage`): provider, model, audio length or token counts, and a
cost. Costs are estimated from a dated price table (`offrecord_core::pricing`);
OpenRouter reports the real cost, which is used instead. Records are stored in
the meeting's `meeting.json` and appended to `<app data>/usage.jsonl`, so the
history survives deleting meetings. The **Usage and costs** screen aggregates
them by period, provider and meeting. An optional monthly budget pauses
automatic transcription and notes once reached; manual runs still work.

## Storage

Videos take most of the library's space. **Keep audio only**
(`offrecord_core::storage`) extracts the video's sound into an `.m4a` file
(copied without re-encoding when it is AAC), checks that it is as long as the
video, points `meeting.json` at it and records `video_removed`; the app then
moves the video to the Trash. Transcript, notes, separate tracks and thumbnail
stay. It runs for one meeting, for every recording older than a chosen age, or
automatically a few times a day (off by default). The meeting is marked busy
meanwhile, so no transcription reads a file that is being replaced.

## Menu bar

The app keeps running in the menu bar. Closing the window hides it and removes
the Dock icon (macOS accessory activation policy); the menu bar icon reopens it,
shows whether a recording is in progress and links to import, usage and
settings. "Open at login" starts it hidden (`--background`).

## MCP

`offrecord-mcp` is a stdio server that opens the index read-only per call, so it
works while the app is closed. Tools: `list_recordings`, `get_recording`,
`get_transcript`, `search_transcripts`, `get_recording_files`.

## UI

- Flat: no shadows, gradients or 3D; 1px borders and surface colors separate areas.
- Neutral zinc palette with a monochrome accent; red is reserved for recording.
- Light, dark and system themes.
- Inter Variable for Latin, Cyrillic, Greek and Vietnamese, falling back to system
  fonts for CJK, Arabic, Hebrew, Devanagari, Thai and others; tabular numbers for
  timestamps.
- Icons: Lucide. Components: shadcn/ui (Radix) and free (MIT) UI Stacks components.
