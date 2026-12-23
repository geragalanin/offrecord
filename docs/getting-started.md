# Getting started

## 1. Install the app

Download Offrecord from the
[releases page](https://github.com/geragalanin/offrecord/releases) (or
build it, see [development.md](development.md#building-from-source)).

- **macOS** (13 or later): open `Offrecord_<version>_universal.dmg` and drag
  Offrecord onto the Applications folder next to it. Releases are signed and
  notarized by Apple, so macOS opens them without a warning. If you open
  Offrecord straight from the disk image, it offers to move itself to
  Applications, where it can update itself.
- **Windows** (10 or 11, x64): run `Offrecord_<version>_x64-setup.exe`. It
  installs into your user's folder, without administrator rights, and adds
  Offrecord to the Start menu. If Windows says it protected your PC (the
  installer is not code-signed yet), choose **More info → Run anyway**.
- **Linux** (x86_64; Ubuntu 22.04 or later, or another distribution with
  glibc 2.35 or newer): on Ubuntu or Debian, `sudo apt install
  ./Offrecord_<version>_amd64.deb`, which brings ffmpeg along. Elsewhere,
  make `Offrecord_<version>_amd64.AppImage` executable, keep it in a folder
  of your own (such as `~/Applications`, where it can update itself) and
  install ffmpeg with your package manager (not as a snap: a snap's ffmpeg
  can't read Offrecord's working folders). On GNOME the tray icon needs the
  AppIndicator extension (Ubuntu has it).

On macOS and Windows everything Offrecord needs comes with it, including
[FFmpeg](https://ffmpeg.org), the program it reads and writes audio and video
with. If you installed ffmpeg for an earlier version of Offrecord, it isn't
used anymore; remove it if nothing else needs it.

Offrecord keeps running in the menu bar (the tray on Windows and Linux)
when you close its window.

### Updates

Offrecord asks GitHub for a new version at launch and once a day and
downloads it in the background; the bottom of the sidebar shows the download
and then **Restart to update**. It installs the update by restarting at a
quiet moment: not during a call, while it records, imports or processes a
meeting, or while its window is open. To update right away, choose **Restart
to update** in the sidebar or in **Settings → About**, or **Restart to
Update** in the menu bar (tray) menu or, on macOS, the Offrecord menu.
**Check for updates** in Settings → About (and **Offrecord → Check for
Updates…** on macOS) checks now; while it checks and downloads, that menu item
says so. Switches there turn off automatic checks or automatic installs. Your
permissions, keys and settings stay as they are. A copy you build yourself
doesn't update itself.

Pre-releases (versions with a dash, such as 0.2.0-rc.1) are never offered as
an update: to try one, install it by hand from the releases page. From there
Offrecord updates itself to the next full release.

- On Windows the installer shows its progress for a few seconds and starts
  the new version.
- An AppImage replaces itself in place (keeping its file name), as long as
  you can write to its folder.
- The `.deb` is installed by the system, which asks for your password, so
  Offrecord never installs it by itself: choose **Restart to update** when it
  suits you.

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
  notes/               other kinds of notes, and earlier versions
  meeting.json         metadata
```

You can change the folder later in **Settings → General**: move your
recordings to the new folder, or start a new library there. Moving to another
disk copies everything first and deletes the originals at the end, so it needs
room for all of it and can take a while.

## 3. Add an API key

**Settings → API keys.** One xAI, OpenAI or OpenRouter key is enough for
both:

| Key | Transcription | Notes |
| --- | --- | --- |
| xAI | yes (with speaker separation) | yes (Grok) |
| OpenAI | yes (you and everyone else, see below) | yes (GPT) |
| Anthropic | no | yes (Claude) |
| OpenRouter | yes (ElevenLabs Scribe v2, with speaker separation) | yes |
| Gemini | no | yes |

OpenAI's transcription returns only text, so Offrecord finds who talks from
the recording: your lines are yours, and in a call with one other person the
rest are theirs (named when the call page or the video shows the name). With
several people on the call the video names those it clearly shows talking, and
the rest is "Others"; without video it is all "Others", and imported files get
times but no speakers. For separate speakers add an xAI or OpenRouter key.

With several keys, **Auto** uses the best provider for each step and falls
back to the next one if a provider fails (for example, out of balance). For
transcription the order is OpenRouter, xAI, OpenAI.
You can also pick the provider and model yourself in **Settings →
Transcription** and **Settings → AI notes** (Claude writes notes with Sonnet
unless you choose Opus there). Local models (Ollama, LM
Studio) can write notes without any key.

## 4. Install the Chrome extension

1. Open `chrome://extensions` and turn on **Developer mode**.
2. Drag the extension folder onto that page: **Settings → Chrome extension
   → Show in Finder** opens it inside the app. Or click **Load unpacked**,
   press <kbd>⌘⇧G</kbd>, paste
   `/Applications/Offrecord.app/Contents/Resources/extension` (the same
   settings page has a copy button), press Return and click **Select**; that
   window doesn't look inside apps on its own. On Windows and Linux click
   **Load unpacked** and choose the folder that **Settings → Chrome
   extension** shows (copy its path from there). Updates of the app update
   the extension too: it reloads itself when nothing records and no call page
   is open. Leave **Developer mode** on, or Chrome switches the extension off
   when it reloads.
3. Pin Offrecord from the puzzle icon, and allow the microphone on the setup
   page that opens: in Chrome's question choose **Allow while visiting the
   site**. The site is the extension itself, so that covers every call.

Works in Chrome, Arc, Brave, Edge, Chromium and Vivaldi (on Windows: Chrome,
Edge, Brave and Chromium; on Linux: Chrome, Chromium, Brave, Edge and Vivaldi).
Other Chromium browsers, such as Opera, can't connect to the app. Offrecord
connects the extension to the app when it starts, so start Offrecord once
before the first recording.

## 5. Record a call

In a Google Meet or Microsoft Teams call in Chrome:

- Press <kbd>⌥⇧R</kbd> (<kbd>Alt+Shift+R</kbd> on Windows and Linux) to start
  at once, with the service's video or audio choice and your last microphone
  and language options. Press it again to stop.
- Or click the Offrecord icon in the toolbar (behind the puzzle icon if you
  haven't pinned it), check the options and press **Start recording**.

Chrome lets Offrecord record a tab only after one of these. Until then the
**Record** button on the call page shows how to start; afterwards it starts a
recording in that tab at once, like the shortcut. While you record, the same
place shows the time and **Stop**, and **mic off** whenever your voice is not
being recorded.

Teams works on teams.microsoft.com, teams.live.com and teams.cloud.microsoft;
any other tab can be recorded with the icon or the shortcut.

- Your microphone is recorded only while you are unmuted in Meet or Teams. In
  any other tab it is recorded the whole time (clear **Include my
  microphone** to leave it out).
- Recording stops when you press Stop, leave the call or close the tab.
- The recording shows in Offrecord right away (**Recording**, then
  **Processing…** for a minute or two after a long call), then gets
  transcribed and summarized automatically (you can turn that off in
  Settings). You can open it at any time: its page fills in as the recording,
  the transcript and the notes get ready.
- For video recordings, Offrecord reads who is talking from a few frames of
  the video (the call app marks the speaker) and names the speakers, using
  your AI notes provider. This happens by itself before the notes are written,
  so the notes use the names. Names read this way have a small face icon; click
  one to rename it. Turn it off in Settings → General.
- For meetings recorded before, click **Name from video** in a meeting's
  Speakers block, or **Settings → General → Older video meetings → Name
  speakers…** for all of them. Reading runs in the background; when it is
  done, **Names to review** appears in the sidebar and on the meeting. The
  review shows each speaker now and after, with the frames the names were
  read from: untick what is wrong, correct a name, then **Apply** (and, if
  you like, have the notes written again with the new names). For a speaker the
  video doesn't settle, choose **Same person as…** or type a name if you know
  who it is. Nothing changes before you apply.
- When the video shows two people talking as one speaker, Offrecord splits
  them: each gets the lines where they are marked as talking. Lines it can't
  tell stay with the old speaker, and you can give them to somebody.
- Long recordings are transcribed in parts, and one person can show up as
  two speakers. Use **Merge** next to their name on the meeting page; when
  the video shows it is the same person, Offrecord merges them itself. Click
  **1 merged** next to a name to see who it includes; **Separate** undoes it.
- **Transcribe again** (the ⋯ menu on a meeting) starts the speakers over:
  merges and names read from the video go, and with **Name speakers from the
  video** on the names are read from the video again. Names you typed stay
  with the same people.
- If transcription failed and you don't need a transcript for that meeting,
  click **Don't transcribe** on its Transcript tab: the library stops showing
  the error. **Transcribe** there still works later.

Each service records video and audio unless you pick **Audio only** for it in
**Settings → Calls → Video or audio**: Google Meet, Zoom, Teams, Webex, Slack
and other Chrome tabs each have their own choice. The toolbar popup and the
prompt for desktop apps start with it; switching there changes only that call.

## 6. Record a call in the Zoom or Microsoft Teams app

No extension needed (macOS 14.2 or later; on Windows and Linux, join the
call in the browser and use the extension). Keep Offrecord running; closing
its window keeps it in the menu bar.

0. Allow the permissions once, ahead of time: setup walks you through them
   (System Audio Recording, Microphone, and Screen Recording for video, which
   needs a restart of Offrecord). Skipped or declined one? **Settings → Calls
   → Permissions** shows what is missing and opens the right page of System
   Settings.
1. Start or join a call in the Zoom or Teams app. A small window appears in
   the top-right corner: **Record this Zoom meeting?** (or **Teams call**).
   The two small buttons next to the title choose video and audio or audio
   only for this call. It stays until you answer it or the call ends. In Teams
   it may already appear on the join screen (Teams uses the microphone there);
   recording from there is fine. Zoom may show its own offer to take notes
   above it; Offrecord doesn't need that.
2. Click **Record**. If you skipped step 0, macOS asks for what is missing
   now (Screen Recording excepted: that call is recorded as audio). No API
   key yet? The recording is saved anyway, and the message at the end of the
   call links to Settings → API keys.
3. Nothing covers the call while it records: the Offrecord icon in the menu
   bar turns red and shows the recording time. Recording stops when the call
   ends, or choose **Stop Recording Zoom Call** in that menu. **Show
   Recording Controls** there brings up a small panel (time, microphone,
   video, **Stop**) until you close it. If your microphone or video can't be
   recorded, a short message says why.
4. After the call a short message says that the recording is saved. **Open**
   there shows its page, where the transcript and the notes appear when they
   are ready.

During a call the menu bar menu also offers **Record Zoom Call**. Prefer a
less visible prompt? **Settings → Calls → Shrink the prompt after 20
seconds** turns an unanswered prompt into a small **Record** pill. **Not
now** skips this call; **Don't ask for Zoom** stops asking for Zoom calls.
**Settings → Calls** turns detection on or off per app, shows the
permissions and opens the right System Settings pane if you declined one.

Offrecord records the microphone the call uses, also when it isn't the Mac's
default one. (If that is a virtual microphone, such as a noise remover, or one
only the call app can open, the Mac's default is recorded instead.) It can't
see the mute button in Zoom or Teams, so your microphone is recorded for the
whole call, even while you are muted. Turn off **Record my microphone** in
Settings → Calls to record only the others. Headphones give
the cleanest microphone track (with speakers, the others' voices echo into
your microphone).

Video shows only the call window, never the rest of your screen (about
0.5 GB per hour). While the call is minimized, the video keeps its last
picture. To record an app as audio only, pick **Audio only** for it
in **Settings → Calls → Video or audio**.

The Webex and Slack desktop apps are detected the same way.

## 7. Get the notes you need

The **Notes** tab of a meeting opens with the notes written last. The list at
the top has more kinds: general notes, key takeaways, action items, questions
and answers, and your own templates. It says which of them this meeting has.
Pick one that isn't written yet and click **Write notes**; a meeting can have
all of them, and you switch between them in the same list. **Settings → AI
notes → Default template** is the kind that new meetings get by themselves.

- **Ask in your own words.** Choose **Custom notes…** in the list and say what
  you need: a follow-up email, the risks you talked about, a summary for
  someone who wasn't there. It is for this meeting only. To use it for others
  too, tick **Save as a template** and give it a name, or do it later, above
  the notes, when they turned out well. **Change** there edits what you asked
  for and tries again. **Settings → Templates** has all your templates.
- **Try again without losing anything.** **Regenerate** writes the notes once
  more and keeps the earlier version. The arrows next to **Version 2 of 2** go
  back and forth.
- **Delete what you don't need.** **Delete** at the end of the notes removes
  the version you are looking at, after asking. It can't be undone, but the
  transcript stays, and you can write notes again.

Every time, notes are one more request to your AI notes provider. In the
meeting's folder `summary.md` has the main notes: the newest of the kind that
the meeting got first, or custom notes as long as there are no others. Other
kinds and earlier versions are in `notes/`.

## 8. Sort recordings with tags

Give a meeting tags for a client, a project or a kind of call: on its page,
click **Add tag** under the title, then pick a tag or type a new name and
press Enter. Click a tag's **×** to take it off. Tags don't care about case:
"acme" is the same tag as "Acme".

Every tag is listed in the sidebar with its number of recordings; click one
to see only those recordings and to search only in them. A tag's **⋯** menu
renames it (renaming onto another tag merges the two) or deletes it from
every recording; the recordings stay. Tags are saved in each meeting's
`meeting.json`, so they move with the library folder.

## 9. Keep it running in the menu bar

Closing the window keeps Offrecord in the menu bar (no Dock icon), or in the
tray on Windows and Linux, ready to process the next recording. A recording
made while Offrecord isn't running is saved when it starts again. Use its menu to reopen the window, import files,
see usage and costs, or quit. **Open at login** is on by default.

## 10. Import recordings made elsewhere

Press **Import** in the library, or drop audio and video files onto the
window. Offrecord copies them into the library and leaves the originals where
they are. MKV (from OBS), AVI and WMA become MP4 or M4A on the way, so that
they play in the app. Usually that takes seconds; a long AVI can take a few
minutes, and the window shows which file is being converted.

An import is dated by its file, which for a download is the day you downloaded
it. To set when it was really recorded, click the date under the title on its
page. Hover over the date to see both: when it was recorded and when it was
added.

## 11. Watch what you spend

**Usage and costs** in the sidebar shows what transcription and notes cost per
service, per meeting and per period. OpenRouter reports what each request cost,
and so does xAI for notes and names; the rest are estimates from Offrecord's
price table. Your provider's bill is the final word. Set a monthly budget to
pause automatic processing once it is reached.

## 12. Save disk space

A meeting's page shows how much space it takes, next to its length. Video takes
most of it. **Keep audio only** (in a meeting's **⋯** menu) keeps the audio,
transcript and notes and moves the video to the Trash.
**Settings → Storage** shows how much space the library uses and does the same
for every recording older than a chosen age, once or automatically. An
imported recording counts from the day you added it, so an old call you
import today keeps its video as long as one recorded today.

To delete a meeting, choose **Move to Trash** in the same menu: the whole
folder goes to the Trash, and you can restore it from there. A library on a
network drive often has no Trash, and on Windows a long video can be too big
for the Recycle Bin. Then Offrecord asks whether to delete the meeting
permanently, and nothing brings it back after that.

**Keep audio only** asks the same about a video that can't go to the Trash. If
you keep the video, or the app kept only the audio of many recordings at once,
it stays in the meeting's folder and goes on taking space. To delete it later,
choose **Delete video** in the meeting's **⋯** menu, or delete all such videos
under **Leftover videos** in **Settings → Storage**. Offrecord never deletes a
video permanently without asking you.

## 13. Use your meetings in AI agents

Open **Agents (MCP)** in the sidebar and click **Connect** next to your app.
Claude Desktop opens and asks to install the Offrecord extension; restart
ChatGPT, Codex or Cursor after connecting it. For Claude Code, copy the command
and run it in Terminal. For any other AI app, click **Copy prompt** next to
**Other apps** and paste it into the app's chat: its agent does the rest. More
in [mcp.md](mcp.md). Agents read your meetings and can add or remove tags for
you; they change nothing else.
