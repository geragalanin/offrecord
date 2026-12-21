<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/logo-dark.svg">
    <img src="docs/assets/logo-light.svg" height="72" alt="Offrecord">
  </picture>
</p>

<h3 align="center">Record your calls. Keep them on your own computer.</h3>

<p align="center">
  Offrecord records Google Meet, Zoom and Microsoft Teams calls and turns them into transcripts and notes.
  Recordings, transcripts and notes are files in a folder you choose.
  Free and open source: no account, no subscription, no bot joining your call.
  For transcripts and notes you bring your own AI key and pay only for what you use.
</p>

<p align="center">
  <a href="https://github.com/geragalanin/offrecord/releases/download/v0.1.0-rc.6/Offrecord_0.1.0-rc.6_universal.dmg"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/assets/download-macos-dark.svg"><img src="docs/assets/download-macos-light.svg" height="46" alt="Download for macOS"></picture></a>
  <a href="https://github.com/geragalanin/offrecord/releases/download/v0.1.0-rc.6/Offrecord_0.1.0-rc.6_x64-setup.exe"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/assets/download-windows-dark.svg"><img src="docs/assets/download-windows-light.svg" height="46" alt="Download for Windows"></picture></a>
  <a href="#linux"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/assets/download-linux-dark.svg"><img src="docs/assets/download-linux-light.svg" height="46" alt="Download for Linux"></picture></a>
</p>

<p align="center">
  <sub>Version 0.1.0-rc.6 · macOS 13+, Windows 10 and 11, Linux · <a href="#install"><b>How to install</b></a> · <a href="https://github.com/geragalanin/offrecord/releases">All versions</a></sub>
</p>

<p align="center">
  <a href="https://github.com/geragalanin/offrecord/releases"><img alt="Latest version" src="https://img.shields.io/github/v/release/geragalanin/offrecord?label=version&labelColor=27272a&color=52525b"></a>
  <a href="LICENSE"><img alt="MIT license" src="https://img.shields.io/badge/license-MIT-52525b?labelColor=27272a"></a>
  <img alt="Price: free" src="https://img.shields.io/badge/price-free-52525b?labelColor=27272a">
  <img alt="Telemetry: none" src="https://img.shields.io/badge/telemetry-none-52525b?labelColor=27272a">
  <a href="docs/mcp.md"><img alt="Works with AI agents through MCP" src="https://img.shields.io/badge/AI_agents-MCP-52525b?labelColor=27272a"></a>
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/screens/meeting-dark.webp">
    <img src="docs/assets/screens/meeting-light.webp" width="100%" alt="A recorded meeting in Offrecord: the video of the call, who spoke and when, and notes with key points, decisions and action items.">
  </picture>
</p>

<p align="center">
  <a href="#why-i-made-it">Why</a> ·
  <a href="#what-it-does">What it does</a> ·
  <a href="#works-with">Works with</a> ·
  <a href="#install">Install</a> ·
  <a href="#what-it-costs">What it costs</a> ·
  <a href="#your-data">Your data</a> ·
  <a href="#questions">Questions</a>
</p>

## Why I made it

I wanted recordings and notes of my calls, and the services that make them bothered me in two ways.

**My calls would live on somebody else's servers.** I couldn't tell where exactly, and I could lose access to them.

**I didn't want to pay a subscription for something fairly simple:** recording a call and having AI turn it into a transcript and notes.

So I made Offrecord for myself. It runs on my computer, saves ordinary video, audio and text files to my own folder, and talks to AI services directly with my own keys. There is no Offrecord server in between, so there is nothing to sign up for and nothing to lose access to. If you stop using Offrecord tomorrow, your recordings are still there and still open in any player.

It's free, and all of its code is here for anyone to read.

— [@geragalanin](https://x.com/geragalanin)

## What it does

### Records your calls, without a bot

Nobody extra joins the meeting. Offrecord is an app for your computer, and it comes with an extension for Chrome:

<table>
  <tr>
    <td width="50%" valign="top">
      <b>Calls in Chrome</b><br>
      Google Meet and Microsoft Teams. Click the Offrecord icon, or press a shortcut, and the call records.
    </td>
    <td width="50%" valign="top">
      <b>Calls in desktop apps</b> (macOS)<br>
      Zoom, Microsoft Teams and others. Offrecord notices the call and asks whether to record it.
    </td>
  </tr>
  <tr>
    <td align="center" valign="middle">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/assets/screens/popup-dark.webp">
        <img src="docs/assets/screens/popup-light.webp" width="300" alt="The Chrome extension's window: Record this Google Meet call, with video and audio or audio only, and a Start recording button.">
      </picture>
    </td>
    <td align="center" valign="middle">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/assets/screens/prompt-dark.webp">
        <img src="docs/assets/screens/prompt-light.webp" width="360" alt="A small window in the corner of the screen: Record this Zoom meeting? Record, or Not now.">
      </picture>
    </td>
  </tr>
</table>

Record video and audio, or audio only. The recording stops by itself when the call ends.

### Writes them down

- **A transcript that says who said what.** Offrecord reads the speakers' names from the call where it can, and you can correct any of them.
- **AI notes:** a summary, decisions and action items. Click a time in the notes to hear that moment. Choose from four kinds of notes, or write a template of your own.
- **Export** a transcript as Markdown, plain text or subtitles.

### Keeps them in order

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/screens/library-dark.webp">
    <img src="docs/assets/screens/library-light.webp" width="100%" alt="The library: a call that is recording now, recent meetings with their pictures and tags, and a list of tags on the left.">
  </picture>
</p>

- **Search** every title, note and transcript at once.
- **Tags** for clients, projects and kinds of calls.
- **Import** recordings you already have: drop audio or video files onto the window, and they get a transcript and notes too.
- **Free up space:** keep only the audio of old calls, by hand or automatically.

### Lets your AI assistant use them

Connect Claude, ChatGPT, Codex, Cursor or another AI app, most of them with one click, and ask about your calls where you already work:

> *What did we decide about the budget last week?*
>
> *Collect the action items from my last three meetings.*
>
> *What did Acme ask for in the calls tagged Acme?*

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/screens/agents-dark.webp">
    <img src="docs/assets/screens/agents-light.webp" width="100%" alt="The Agents page: Claude Desktop, Claude Code, ChatGPT and Codex are connected, Cursor has a Connect button.">
  </picture>
</p>

This works through MCP, a common way to give AI apps access to your data. The connection runs on your computer. Assistants can read your meetings and add or remove tags, and change nothing else. → [Connecting AI agents](docs/mcp.md)

## Works with

**Calls**

| Service | How it's recorded | macOS | Windows | Linux |
| --- | --- | :-: | :-: | :-: |
| Google Meet | in Chrome, with the extension | ✓ | ✓ | ✓ |
| Microsoft Teams | in Chrome, with the extension | ✓ | ✓ | ✓ |
| Microsoft Teams | in its app | ✓ | – | – |
| Zoom | in its app | ✓ | – | – |
| Webex, Slack huddles | in their apps; not tested on real calls yet | ✓ | – | – |
| Anything else in a Chrome tab | with the extension | ✓ | ✓ | ✓ |

Recording calls in apps needs macOS 14.2 or later. The extension also works in Arc, Brave, Edge, Vivaldi and Chromium ([which ones on which system](docs/getting-started.md#4-install-the-chrome-extension)).

**AI services**, with your own key

| | Transcripts | Notes |
| --- | :-: | :-: |
| xAI (Grok) | ✓ | ✓ |
| OpenRouter | ✓ | ✓ |
| OpenAI | ✓ (doesn't tell voices apart) | ✓ |
| Anthropic (Claude) | – | ✓ |
| Google Gemini | – | ✓ |
| Ollama, LM Studio (on your own computer) | – | ✓ |

One key from xAI, OpenRouter or OpenAI is enough for both.

## Install

You do this once. You need the app, a free helper program called ffmpeg that handles audio and video, and a key for an AI service.

### 1. Install the app

#### macOS

1. **[Download Offrecord for macOS](https://github.com/geragalanin/offrecord/releases/download/v0.1.0-rc.6/Offrecord_0.1.0-rc.6_universal.dmg)** (macOS 13 or later), open the file and drag Offrecord to Applications. It is signed and notarized by Apple.
2. Install ffmpeg: open the **Terminal** app, paste this line and press Return.

   ```bash
   brew install ffmpeg
   ```

   If it answers `command not found: brew`, install [Homebrew](https://brew.sh) first (one line to paste, on its front page). Then close Terminal, open it again and paste the line above once more.

   This works right away on Macs with Apple silicon (M1 or newer) and macOS 15 or later. With macOS 13 or 14, Homebrew builds ffmpeg on your Mac, which takes long and may fail.

   **On an Intel Mac** there is no easy way yet: Homebrew can't be installed there anymore. A version of Offrecord with ffmpeg inside is [planned](docs/ROADMAP.md) and will solve this. If you know your way around Terminal, put `ffmpeg` and `ffprobe` into `/usr/local/bin` yourself.

#### Windows

1. **[Download Offrecord for Windows](https://github.com/geragalanin/offrecord/releases/download/v0.1.0-rc.6/Offrecord_0.1.0-rc.6_x64-setup.exe)** (Windows 10 or 11, 64-bit Intel or AMD) and run it. The installer isn't code-signed yet, so Windows may say that it protected your PC: choose **More info → Run anyway**.
2. Install ffmpeg: open **Terminal** or **PowerShell**, paste this line and press Enter.

   ```powershell
   winget install Gyan.FFmpeg
   ```

#### Linux

- **Ubuntu, Debian and relatives:** [download the .deb](https://github.com/geragalanin/offrecord/releases/download/v0.1.0-rc.6/Offrecord_0.1.0-rc.6_amd64.deb) and install it. It brings ffmpeg along.

  ```bash
  sudo apt install ./Offrecord_0.1.0-rc.6_amd64.deb
  ```

- **Other distributions:** [download the AppImage](https://github.com/geragalanin/offrecord/releases/download/v0.1.0-rc.6/Offrecord_0.1.0-rc.6_amd64.AppImage), make it executable (`chmod +x`), and install ffmpeg with your package manager (not as a snap).

For 64-bit Intel and AMD computers with Ubuntu 22.04 or later, or another distribution as recent. → [More about Linux](docs/getting-started.md#1-install-the-app)

### 2. Open it and follow the setup

If you opened Offrecord before installing ffmpeg, choose **Quit Offrecord** from its icon in the menu bar (the tray on Windows and Linux) and open it again. Closing the window isn't enough.

Offrecord asks where to keep your recordings and for an AI key, and on a Mac for the permissions that recording needs.

**Which key?** If you have none, take [xAI](https://console.x.ai/team/default/api-keys) or [OpenRouter](https://openrouter.ai/settings/keys): either one makes both transcripts and notes and tells voices apart. Sign up there, add a few dollars, create a key and paste it into Offrecord. You can also skip this: calls are still recorded, and you can have them written down later.

### 3. Add the Chrome extension

For calls in Chrome. If you only use the Zoom or Teams app on a Mac, skip this step.

The extension is already inside the app. **Settings → Chrome extension** in Offrecord shows what to click: turn on **Developer mode** on Chrome's extensions page, drag the extension folder there, pin its icon, and allow the microphone on the page that opens, or your own voice won't be recorded. (It isn't in the Chrome Web Store yet, which is why this takes a few clicks.)

### 4. Record your first call

- **In Chrome:** join the call, click the Offrecord icon and press **Start recording**. Or press <kbd>⌥⇧R</kbd> on a Mac, <kbd>Alt+Shift+R</kbd> elsewhere.
- **In the Zoom or Teams app on a Mac:** join the call and press **Record** when Offrecord asks.

When the call ends, it appears in the library, and the transcript and notes follow by themselves. Offrecord stays in the menu bar (the tray on Windows and Linux), ready for the next call.

→ [The full guide](docs/getting-started.md): names of speakers, tags, imports, storage and the rest.

## What it costs

**Offrecord is free.** You pay only the AI service, directly, for what you use: an hour of a call costs about **$0.10 to $0.30** to transcribe, and notes with the speakers' names add roughly 5 to 25 cents. (Prices of December 2026.) Without a key, recording costs nothing at all.

The app keeps count for you and can pause at a monthly limit you set:

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/screens/usage-dark.webp">
    <img src="docs/assets/screens/usage-light.webp" width="100%" alt="Usage and costs: $2.35 spent on 16 meetings in 30 days, a monthly budget of $5, and spending per day.">
  </picture>
</p>

## Your data

**On your computer:** recordings, transcripts, notes and tags, as ordinary files that open without Offrecord. Each call is a folder:

```
Offrecord/2026/2026-12-08 14.30 Weekly product sync/
  video.mp4        the recording
  transcript.md    who said what, and when
  summary.md       notes and action items
```

Your AI keys are kept in your system's keychain. Offrecord has no servers, no accounts and no telemetry: I don't see who uses it, let alone your calls.

**What leaves it:** to write a call down, Offrecord sends its sound to an AI service, then the transcript for the notes and, for video calls, up to 60 still frames of the video to read the speakers' names. The frames show what the video shows: faces, and a shared screen if there was one. All of it goes only to services you added a key for (OpenRouter passes it on to the company that runs the model); if one fails, Offrecord tries the next. Each service's own privacy policy applies. You can choose the services yourself, and turn off each of these steps and the switch to another service. An AI assistant you connect sends what it reads to its own service. The app also asks GitHub whether a new version is out, which you can turn off too.

→ [Everything about privacy](docs/PRIVACY.md)

> [!IMPORTANT]
> Other people on the call don't see that Offrecord is recording. In many places the law requires everyone's consent, so tell them and ask.

## Questions

<details>
<summary><b>Is it really free? What's the catch?</b></summary>
<br>

There isn't one. It's a personal project under the MIT license: use it, read it, change it. Offrecord has no servers to pay for, and the AI is paid by you, directly to the service, for what you use.

</details>

<details>
<summary><b>Can I use it without sending anything to an AI service?</b></summary>
<br>

Yes, if you only want the recordings. Don't add a key, or turn off automatic transcription in Settings, and Offrecord simply records and keeps your calls.

A transcript always needs an AI service for now, which gets the sound of the call; making transcripts on your own computer is [planned](docs/ROADMAP.md). The notes can already be written on your computer, with Ollama or LM Studio. Then also turn off **Use another provider if this one fails** in Settings → AI notes, or the transcript and the frames of the video may still go to a service you have a key for.

</details>

<details>
<summary><b>What happens to my recordings if I delete Offrecord?</b></summary>
<br>

They stay where they are: in your folder, as normal video, audio and text files. You can copy them, back them up or open them in any other app.

</details>

<details>
<summary><b>How do updates work?</b></summary>
<br>

New versions come out often. Offrecord finds them on GitHub, downloads them in the background and installs them when it isn't busy: never during a call or a recording. With the .deb package it waits for you to choose **Restart to update** and enter your password. **Settings → About** checks right away and lets you turn automatic updates off.

To hear about new versions, choose **Watch → Custom → Releases** at the top of this page.

</details>

<details>
<summary><b>Does it work on Windows and Linux as well as on a Mac?</b></summary>
<br>

Recording in Chrome, transcripts, notes, search and AI assistants work on all three. Recording calls in desktop apps, such as Zoom, works only on a Mac so far; on Windows and Linux, join the call in the browser.

</details>

<details>
<summary><b>Something doesn't work, or I have an idea</b></summary>
<br>

[Open an issue](https://github.com/geragalanin/offrecord/issues) and tell what happened or what you miss. Please leave out anything private from your calls: issues are public.

</details>

## What's next

Offrecord is young and changes quickly: see [what's new](https://github.com/geragalanin/offrecord/releases) in each version and [what's planned](docs/ROADMAP.md), such as an extension in the Chrome Web Store, transcripts made on your own computer and recording of desktop apps on Windows and Linux.

## Say thanks

If Offrecord is useful to you, the best thank-you is a ⭐ **star** at the top of this page (it helps other people find it) and a follow on X: **[@geragalanin](https://x.com/geragalanin)**.

## For developers

A [Tauri](https://tauri.app) app (Rust and React), a Chrome extension and a few Rust crates. You need Rust, [Bun](https://bun.sh) and ffmpeg:

```bash
bun install
bun run dev              # the desktop app
bun run dev:extension    # the extension, in watch mode
```

| Read | About |
| --- | --- |
| [Development](docs/development.md) | setup, building from source, tests and releases |
| [Architecture](docs/ARCHITECTURE.md) | how it works and why, and what is in each folder |
| [MCP server](docs/mcp.md) | tools for AI agents, and connecting them by hand |
| [Contributing](CONTRIBUTING.md) | checks to run and design rules |

Contributions are welcome. License: [MIT](LICENSE).
