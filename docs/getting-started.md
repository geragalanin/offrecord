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

In a Google Meet call, click the Offrecord icon in the toolbar (or press
<kbd>⌥⇧R</kbd>), check the options and press **Start recording**. Chrome
requires that one click on the icon per tab; after it, the **Record** button
on the Meet page works too.

- Your microphone is recorded only while you are unmuted in Meet.
- Recording stops when you press Stop or leave the call.
- The recording appears in Offrecord, then gets transcribed and summarized
  automatically (you can turn that off in Settings).

## 6. Record a call in the Microsoft Teams app

No extension needed (macOS 14.2 or later). Keep Offrecord running; closing
its window keeps it in the menu bar.

0. Allow the permissions once, ahead of time: the setup asks for them, or go
   to **Settings → Calls → Permissions** (System Audio Recording, Microphone,
   and Screen Recording for video; restart Offrecord after Screen Recording).
   Declined one? The button there opens the right page of System Settings.
1. Start or join a call in the Teams app. A small window appears in the
   top-right corner: **Record this Teams call?** It stays until you answer
   it or the call ends.
2. Click **Record**. If you skipped step 0, the window first shows a short
   checklist of what to allow and why; each item opens the macOS dialog or
   the right page of System Settings, and **Start recording** unlocks once
   the needed ones are ticked. Without Screen Recording the call is recorded
   as audio. The same list suggests an API key for transcripts (optional:
   **Add key** opens Settings → API keys, **Later** skips it).
3. A small indicator shows the recording time; drag it anywhere. Recording
   stops when the call ends, or press **Stop** (also in the menu bar menu).

During a call the menu bar menu also offers **Record Teams Call**. Prefer a
less visible prompt? **Settings → Calls → Shrink the prompt after 20
seconds** turns an unanswered prompt into a small **Record** pill. **Not now** skips this call; **Don't ask for Teams** stops asking for Teams
calls. **Settings → Calls** turns detection on or off per app, shows the
permissions and opens the right System Settings pane if you declined one.

Offrecord can't see the mute button in Teams, so your microphone is recorded
for the whole call, even while you are muted. Turn off **Record my
microphone** in Settings → Calls to record only the others. Headphones give
the cleanest microphone track (with speakers, the others' voices echo into
your microphone).

Video shows only the call window, never the rest of your screen (about
0.5 GB per hour); turn it off in Settings → Calls to record audio only.

Zoom, Webex and Slack desktop apps are detected the same way.

## 7. Use your meetings in AI agents

See [mcp.md](mcp.md) to connect Claude Code, Claude Desktop, Cursor or Codex.
