# Getting started

## 1. Install the app

Download `Offrecord.dmg` from the releases page (or build it, see
[development.md](development.md)), open it and drag Offrecord to
Applications.

Builds are not notarized yet. The first time, right-click Offrecord in
Applications and choose **Open**, or run:

```bash
xattr -dr com.apple.quarantine /Applications/Offrecord.app
```

Offrecord needs ffmpeg for now: `brew install ffmpeg`.

## 2. Choose the library folder

On first launch Offrecord asks where to keep recordings (default
`~/Offrecord`). Every meeting becomes a folder:

```
~/Offrecord/2026/2026-12-08 14.30 Weekly product sync/
  video.mp4            the recording
  tracks/mic.opus      your microphone only
  tracks/remote.opus   everyone else
  transcript.md        who said what, with timestamps
  summary.md           AI notes and action items
  meeting.json         metadata
```

You can change the folder later in **Settings → General**: move your
recordings to the new folder, or start a new library there.

## 3. Add an API key

**Settings → API keys.** One key is enough:

| Key | Transcription | Notes |
| --- | --- | --- |
| xAI | yes (with speaker separation) | yes (Grok) |
| OpenAI | yes (with speaker separation) | yes (GPT) |
| Anthropic | no | yes (Claude) |
| Gemini, OpenRouter | no | yes |

With several keys, **Auto** uses the best provider for each step and falls
back to the next one if a provider fails (for example, out of balance).
You can also pick the provider and model yourself in **Settings →
Transcription** and **Settings → AI notes**. Local models (Ollama, LM
Studio) can write notes without any key.

## 4. Install the Chrome extension

1. Open `chrome://extensions` and turn on **Developer mode**.
2. Click **Load unpacked** and choose the extension folder (**Settings →
   Chrome extension → Show extension folder**).
3. Pin Offrecord from the puzzle icon, and allow the microphone on the setup
   page that opens.

Works in Chrome, Arc, Brave, Edge and other Chromium browsers.

## 5. Record a call

In a Google Meet or Microsoft Teams call in Chrome, click the Offrecord icon in
the toolbar (or press <kbd>⌥⇧R</kbd>), check the options and press **Start
recording**. Chrome requires that one click on the icon per tab; after it, the
**Record** button on the call page works too. Teams works on
teams.microsoft.com, teams.live.com and teams.cloud.microsoft; any other tab
can be recorded from the icon.

- Your microphone is recorded only while you are unmuted in Meet or Teams.
- Recording stops when you press Stop or leave the call.
- The recording appears in Offrecord, then gets transcribed and summarized
  automatically (you can turn that off in Settings).

## 6. Keep it running in the menu bar

Closing the window keeps Offrecord in the menu bar (no Dock icon), ready to
process the next recording. Use its menu to reopen the window, import files,
see usage and costs, or quit. **Open at login** is on by default.

## 7. Watch what you spend

**Usage and costs** in the sidebar shows what transcription and notes cost per
service, per meeting and per period. Prices are estimates from Offrecord's
price table; your provider's bill is the final word. Set a monthly budget to
pause automatic processing once it is reached.

## 8. Save disk space

Video takes most of the space. **Keep audio only** (in a meeting's **⋯**
menu) keeps the audio, transcript and notes and moves the video to the Trash.
**Settings → Storage** shows how much space the library uses and does the same
for every recording older than a chosen age, once or automatically.

## 9. Use your meetings in AI agents

See [mcp.md](mcp.md) to connect Claude Code, Claude Desktop, Cursor or Codex.
