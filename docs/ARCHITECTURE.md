# Architecture

Offrecord is a local-first meeting recorder. Everything it produces is a plain
file in a folder the user chooses; the app never uploads anything except audio
sent to the speech-to-text provider, and the transcript sent to the language
model provider, using the user's own API keys.

## Components

| Component | Tech | Responsibility |
| --- | --- | --- |
| Desktop app (`apps/desktop`) | Tauri v2, Rust + React 19 | Library UI, settings, onboarding, finalization and processing pipeline, installs helper binaries |
| Extension (`apps/extension`) | Chrome MV3, WXT, TypeScript | Record button on Meet and Teams pages, tab + microphone capture, participant lists, streams chunks to the host |
| Native host (`crates/offrecord-host`) | Rust | Spawned by Chrome via native messaging; writes chunks to the staging folder with acknowledgements |
| Capture (`crates/offrecord-capture`) | Rust, Core Audio and ScreenCaptureKit (macOS) | Notices calls in desktop apps (Zoom, Teams, Webex, Slack) and records them into the same staging format |
| Core (`crates/offrecord-core`) | Rust | Paths, config, `meeting.json`, staging (`SessionWriter`), finalization, library scan/import, SQLite index, tags, ffmpeg, extension protocol, native host registration, keychain, providers, attribution, templates, usage, storage |
| Trash (`crates/offrecord-trash`) | Rust, `NSFileManager`, GIO, the Windows Shell | Moves meetings and videos to the system Trash, and says when a disk has none |
| MCP server (`crates/offrecord-mcp`) | Rust, `rmcp` | Stdio MCP server over the index and library files: reads meetings, changes nothing but tags |
| CLI (`crates/offrecord-cli`) | Rust | Developer entry point to run the pipeline without the UI |
| Protocol (`packages/protocol`) | TypeScript | Versioned extension ↔ host messages (mirrored by Rust types in core) |

No Node.js runtime ships with the app: provider APIs are plain HTTPS + JSON and
are called from Rust with `reqwest`. API keys never reach the webview.

## Locations

Resolved by `offrecord_core::paths` (not Tauri's resolver) so every binary agrees.
`OFFRECORD_HOME` overrides the root for tests and development.

```
<app data>/                    macOS: ~/Library/Application Support/Offrecord
                               Windows: %APPDATA%\Offrecord
                               Linux: ~/.local/share/offrecord
  config.json                  library path, provider/model choices, theme, budget (no secrets)
  usage.jsonl                  one line per billed AI request (see "Usage and costs")
  index.db                     SQLite index (WAL, FTS5) — rebuildable cache
  queue.json                   jobs that wait or run, for the next launch
  staging/<id>/                recordings in progress, written by offrecord-host (Chrome)
                               or the app's call recorder (desktop calls)
  staging/.finalized/<id>      sessions moved into the library in the last day
                               ("completed" or "interrupted"), so a reconnect
                               doesn't start them again empty
  bin/                         stable copies of offrecord-host and offrecord-mcp
  Offrecord.mcpb               the Claude extension, written when Connect opens it
  mcp-clients/                 which AI apps started offrecord-mcp, and when
  NativeMessagingHosts/        Windows: the host manifest the registry points at
  extension/                   Linux AppImage: a stable copy of the extension
  templates/                   your note templates (the same id replaces a built-in)
  cache/waveforms/             player loudness overviews (rebuildable)
  cache/names-review/<id>/     frames a review of speaker names shows, until
                               it is applied or the video is removed
  logs/
```

**Registering the native host.** At every launch the app copies
`offrecord-host` and `offrecord-mcp` from next to itself into `bin/`, so
browser and agent configurations keep working when the app moves or
updates; an unchanged binary is left alone, since Chrome keeps the host
running while the extension is connected. Windows can't replace a running
executable but can rename it, so there the old copy is moved aside and
deleted at a later launch. Chrome finds native hosts through a manifest in
each browser's `NativeMessagingHosts` folder on macOS and Linux, and on
Windows through the registry: the default value of
`HKEY_CURRENT_USER\Software\<browser>\NativeMessagingHosts\<host name>` is
the manifest's path. Edge and Brave read only their own keys, so Chrome,
Edge, Brave and Chromium each get one, whether or not the browser is
installed yet (a browser installed later finds the host too). An AppImage is
mounted at a new temporary path at every launch, so it shows Chrome a copy
of the bundled extension in `extension/` instead of the one inside it.

API keys live in the OS keychain (macOS Keychain, Windows Credential Manager,
Secret Service on Linux). On macOS, reading a key's secret asks for the
keychain password whenever the app's code signature is not one the item
trusts: every build of an ad-hoc signed app counts as a new app. So
`secrets::has_api_key` answers "is there a key?" from the item's attributes,
which never asks, and a key is read only when a request needs it, then kept
in memory for the rest of the process. A build signed with a certificate
keeps the same identity across builds and updates, so "Always Allow" sticks.

## Library

The user picks the library folder during onboarding and can change it later in
Settings (move recordings, start a new empty library, or adopt an existing one).
Files are the source of truth; `index.db` can always be rebuilt from them.

```
<library>/
  .offrecord-incoming/<id>/ meeting folders being assembled, moved into place
                            with one rename
  2026/
    2026-12-08 14.30 Weekly product sync/
      meeting.json          metadata, source (recorded|imported), stage statuses,
                            tags
      .meeting.lock         empty, locked while meeting.json is changed
      video.mp4             or video.webm if it can't be made H.264, audio.m4a,
                            or the original imported file (audio.m4a, or
                            <name>.m4a for an import, after "Keep audio only")
      thumbnail.jpg         video meetings: a frame at 10 % (at most 20 s in)
      tracks/mic.opus       recorded meetings, when the microphone was recorded
      tracks/remote.opus    recorded meetings: the meeting tab or the call app
                            (both .m4a when ffmpeg has no libopus)
      timeline.jsonl        start (mode, MIME type, microphone), mute changes, a
                            clock sample every 10 s, recorder restarts, stop;
                            desktop calls also log microphone changes
      speaker-hints.jsonl   participants from the Meet or Teams page, and how
                            many people Meet counted (no file for desktop
                            calls or other tabs)
      raw/stt-<provider>.json
      raw/names-video.json  the frames' moments and what the model read in each
      transcript.json       canonical transcript (segments, speakers, words)
      transcript.md         human-readable transcript
      notes.json            the notes as JSON, by whom they were written and
                            from what
      summary.md            AI notes
      notes/                other kinds of notes and earlier versions, an .md
                            and a .json each (see "Notes")
```

Rules:

- A folder is named once, when the recording is finalized or imported. Renaming
  a meeting or changing its date changes `meeting.json` and the heading of
  `transcript.md`, never the folder name: the player, a job or an agent may
  have its files open, and a sync tool would see one folder deleted and
  another created. Folder names use the local time of the start.
- Times in `meeting.json`, `staging/<id>/` and `usage.jsonl` are RFC 3339 in
  UTC with `Z`, with a fraction of 3, 6 or 9 digits when there is one
  (`offrecord_core::time`, on jiff). That is how chrono wrote them before
  Offrecord moved to jiff, so an older version reads what a newer one writes
  and one file never mixes two forms. Any RFC 3339 time is read, `+00:00` and
  other offsets too; a year chrono could write and jiff can't hold (it keeps
  -9999 to 9999) becomes the nearest time it can, so the meeting stays in the
  library. Nothing compares these strings as text, where `…:52Z`
  would sort after `…:52.754Z`: `index.db` keeps starts in milliseconds, and
  the UI and the code compare parsed times.
- Recorders (the host, the app's call recorder) write only `session.json`,
  `progress.json` and data files in `staging/<id>/`, under the session lock.
  `meeting.json` is created when the recording is finalized and from then on is
  written only by the app (or the CLI), and by the MCP server for tags, always
  via write-to-temp + rename (a temp file per write, so two threads saving one
  file never share one). The temp file is synced to the disk before the
  rename (`fsutil::sync_all`), because the rename may otherwise get there
  first and leave a cut-off file in place of a good one.
  - On a Mac the standard library syncs with `F_FULLFSYNC`, which also empties
    the drive's own cache. A network disk may not know that request (WebDAV
    answers `ENOTTY`, SMB is known to answer `ENOTSUP`), and nothing could be
    saved there. Then a plain `fsync` is made instead, as SQLite and Go do.
    The refusal isn't just ignored: WebDAV uploads the file at the `fsync`, and
    that reports a failed upload, once. Other errors fail the write without a
    second try, which might report success.
  - A file that is closed without an `fsync` (by `fs::copy`, by ffmpeg) is
    uploaded then, and closing it reports success even if the server refused
    it. A new file is empty then, and only its size says so: for a minute or
    two macOS goes on reading the whole file from its own copy, so ffprobe
    finds nothing wrong. A file that was there before stays as it was, so it is
    deleted before it is written again. That is why the size is checked before what a file was made
    from is deleted or replaced: a staged recording, a file imported with
    `--move`, a video of which only the audio is kept, a library that moved
    (`fsutil::check_saved`, `copy_whole`).
  - ffmpeg takes a file it can't read on for the end of the recording and
    reports success, so the joined parts and the finished recording also have
    to be as long as what they were made from.
  - Joining goes by the order of the tracks, and Chrome's MP4 has the one first
    whose data came first, which differs from segment to segment. So every
    segment is first written with the picture before the sound; otherwise the
    sound was lost from the second segment on.
- Every change to an existing `meeting.json` goes through `Meeting::update`,
  which loads the file, applies the change and saves it while the other
  writers of that meeting wait. Otherwise an agent adding a tag while the user
  renames the meeting could save its older copy over the new title.
  - Threads of one process queue for the folder first; then an advisory lock
    on `.meeting.lock` (the standard library's `File::try_lock`, as for
    staging sessions) keeps other processes out. `meeting.json` itself can't
    be the lock: every save replaces it. The lock file stays empty and is
    never deleted, so sync tools copy it once, and the library watcher
    doesn't look at it.
  - A job whose meeting's folder was renamed meanwhile finds it by the id in
    `meeting.json` and saves there (`Meeting::whereabouts`). If it was deleted,
    nothing is saved but what the job cost: the folder would come back with one
    file in it.
  - The lock is held for one load and save, never during a provider request or
    an ffmpeg run. Jobs do the slow part first and then apply the result to
    the meeting as it is by then. Changes to speakers (merging, separating,
    applying a review, naming from the video) also read and save
    `transcript.json` in the turn, and naming copies the review's frames
    there: both take milliseconds, and keep the two files from disagreeing.
  - Where the folder can't be locked (some network drives) or another process
    holds the lock for over 5 seconds, the change is saved without it and the
    log says so: a rare lost edit is better than a library that can't be
    edited or a window that hangs. For the next minute, changes of that
    meeting wait for the lock only 200 ms. Not zero: a child process that is
    starting (the app runs ffmpeg) gets a copy of every open file, the lock
    file included, and keeps it until it runs its program, so a lock released
    a moment ago can look held for a few milliseconds. A lock also doesn't reach another
    computer through a synced folder; there the sync tool decides which copy
    wins.
  - On a WebDAV disk macOS gives the same lock to two processes at once, so
    there too an edit can be lost, without a line in the log, when an agent
    adds a tag in the moment the app saves the same meeting.
- Processing state lives in `meeting.json`, so it survives an index rebuild.
  The jobs that wait or run are in `queue.json` in the app's own folder
  (`unfinished.rs`), and the next launch goes on with them, such as with the
  rest of a pile of imports, or as soon as the library's disk is there. Not in
  `meeting.json`: another computer with the same synced library would do, and
  pay for, the same work. For the same reason a stage that is running without
  being on the list is left alone for six hours. A stage that was
  running each time the app ended without quitting, three times in a row, fails
  instead: it may be what makes the app crash, and each try pays for its
  requests again. A transcript or notes that wait reset their stage, so when
  it is done at the next launch, for the same kind of notes, the app ended
  between the result and the list: they aren't made, and paid for, twice. Nor
  are notes that are in the folder while `meeting.json` still says they are
  being written, because the end of the job couldn't be saved. (Names from the
  video leave their stage alone while they wait: it says whether they were ever
  read.)
- Importing copies (or moves) the file as it is, with two exceptions. If
  either fails, the file is imported as it was; only a full disk fails the
  import. Files are imported one after another (`imports.rs` in the app);
  more can be added meanwhile, and the sidebar counts them along.
  - MKV, AVI and WMA become MP4 or M4A (`convert.rs`), because the app's
    player can't open them. Streams that MP4 can hold are copied: H.264 (and
    HEVC on a Mac) and AAC, so an hour of MKV from OBS takes seconds and loses
    nothing. Anything else is encoded again as H.264 and AAC, at most 4096
    pixels on a side (a Mac's encoder takes no more) and 60 pictures a second.
    That takes minutes for a long video; the sidebar shows the file being
    converted (`import-progress`). The file is copied into the library first
    and converted from there, because ffmpeg takes a disk that was pulled out
    for the end of the recording. Two things can be copied without an error
    and still play wrong, so they are looked for and encoded again: a picture
    that changes its size midway (a browser recording of a window that was
    resized), because MP4 has room for one size, and a pause in the sound
    without packets, because Apple's player skips it and the sound runs ahead
    of the picture. When the file is moved rather than copied (the CLI's
    `--move`), the original goes into the meeting folder too, because there is
    no other copy of it.
  - WebM stays WebM, but gets its audio repaired: browser recordings stamp
    audio packets a few milliseconds off, which the app's webview can play
    with crackles although Chrome does not. The import re-encodes that audio
    (Opus, 128 kbit/s) with even timestamps, keeps real pauses as silence so
    it stays in sync, and copies the video untouched.
- A file's length is measured from its packets where the file doesn't tell it
  (`Ffmpeg::probe`): MP3, raw AAC and AMR, for which ffprobe guesses from the
  bitrate of the beginning without saying so (it was 6 minutes for an MP3 of
  10), and recordings whose writer never came back to fill it in. What is sent
  for transcription is cut by the length, so a wrong one loses the end.
- An import is dated by when its file was last written to, minus its length.
  Recorders (OBS, Zoom, a voice recorder) create the file when the call starts
  and write to it until it ends, so that is when the call started. A file that
  was downloaded, exported or converted since carries that day instead, so
  the date of an import can be changed on its page (`Meeting::set_started_at`,
  which marks `started_at_is_custom`); the end moves along, so the length
  stays. A date is refused when the recording would end after it was added,
  which catches a slip such as this year for last year. When the file was added stays in `import.imported_at`: hovering over
  the date shows both, and the MCP server returns both (`imported_at`). A
  recording made by Offrecord keeps the time its recorder took, and its date
  can't be changed.
- An import cut off midway (the app quit while it converted a video) leaves
  its folder in `.offrecord-incoming`. The app deletes it when nothing in it
  has changed for an hour (`import::clean_up`, after launch and a few times a
  day), but only if the original was copied (`copy-<id>`): a folder that a
  file was moved into may hold the only copy of it.
- Moving the library (`offrecord_core::relocate`) never leaves a recording in
  neither place. On the same volume each meeting folder is renamed, and renamed
  back if one fails. To another volume everything is copied first, then the app
  switches to the new folder, and only then are the originals deleted: a full
  disk, a pulled cable or a quit before that leaves the old library whole and
  in use. Copies wait in `.offrecord-incoming/library-copy` until all of them
  are there, so a half-copied meeting is never taken for a moved one. Only what
  was copied is deleted, never a whole year folder, because something may have
  been added to it meanwhile, and a meeting that changed after its copy stays
  (Settings says so).
  - The new folder can be the old one by another path, such as a network drive
    mounted twice, where copying and deleting would delete everything. A marker
    file made in one, whose name is then taken in the other, tells. And a copy never takes the
    place of something that is there, it gets a number, so even unnoticed
    nothing would be lost.
  - Meanwhile no job, import or "keep audio only" run works in the library
    (`AppState::library_use`): each holds it for reading, changing the folder
    for writing. The folder can't be changed while one runs, since it would put
    its result into the old folder, and one that comes during the move, such as
    a call to be saved, waits and then uses the new folder. An update doesn't
    restart the app then either, and the dialog stays open, so that no meeting
    is edited in the app after it was copied.
  - What moves: everything in the year folders, and from folders of the user's
    own only the meetings. A library can be a folder such as Documents, which
    has other things in it.
- The app rebuilds the index at launch (a damaged one is deleted and starts
  over) and then checks the library folder every 5 seconds (`spawn_library_watcher` in `jobs.rs`). Meeting folders
  that appeared, changed (`meeting.json`, `transcript.json`, `summary.md`, the
  folder `notes/` or a file in it has another modification time, also an older
  one: a sync tool may bring the transcript after `meeting.json`), were renamed
  or were deleted outside the app (the CLI, Finder, a synced folder) are
  re-indexed or dropped, and the UI gets `library-changed`. Polling instead of file system events: it works
  the same on every platform and on network or synced folders, and a stat
  per file every few seconds costs little.

## Tags

Tags group meetings by what the user cares about (a client, a project, a kind
of call). A meeting's tags are stored in its `meeting.json` (`"tags":
["Acme", "Hiring"]`, left out when empty), like its title: files are the
source of truth, so tags survive an index rebuild, move with the library and
arrive with a synced folder.

- **No list of tags apart from the meetings.** A tag exists while a meeting
  has it; creating one is typing a new name in a meeting's tag picker. A
  separate tags file would have to be kept in step with every `meeting.json`
  (and with copies a sync tool makes), and would hold nothing else: tags
  have no colors, to keep the neutral palette.
- **One tag, any case.** `Sales` and `sales` are one tag
  (`offrecord_core::tags::key`, Unicode lowercasing: SQLite's `NOCASE` folds
  only ASCII and would split Cyrillic tags). Adding a tag the library already
  has takes the library's spelling; renaming writes the new spelling into
  every meeting that has either name, so renaming onto an existing tag merges
  the two. Typed names are cleaned up (spaces folded, a leading `#` dropped,
  at most 40 characters).
- **Where.** A meeting's tags show under its title, in the line with the date,
  with a picker to find, create, add and remove them; those that don't fit go
  on to the next line. A row of their own would take room from the player and
  the notes; next to the title they would move with its length. Cards show the
  first three. The sidebar lists every tag with its count; a tag's page is the
  library filtered to it, with **Rename tag** and **Delete tag**, and its
  search looks only in those meetings.
- **Index.** `meeting_tags` (meeting, tag, key) is filled from `meeting.json`
  when a meeting is indexed and filters `list_meetings`, `search` and the MCP
  tools by key. Renaming or deleting a tag rewrites the `meeting.json` of each
  meeting the index lists for it, then re-indexes them. Like every change to a
  meeting it goes through `Meeting::update` ([Library](#library)), so a job, an
  agent or another edit at the same moment doesn't undo it.

## Recording flow (calls in Chrome)

Call pages are read by small adapters in `apps/extension/lib/platforms/`
(Google Meet, Microsoft Teams on teams.microsoft.com, teams.live.com and
teams.cloud.microsoft). Each reports whether a call is active, the mute state,
the title and participants, and returns `null` when unsure. Any other tab can be
recorded from the toolbar popup; it has no mute button to follow, so the
microphone is recorded the whole time and the popup says so.

1. A recording starts from the toolbar popup, with a keyboard shortcut or with
   the **Record** button that the content script adds to the call page (see
   [Starting a recording](#starting-a-recording)). The popup is the one place
   with options: video+audio or audio only (preset per service, see
   [Video or audio per service](#video-or-audio-per-service)), microphone and
   language.
2. An offscreen document builds one audio graph: tab audio goes back to the
   speakers and to the right channel; the microphone goes through a mute gate
   (silent while the user is muted in the call, or while the mute state is
   unknown) to the left channel. One
   `MediaRecorder` records the tab video plus this stereo audio, in 1-second
   chunks. When it fails, or a chunk can't be read, a new one goes on in a new
   segment, because a file can't be read past a gap. When that fails too, the
   recording stops and says so.
3. Chunks go from the offscreen document through a relay in the service
   worker, over native messaging, to `offrecord-host`. The versioned protocol
   has `hello`/`ready` and `status`, then the sequenced `start`, `chunk`,
   `timeline`, `hint` and `stop`, each answered by `ack` or `error`. The host
   appends chunks to segment files in `staging/<id>/` and commits them to
   `progress.json` before acknowledging; on reconnect it truncates to the last
   commit and reports the next `seq` it expects. A dropped connection releases
   the session lock. An unfinished session that stays silent for 30 s counts
   as interrupted and is finalized with what was saved
   (`recording.interrupted`); the extension can reconnect within that time.
   A `hello` for a session the app already moved into the library gets
   `already_saved` instead of a new, empty session: the app leaves a mark in
   `staging/.finalized/` before it removes the folder, since the folder alone
   can't tell a finalized session from a new one. Not fatal when the session
   ended with a stop (its ack was lost on the way), so the extension finishes
   as saved; fatal when it was saved as interrupted, since later data has
   nowhere to go. While the app finalizes the session and holds its lock,
   `hello` gets `session_busy`, which the extension retries with backoff for
   as long as it lasts. Any other non-fatal error that answers a `hello` (no
   access to the staging folder, a damaged session) is retried, and the fifth
   one without a ready connection in between (about 10 to 20 s, longer while
   the app holds the session) stops the recording: the host won't do better
   later. All text the user sees comes from the extension (`lib/errors.ts`):
   a plain cause for each fatal host error code (`io`, `low_disk_space`,
   `protocol_mismatch`, `already_saved`, a general one for the rest) or for
   a queue the app stopped taking, then
   what was saved: everything up to then, part of it, or nothing (no media
   chunk was acknowledged), then what to do. The host's own text, often a
   file system or parser error, goes to the extension's console. A fatal
   error is reported once, and one in answer to `hello` stops the recording
   at once.
4. On stop the host marks the session complete and wakes the app (macOS; on
   Windows and Linux the app, which starts at login, notices it within
   seconds, or at its next launch). The app joins
   segments, remuxes to MP4 with `faststart`, splits the stereo audio into
   `mic.opus` and `remote.opus`, writes a mono mix for playback, creates a
   thumbnail and moves the folder into the library. The host releases the
   session lock as soon as the stop is committed, not when it exits: it still
   wakes the app and waits for the extension to hang up, and the app
   finalizes a completed session at once. Finalizing still waits up to 200 ms
   for the lock, because a lock freed a moment ago can look held (a child
   process that is starting keeps the open lock file until it starts its
   program, and checks of a session's state take the lock briefly).
   - Pauses of 0.3 s and more without packets are filled with silence in all
     three sound files. Apple's player skips them, and the sound would run
     ahead of the picture. Not shorter ones: the same filter drops sound whose
     times go back, after a few packets that came late.
   - A session without any media (the tab was closed while the recording was
     starting) is deleted: trying again can't help. It leaves a mark too, so
     that a recorder which comes back after a long break at the very beginning
     stops and says that nothing was saved (`no_session`, fatal), instead of
     sending the rest of a session that nobody knows.
   - A session that is in the library is never saved again, also when its
     folder could not be deleted: the mark in `.finalized/` stays as long as
     the folder does.
5. The pipeline then transcribes, attributes speakers, summarizes and indexes.

Recording stops on **Stop**, when a Meet or Teams page shows that the call
ended, when the tab closes or the capture ends, or on a fatal error from the
host. It also stops when the tab leaves the call page: Chrome goes on capturing
whatever opens there, and nobody would report the mute button any more. A page
that goes away can't be relied on to say so. So whenever the recorded tab
changes or loads something, the service worker asks its call page for an
answer. Without one the microphone is silent at once, and after a second
silence the recording ends. Only before the call it waits until the next page
has loaded, which may be the one that leads into it (a reload on the join
screen, Teams' "Continue on this browser"). The extension doesn't start without a library folder or with less than
1 GB free, and the host stops a recording when less than 500 MB is left.

### Starting a recording

Chrome lets an extension capture a tab only after the user clicks its icon or
presses its shortcut there; that then holds until the tab is closed or leaves
the site. A popup that the extension opens itself (`action.openPopup`) doesn't
count: **Start recording** in it is refused just the same (checked in Chrome
158, December 2026). The call page once had a popover with all the options,
whose Start ran into that refusal and opened the popup with the same options:
people chose twice and still could not record. Now:

- **Record** on the page has no options. It asks Chrome for the tab. If the
  user has clicked the icon there before, the recording starts at once, as
  with the shortcut: with the last microphone and language, and video or audio
  as set for the service.
- If Chrome refuses, a card above the button says what to do: press the
  shortcut (the one Chrome has now, if any) or click the icon, with a picture
  of where it is, in the toolbar or behind the puzzle icon
  (`action.getUserSettings`). The card closes when the popup opens, a recording
  starts or the user clicks elsewhere.
- The popup saves the microphone and language as soon as they are changed,
  because the other two ways use them without asking. Once a recording runs on
  a call page it closes: the page shows the recording. On any other page it
  stays, the only place with the time and Stop.
- An error is shown once: in the popup while that is open, otherwise on the
  call page it is about, or in the popup when it is opened next.
- One start at a time. A second click or key press in the second or two that a
  start takes is refused: its failure would close the recorder the first one
  needs. What the call page reports in that time (it reports only changes) is
  read again once the recorder runs, so that a mute is never missed.

The popup also asks the call page whether it is there. A loaded page that was
open before the extension was installed or updated doesn't answer, and neither
its mute button nor the end of the call can be read, so the popup says to
reload it first.

### Updating the extension

The extension ships inside the app, so an update of the app replaces its files,
but Chrome reads a folder loaded with **Load unpacked** only when it starts.
The extension therefore looks after itself (`lib/self-update.ts`): when its
worker starts, a page has loaded or a tab is closed, it reads `manifest.json`
from its folder, and reloads itself (`runtime.reload`) when that has another
version than the one running. A running worker looks once a minute while there
is nothing new, and at each of these moments while an update waits. How Chrome
reloads was checked in December 2026:

- **Only when the app's helper has the same version.** Chrome switches off an
  extension that it reloads from a folder with a file missing, and it stays off
  until the user reloads it by hand. An installer may be halfway through, so the
  manifest alone is not enough: the app copies `offrecord-host` to `bin/` when
  it starts, with its files in place. This also leaves alone an extension loaded
  from another folder, such as a source checkout.
- **Only when this Chrome is new enough for it.** Chrome switches the extension
  off too when the new manifest asks for a later `minimum_chrome_version`.
- **Only when hardly anybody would notice.** A reload ends a recording, closes
  the popup and the setup page, and forgets the last error and, for the two
  minutes it is news, that a recording was saved. An error waits until its card
  is closed, the popup is opened or the next recording starts: only these tell
  that it was seen. Call pages that are open lose the extension until they are
  reloaded, so it waits until they are closed, and up to 30 seconds for pages
  still loading, which may be one. With a Meet or Teams tab open all day, the
  update comes when the browser restarts. On other tabs the click that let the
  extension record them has to be repeated.
- **Developer mode has to stay on.** With it off, Chrome switches the extension
  off when it reloads, and the extension can't tell the mode. Settings → Chrome
  extension and Getting started say to leave it on.

A Chrome Web Store listing (ROADMAP) would leave updates to Chrome.

### The pill on the call page

The pill (**Record**, the running time with **Stop**, "Saving…", "Saved") is
part of the recorded picture. It must not cover the call's buttons, nor the
names on the tiles, which are read from the video. On Meet it is in the bottom
left corner, 28 px from both edges, which also puts it in line with the call
controls. Once a second it looks at where the page's buttons are
(`lib/place.ts`):

- Some calls have a Gemini button in that corner. The pill goes next to it.
- Where the call controls leave no room (in windows narrower than about
  1,070 px), it goes above the bar, and above the name at the bottom of the tile
  there.

The room is measured for the pill at its widest, so it doesn't jump when the
hours or "mic off" appear. On Teams the place is fixed, next to the app bar.

### Who is in the call

While a call is recorded, the content script looks every five seconds at who
the page shows and sends a hint (a line of `speaker-hints.jsonl`) when that
changes: the participants, and how many people besides the user the page counts
(`others`). Meet updates its tiles and its count a moment apart, so a hint
needs the same count in two looks in a row and lists whoever was there in
both. Somebody whose name can't be used, like a phone number, is sent without
one. The first hint waits until the user is in the call and the recorder runs,
since it drops what comes earlier, and every recording of a tab gets its own.

The count is there because the list can be incomplete: with one person in
front, or in a small window, Meet leaves the others out of the page. A name
taken from the list goes on everything the others say, so the core uses it
only for a call of two (`attribution::only_other`): the page never counted
more than one person besides the user, it gave one name for them, and showed
them again after the user was alone, since somebody else may have come. It
names nobody when somebody has no name, when nothing tells who the user is, or
when the page gave no count at some point. A second device with the user's own
name counts as somebody else, because it may be a namesake.

What Meet's page says (checked in a live call in December 2026):

- Each tile, and each row of the People panel once it was opened, has a
  `data-participant-id`. The name is the text on the tile that page
  translation must leave alone (`notranslate`), or the row's label.
- The user's own tile is the one with controls for framing and effects, whose
  icons have the same names in every language. In the panel "(You)" stands
  next to the name. Minimized, the tile is a bar with the name and no id.
- The id is a device, not a person: someone who comes back after a lost
  connection has a new one. A shared screen has one too, and its row carries
  the name of whoever shares it. The reader leaves the screen's tile out, and
  the core lists a name once.
- The number next to the People button counts the user and shared screens too.
  The reader takes off the user and the screens it finds on the page. A screen
  that the layout hides stays in the number as a person, which at worst costs
  the other person's name.
- While the user shares their screen, the tiles move to a picture-in-picture
  window, so that window is read too.

Meet stops updating the tiles of a hidden page, but Chrome keeps a tab
rendering while it is recorded, also audio only, so the list follows the call
when the user is in another tab.

On Teams the name comes from the tile's `data-tid`, and the user's tile is
known only by a "(You)". How many people are in the call is not read there, so
a Teams list names nobody by itself. It still helps to read names from the
video.

## Recording flow (desktop call apps)

Calls in desktop apps are noticed and recorded by the app itself, with no
extension (macOS 14.2+). Zoom, Microsoft Teams, Webex and Slack are listed in
`offrecord_capture::apps` and work the same way. Webex and Slack have not been
tested on real calls yet.

1. **Detection.** While Offrecord runs (also hidden in the menu bar), a thread
   in `apps/desktop/src-tauri/src/calls.rs` polls Core Audio's process list
   once a second (`kAudioHardwarePropertyProcessObjectList`,
   `kAudioProcessPropertyIsRunningInput` / `IsRunningOutput`): a call app
   with a process (or helper, e.g. `com.microsoft.teams2.modulehost`; Zoom's
   are all under `us.zoom`) that
   records from a microphone and plays audio for 2 s is in a call. Recording
   alone is not enough: Teams keeps the microphone on its join screen after a
   call ends, but stops playing there. The rule is the same for every app (no
   window titles or other app internals that change with updates), so adding
   an app is listing its bundle ids; the price is that the offer can come on
   an app's join screen, where it already uses the microphone. Browsers are never matched (the extension covers them). The
   rules live in a pure state machine (`offrecord_capture::detect`): one prompt
   at a time, nothing while another recording runs, quiet for the rest of a
   call after "Not now", and the call ends 6 s after that process stops
   recording or playing (device switches are ridden out). No permission is
   needed for this. A recording can take minutes to start, when macOS asks for
   a permission first. If the call has ended by then, the recording is dropped:
   the detector numbers recordings (`Detector::take`), and one whose number is
   not the current one would never be told to stop.
2. **Prompt.** A small always-on-top window (`prompt.html`, label
   `call-prompt`) appears in the top-right corner without taking focus: app
   icon, "Record this Teams call?", a video / audio only toggle (preset from
   Settings → Calls, for this call only), **Record**, **Not now** and **Don't
   ask for Teams** (stored in `config.json` → `calls.ignored_apps`). It stays
   until answered or the call ends (`calls.shrink_prompt` shrinks it to a small
   Record pill after 20 s instead). During a call the menu bar menu and
   Settings → Calls can start a recording too. After **Record** the window goes
   away: nothing covers the call while it records. The menu bar icon turns red
   with the recording time next to it (digits of equal width, so it does not
   jitter), and its menu has **Stop Recording Teams Call** and **Show Recording
   Controls** (a small panel the user closes again). Only a problem (no
   microphone, no video) shows on its own, for a few seconds, while the
   recording goes on. The rule: a floating window appears for a decision (the
   prompt), a problem (a notice or an error with **Open Settings**), because
   the user asked (the controls), or for a few seconds to confirm a saved
   recording; none takes focus from the call app, and clicking one gives focus
   back to it. After the call a short **Saved** message offers **Open** (the
   recording's page, see "Library feedback while recording and processing") or,
   without a transcription key, **Add key**. These two keep the focus: the call
   app, which is often still open after a call, would come up over the page.
3. **Capture.** A Core Audio process tap (`CATapDescription`, stereo mixdown of
   all the app's processes, private, unmuted) inside a private tap-only
   aggregate device records what the call app plays: everyone else. A HAL
   IOProc records the microphone the call app has open
   (`kAudioProcessPropertyDevices`, which answers only for the input scope) or
   the default input, and follows it when the user picks another one in the
   app. If it can't be opened, the default one is recorded and the call's is
   tried again after a minute. Without any microphone the recording begins all
   the same and takes the first that can be opened (a headset that is just
   connecting refuses for a moment); a `mic_device` line in the timeline tells
   finalizing that there is a voice to keep. A virtual device counts only when it is the system's default too: call
   apps install loopback devices of their own ("Microsoft Teams Audio"), which
   have the computer's sound and not the user's voice.
   Both deliver timestamped blocks; a mixer (`offrecord_capture::mixer`)
   aligns them by host time, resamples to 48 kHz, fixes drift and gaps, and
   writes stereo PCM (left = microphone, right = call app) into ffmpeg, which
   encodes Opus into a streaming WebM. When the call is recorded with video
   (the app's choice in Settings → Calls, or the prompt's toggle) and Screen
   Recording is allowed, ScreenCaptureKit also
   captures the call's window (never the rest of the screen, see
   [below](#which-window-is-the-call)) as NV12 frames
   fitting 1280×720; a writer thread repeats the latest frame at 15 fps on the
   same host clock as the audio and feeds them to ffmpeg on a second pipe
   (fd 3), which encodes H.264 (VideoToolbox) next to the audio in a streaming
   Matroska file. An encoder is used only after it encodes a few test frames,
   because ffmpeg lists some that don't open. VideoToolbox may use Apple's
   software encoder where the hardware can't (virtual machines, or other apps
   keeping it busy).
4. **Staging.** ffmpeg's output is appended to `staging/<id>/segment-000.webm`
   through the same `SessionWriter` the native host uses (`session.json` with
   `platform: "microsoft-teams"`, `progress.json`, `timeline.jsonl`, the
   session lock held while recording). Stopping marks the session complete;
   if the app dies mid-call the lock is released and the session is finalized
   as interrupted. From here on nothing differs from a Meet recording: the
   staging watcher finalizes it (tracks/mic + tracks/remote), then the pipeline
   transcribes, summarizes and indexes it. The desktop recorder sends no
   title, so the meeting is named after the app ("Microsoft Teams call",
   "Zoom meeting", "Webex meeting", "Slack huddle"). Quitting Offrecord
   mid-call stops and saves the recording. A failure (an encoder error, or
   less than 500 MB free) stops it with an error card. Desktop calls have no
   participant list, so the other speakers stay "Speaker 1..n" unless the
   call has video (see [Naming speakers from the video](#naming-speakers-from-the-video));
   with **Record my microphone** off there is no microphone track.

Permissions are sorted out before the first call, never during one: new users
get a "Get ready to record calls" step in onboarding, and installs that were
set up before it get the same steps once in a small setup window at launch
(`setup.html`, until `calls.setup_done`), but only while call detection is on,
a library is set, the Mac runs macOS 14.2 or later and a needed permission is
still missing; otherwise `calls.setup_done` is set without showing it. It walks
through System Audio Recording, Microphone, Screen Recording (optional, needs a
restart) and an API key (optional) one step at a time, each with the macOS
dialog or the exact System Settings pane. Settings → Calls lists the same
statuses for later changes. If something was never allowed, pressing Record
only triggers the usual macOS dialog for it; Screen Recording is never asked
mid-call (that call is recorded as audio). Without a transcription key, the
end-of-call message says so and links to Settings → API keys.

The call app's mute state is not read, so the microphone is recorded for the
whole call (the prompt and Settings say so); **Settings → Calls → Record my
microphone** turns it off. Permissions: System Audio Recording (taps),
Microphone, and Screen Recording for video; Settings → Calls shows their status and opens the right System
Settings pane. Without Screen Recording the call is recorded as audio and a
short notice says why when the recording starts.

### Which window is the call

A call app has more windows than the call: Zoom's home window (chats, the
calendar), Teams' main window, tips on top of the meeting. Filming the wrong
one loses the video and records something the user never meant to.
`offrecord_capture::window` decides, from the app's window list
(`CGWindowListCopyWindowInfo`) read once a second from the moment the call is
noticed, before anyone presses Record:

- The call's window is the app's front window when the call starts, or the
  first one that comes up after it in the next 6 s: Zoom connects the audio a
  second or two before it shows the meeting, over the home window or, if the
  user likes, on a full screen of its own. A window that closes again within
  10 s was a splash screen or a dialog, and the search starts over.
- After that it stays the same window, also when it is minimized, on another
  desktop or behind the app's other windows, so it doesn't matter when and
  where the user presses Record. A minimized window sends no frames and the
  video keeps the last one.
- When it closes during the call, only a window made since the call started
  takes its place (the call moved), and only if it opened less than 10 s before
  or any time after: not the home window and not a chat that was already open.
  Once the app has hung up nothing does: the call counts as ended 6 s later,
  and by then Zoom shows its home window, sometimes with a pop-up.
- If none of the app's windows has been on screen since the call started (it
  was noticed from another desktop), recording starts with a black picture and
  the window is filmed as soon as the user goes back to it. It starts black too
  when the window has just given way to another one, which is filmed a moment
  later.

Floating panels, small windows and, where macOS tells, windows without a title
(tips) don't count. Titles aren't compared, for the reason detection doesn't:
they are translated and change with updates. The window number says nothing
either: "the newest window" was the rule until Zoom was tested, and Zoom makes
its meeting window at launch, before the home window, so in the first meeting
after a launch the newest window is the home one.

Some cases stay open, because nothing in the window list tells them apart:

- Offrecord starts in the middle of a call: it takes the window in front at that
  moment.
- A call is noticed while only the app's home window is on the user's desktop,
  or the user goes to that desktop in the first 6 s: it takes the home window.
- The user opens another window of the app in the first 6 s and keeps it open
  longer than 10 s: it takes that one.
- An app hides its old call window instead of closing it when a call moves to a
  new one: the video stays with the old one. Zoom's breakout rooms have not
  been tried.

## Video or audio per service

Settings → Calls → **Video or audio** sets, for each service, whether its
recordings keep the picture: Google Meet, Zoom, Microsoft Teams (app and
Chrome), Webex, Slack and other Chrome tabs. It is stored in `config.json` →
`calls.modes` (`{"zoom": "audio"}`), keyed by the ids recordings already
carry as `platform` (call app ids, `google-meet`, `browser-tab`); a service
that is not listed records video. There is one list for both recorders
because people think in services, not in how Offrecord captures them: Teams
is one row whether the call runs in the app or in Chrome.

- Desktop calls: the prompt shows the app's choice as a toggle that changes
  it for that call only; the menu bar, Settings → Calls → **Record** and the
  shrunk pill use the choice as is. Screen Recording is asked for in setup
  only while some app records video.
- Chrome: the extension already asks `offrecord-host` for `status` before
  recording; the reply now carries `modes`, read from `config.json` each time
  Chrome starts the host. The toolbar popup preselects the service's choice,
  and picking the other option there changes that call only. The button on the
  call page and the keyboard shortcut have no picker and use the choice as is.
  With an app too old to send `modes`, the extension keeps the last mode used.
- The single "Record video of the call window" switch that came before is read
  once at launch (`CallsConfig::migrate_legacy_video`): if it was off, every
  desktop app becomes audio only, and the old key is dropped.

The extension never writes the choice back: the app owns `config.json`, and a
second writer (the host) would race the app's own saves.

All macOS code (Core Audio, AVFoundation, AppKit through `objc2`) is in
`crates/offrecord-capture/src/macos/`. The workspace forbids `unsafe`. Two
crates allow it: `offrecord-capture`, for `src/macos/` and one `pre_exec` that
hands ffmpeg the video pipe, and `offrecord-trash`, for `src/windows.rs` alone
(see "The Trash"). On other platforms `offrecord-capture` compiles stubs that
report "not supported", so the workspace builds everywhere.

## Library feedback while recording and processing

A recording shows up in the library at once, not when it is saved
(finalizing an hour-long call takes about a minute and a half):

- `app_info` lists `pending_recordings`, read from `staging/`
  (`apps/desktop/src-tauri/src/pending.rs`): a **Recording** card with the
  running time, and once stopped a **Processing…** card until the finalized
  meeting replaces it. Failed sessions keep their own notice instead.
- These cards open too (`views/MeetingPage.tsx`). A meeting keeps the id of its
  staging session, so one address works from the start of the recording on:
  the page shows the title, time and state from `pending_recordings`, and
  becomes the meeting's page once the meeting is in the library. Both share a
  layout (`MeetingFrame`), so the page fills in without jumping. Sound and
  video can be played only once they are saved: until then the recording is
  pieces that players can't seek in. If saving fails, the page says so and
  offers **Try again**; if nothing was recorded, it says that.
- The page fills in step by step: the player, the transcript, the speakers'
  names, the notes. Before the recording is saved it promises a transcript or
  notes only when the app will make them by itself: switched on, with a
  provider, and within the budget. After that **Notes** says what they wait for
  (`lib/notesStatus.ts`). A long call shows no transcript of its first part
  meanwhile: the parts are joined, so that a speaker keeps one id, when all of
  them are there.
- The staging watcher sends `library-changed` whenever the sessions or their
  states change, and the call recorder sends it when it starts and stops.
- A transcription, naming or notes job marks its stage `running` in
  `meeting.json` and in the index as soon as it starts (the pipeline itself
  only reports when it ends), so the card shows **Transcribing…**, **Naming
  speakers…** or **Writing notes…** over its picture for the whole job. A crash mid-job leaves the stage `running`; the
  next launch queues it again.
- A job that is followed by another one queues it before it sends
  `library-changed`. The other way round, an open page could load the meeting
  in between and offer **Transcribe** or **Write notes** for work that is
  already waiting.
- **Don't transcribe** sets the transcription stage to `skipped` (refused
  while the meeting is queued or running). A skipped meeting shows no status
  on its card, is never transcribed automatically, and **Transcribe** still
  works: the user decides a transcript is not needed, not that it can never
  exist.

## Transcription and speakers

`Transcriber` adapters turn provider output into speaker-labeled segments
(`SttResult`, with the raw answer) and declare capabilities
(`stt::capabilities`): speaker labels, times, the largest upload and the
longest audio per request. The pipeline picks how to send a recording from
these, never from the provider's name.

- **Mixed + diarization** (e.g. xAI): one mono file, diarized speakers, then
  attribution.
- **Split tracks** (providers without diarization): the mic track is the user,
  the remote track is everyone else. Only recordings with a microphone track
  can be split; imported files, and recordings without the microphone, go to
  such providers as one file and come back without speakers.
- **Line by line** (models that return text without times, see below): both
  of the above, one stretch of speech per request.

The first transcription asks for the language picked for the recording, or the
one in Settings. After it the meeting holds the language the provider heard,
which is only shown: transcribing again asks for the one in Settings. What was
heard can be wrong, and providers write it in ways others may not accept
(Scribe answers `eng` where `en` is asked for).

Attribution compares microphone and remote loudness per segment to find the
user (named as on the call page, else "Me"; further voices heard mostly on the
microphone are "Room 2", "Room 3"…). Remote voices take the other
participant's name when the call page shows that it was
[a call of two](#who-is-in-the-call), otherwise they are "Speaker 1..n"
("Others" for an undiarized remote track) until the video names them. Raw
provider responses are kept in `raw/stt-<provider>.json`; nothing re-runs
attribution from them yet.

### Models without times or speakers (OpenAI)

OpenAI shuts down `gpt-4o-transcribe-diarize` and `whisper-1`, its only models
with speaker labels or times, on 2027-02-26. Their replacement for recorded
files, `gpt-transcribe`, returns the text and the languages it heard, nothing
else. Every line of a transcript needs a time, so Offrecord finds the speech
itself (`offrecord_core::speech`, pure functions over the tracks' loudness)
and sends it one line per request; the line's time is the text's time.

- **What is speech.** A frame (50 ms) counts when it is three times louder
  than the track's quiet moments, less in a recording that is never quiet. In
  a call never under twice, the most a steady noise reaches, so someone who
  only listens next to a fan costs nothing. A recording with one track is
  sent even if it all sounds like noise: losing an import is worse than
  paying for it. Sounds under 0.2 s are clicks.
- **When.** Loudness runs on the file's own clock (`loudness_envelope` fills
  a late start or a hole in the sound with silence), the one that cuts and the
  player use. A video whose sound began after the picture would otherwise
  have every line cut too early. Cuts in the first half minute are found by
  reading from the start: seeking goes by the picture, and would skip words
  said before it begins. Every upload, for other models too, has silence where
  the sound hasn't begun: services read the samples and not the time the file
  says they start, so the lines would come out early.
- **Who speaks.** The microphone also hears the others when the user has no
  headphones. How loud that echo is against the meeting track is measured in
  the recording (the usual ratio while the others talk), and only what is
  clearly louder is the user. The two mistakes are not alike: an echo taken
  for the user is a line too many, the user taken for an echo is lost. So a
  sound counts as an echo only next to the others' talk (a beat or a tap on
  their line is none), and the limit goes over the one attribution uses only
  with proof: ten seconds of the others' talk whose syllables the microphone
  follows (a correlation). When it doesn't follow them at all, there is no
  echo. Levels are compared by their logarithms: by the levels themselves a
  few loud words of the user outweighed minutes of a quiet echo, and in a
  quarter of simulated laptop calls the others came out a second time as "Me"
  (now in none). The echo of a sound too short to be talk ("mm", a cup) is
  recognized by its length. Chosen on tens of thousands of simulated calls (loudness,
  noise on either side, echo and its delay). An echo that comes over 0.4 s
  late, as from some wireless speakers, is still taken for the user.
- **Lines.** A pause of a second starts a new line, and a shorter one does
  when the other side says something in it, so question and answer stay in
  order. After 20 s a line ends at the next short pause, and speech without
  any is cut at its quietest moment after 45 s at most. Longer lines give the
  model more context, shorter ones more times to click.
- **Language.** The model guesses the language of every request anew, and a
  short reply is easily taken for another one: a Russian "я" came back as
  "Yeah.". So lines of three seconds and more go first, and the languages that
  make up a tenth of their talk or more go with the short ones as hints
  (unless the user chose a language). That keeps the language right, not every
  word: replies of a single sound may still be misheard. The meeting's
  language is the one spoken longest.
- **Requests.** An hour's call is several hundred lines, 16 in flight
  (`PARALLEL_LINES`). One that fails for a moment (a rate limit, an outage, a
  dropped connection, no answer in a minute) is sent again up to three times.
  Those that still fail are asked for once more at the end: a service away for
  twenty seconds loses all the lines under way, a gap in one place of the
  call. (When more are lost than can be under way, it is not coming back.) What
  fails then too shows as "[not transcribed]" at its time, as long
  as that is one line in fifty or fewer (one in all from ten lines on); more, a
  spent quota or a bad key fail the attempt and stop the rest at once. Only
  the speech is paid for, each line rounded up to a second by OpenAI, and
  counted as it bills (`usage.seconds`). The raw file keeps which line each
  answer is for (`lines`).

Checked on two real calls (90 and 56 minutes) against the transcripts other
models made of them, without sending anything: the lines cover 94 to 98% of
the speech on each side. Every line over 1.5 s that seemed missed in the
longer call was one the speaker-labeling model had given to the wrong side:
the track it should have been on was silent.

Checked on the real service (2026-12-14) with two short calls in synthetic
speech, Russian and English: Opus in Ogg is accepted, a line is answered in
about a second, a clip of 0.15 s too, and noise comes back as empty text.

**Several people on the other side can't be told apart this way**: they are
one speaker, "Others", unless it was [a call of two](#who-is-in-the-call) or
[the video shows who talks](#several-people-in-one-voice). Imports and
recordings without the microphone have times but no speakers. The meeting page
and Settings → Transcription say so and name the providers that label
speakers, since a key for one of them is the real fix for calls without
video. Such a transcript shows each line with its time instead of "Unknown".

A config that names a retired model uses `gpt-transcribe` instead, and the
app forgets the old choice at launch (`providers::forget_retired_models`).
Servers of the user's own (`endpoints` or `base_url` in `config.json`, any
host but OpenAI's) keep any model name: many run Whisper as `whisper-1`, and
the timed segments are read as before.

### Long recordings

Providers limit one request by size and some by length (OpenRouter's upstreams
give up after 60 s of work, so parts there are 10 minutes at most;
`Capabilities::max_duration_ms`). Audio over either limit is sent in parts
(`offrecord_core::audio`), up to eight at a time (`PARALLEL_PARTS`), so an
hour in several parts takes about as long as one part.

Preparing is quick too: the number of parts follows from the upload bitrate
(`upload_size`), so the recording is never encoded whole just to measure it;
pauses come from the two tracks' loudness when there are tracks (read at the
same time), else from one decode of the source; each part is encoded off the
async threads and sent as soon as it is ready. For the 56-minute test call
the local work went from 76 s to 15 s.

- The number of parts leaves room for the overlap and for moving the cuts.
- Each cut moves to the quietest half second within reach (30 s at most, and
  1/20 of a part), so no word is cut in half.
- Parts are encoded from the source with exact cut times (`-ss` before `-i`,
  re-encoded). Stream copy would start a part up to an Ogg page early and
  shift every timestamp in it.
- Each part runs 60 s (`OVERLAP_MS`) into the next one.
- A part the provider still turns down as too long or too large (HTTP 413, a
  400 about duration or size, or a timeout: 408, 504, 524) is halved and
  retried, twice at most, so limits we don't know about, or that change,
  still work. It is cut at a pause when its loudness is known, otherwise in
  the middle; parts under two minutes are not halved.

Diarizing providers number speakers per request, so `offrecord_core::stitch`
joins the parts: labels that talk at the same moments in an overlap (1.5 s or
more) are one person, and the user is matched in every part by the microphone
track (the same signal attribution uses), even when they say nothing where two
parts meet: of the voices heard mostly on the microphone, the one that the
overlap shows to be the user, or else the one that talks the most, plus scraps
of it (a second the diarizer labeled apart). Without that, the user's voice in
later parts would be named "Room 2, 3…". Somebody at the same microphone who
was told apart in the part before stays apart, also when they talk more than
the user in the next one. Someone else who is silent in every overlap may still
come out as two speakers. Each part's text is kept up to where the next part
starts; words an earlier part already has are trimmed by their timings when the
provider gives them (xAI, and Scribe v2 through OpenRouter), otherwise a few
repeated words are kept rather than lost.

### Merging speakers

The meeting page's Speakers block has **Merge** next to each name (on hover,
and as a link in the rename dialog): the user picks who this speaker really
is, with each candidate's talk time and first line to tell them apart. Their
lines move to that speaker, who keeps their name (`offrecord_core::speakers`,
command `merge_speakers`). It rewrites `transcript.json`, `meeting.json` and
`transcript.md`. Merging, separating and applying a review of names change
the first two together in the meeting's turn (`Meeting::update`), the
transcript first and the meeting only if that worked, so a failed save leaves
both as they were and no other writer comes between them. Naming from the
video does the same once the frames are read: the plan is made on the
meeting as it is by then, so edits made during the reading are kept.

Merges can be undone, whoever made them (the user, or naming from the video
below). Each moved line keeps the id the transcription gave it
(`Segment::original_speaker`), and `meeting.json` lists the merges in order
with the absorbed speaker's entry (`merges`: from, into, by `user` or
`video`). The speaker who absorbed another shows "1 merged" next to their name,
which unfolds to "Includes Speaker 3" with **Separate** (command
`separate_speakers`; folded by default, since once the speakers are right the
list is only in the way): the lines whose
original id is that speaker, or a speaker merged into it before, go back to
it, and so does its name. Keeping the original id on the line instead of
the list of moved lines in `meeting.json` keeps the transcript readable on
its own, and a merge chain (s3 into s2, then s2 into s1) undoes in either
order. Lines without a speaker merged into someone are not recorded and
can't be separated. A separated pair is remembered (`kept_apart`), so
reading names from the video again doesn't merge it back; merging the two
by hand forgets it.

Transcribing again replaces the transcript, whose diarization numbers
speakers its own way, so speakers start over instead of keeping what was
said about s1, s2…: attribution names them afresh (who is "you" comes from
the microphone again), and the merges, kept-apart pairs, names read from
the video and a waiting review are dropped. Names the user typed follow
their voices (`speakers::carry_typed_names`): each goes to the new speaker
who talks at the same moments its old speaker did, when that is at least
half of the new speaker's talk time, each name once (to or from "Others"
nine tenths: one person's name never goes to a whole group, nor a group's to
one person). Keeping them by id, as
before, could put "Anna" on someone else after a provider or the parts
changed, and the video, which never overrides a typed name, could not fix
it. With **Name speakers from the video** on, names are then read again and
go in at once, as for a new recording (the typed ones stay), and the notes
follow when automatic notes are on.

### Naming speakers from the video

Call apps mark who is talking: a colored outline around their tile, a
speaking indicator next to their name, or the main tile of a layout that
follows whoever talks. So a frame taken while one voice talks alone shows
that voice's name, and the voice gets a name instead of "Speaker 2"
(`offrecord_core::naming`, a job between transcription and notes, so the
notes use the names; Settings → General → **Name speakers from the video**,
on by default). For a meeting that already had speakers, **Name from video**
in the Speakers block (**Read names again** once it was done) reads them in the
background and leaves the changes for review (below).

1. **Moments.** For each speaker, the stretches where no one else talks
   within a second (diarized segments; parts of a segment where someone
   else cuts in don't count), at least 2.5 s long. A frame is taken in the
   middle, but at least 1.5 s in (apps mark a speaker after a moment of
   speech and keep the mark a moment after) and, when the provider gave
   word times, inside a word (a pause can take the mark away). Three per
   speaker, or one for every minute of their talk up to eight, 24 in all, those
   who talk most first: whoever talks much under one name may be two people,
   and three frames often miss the second. They come from all over the
   speaker's talk, the longest stretch in each part of it, and one from the
   shortest, since somebody whose lines a diarizer gave to another voice may
   only have short ones. Someone who never talks alone that long is looked at as
   their lines end, if they last a second: in a real call the mark was right
   there for 34 of 35 such lines, and for 6 of 10 shorter ones. Left out: the
   user (found by the microphone) and speakers the user named. Everyone else as
   one speaker has rules of its own (below).
2. **Frames.** ffmpeg reads each frame (at most 1280 wide, enough for the
   names on small tiles) into `.work-names/`, deleted afterwards. A frame
   that takes over 30 s means few keyframes (ffmpeg decodes from the last
   one); the remaining frames are skipped rather than decoding the video
   many times over.
3. **One request** to the notes provider chain (the same order and fallback as
   notes; any error answer hands over, since a model that can't see images
   refuses with a 400 of its own). The JSON request carries the frames as
   images, each after a caption with its number and time, and the participant
   list from the call page as spelling help. The model is never told which
   voice a frame belongs to: per frame it reports the name marked as talking
   (empty when unsure, never guessed from a face or read from a shared
   screen), whether that is the person recording ("You"), and every name it
   can read. A name marked as talking that is not among the names read in the
   same frame counts as a guess and is dropped: a model that can't see images,
   but doesn't refuse them, may answer anyway.

   A name something covers in part is copied as far as it can be read ("…lena
   Ivanova") and completed in code, when exactly one name that another frame
   or the call page shows whole fits it. A whole name next to such a part may
   be two people ("Anna Petrova" and "…rova", who is Elena Sidorova) or one
   shown twice (a presenter, whose screen has their name too). It is one if
   the call page lists the whole name and nobody is marked as talking under it
   there: a screen has no mark, while the page's list alone may lack somebody.
   Otherwise the part is not completed, nor in other frames. Several such
   pairs in one frame are the list of participants next to their tiles, one
   person each. Apps shorten long names, and the extension's own recording
   pill used to lie over the name on Meet's bottom left tile, which left three
   of five voices unnamed in a real call. New recordings have the pill in
   Meet's bottom bar or, in a narrow window, above that name
   ([The pill on the call page](#the-pill-on-the-call-page)).

   A first name and surname that differ from another in one long word by a
   letter or two may be the same name misread, and get the spelling that the
   call page lists or most frames show. But Ivan Morozov and Ivan Mironov can
   be on one call. They stay two when a frame or the call page has both, and
   when nothing says that it is one person: the call page has one of them,
   somebody else is in sight next to either (where both would be), or one
   spelling is rare. A name of one word (Martin, Marina) is never corrected,
   nor is anybody into the user. Claude's smallest model dropped a syllable of
   one name on small tiles, and one person came out as two. Otherwise it read
   47 of 48 frames of that call right, and the last one not at all, at about a
   thirtieth of Claude Opus's price per frame.
4. **Tally**, in code: a speaker's name needs a majority of the frames that
   marked anyone (a part of a name that can't be theirs is somebody else), and
   two agreeing frames when two or more were taken, so one misread frame
   doesn't name anyone. Telling the model which frames belong together would
   make it force them to agree, and hide exactly the disagreements the tally
   needs.
5. **One second look**, for speakers these frames leave open: nobody could be
   read (six more frames each), or they show different people (sixteen, see
   [Several people in one voice](#several-people-in-one-voice)). It takes
   other moments, spread over the speaker's talk, in one more request to the
   model that answered the first, 36 frames at most and never a third time, so
   the cost has a ceiling: 60 frames, $0.20 with Claude Sonnet (the default)
   and twice that with Opus. If it fails, the first frames count, but a
   speaker they disagree on keeps its automatic name.
6. **Plan.** Speakers whose frames agree on the same person (names compared
   without case and spacing) are one person the transcript split in two:
   a long recording is transcribed in parts and someone silent where two
   parts meet gets a new id (see [Long recordings](#long-recordings)), and
   diarizers split voices too. They are merged into the one who talks
   most, marked `by: video`, unless they talk at the same moments for 1.5 s
   or more (two people, whatever the frames say). Names replace automatic
   ones and are marked `named_by: video` (a small icon on the meeting page);
   a name the user typed is never replaced. The microphone, not the
   frames, says who the user is: a voice the frames give the user's name
   is someone in the same room (they talk into the user's microphone, so
   the app marks the user's tile) and keeps "Room 2". When nothing else
   found the user (an import, no microphone track), speakers the frames
   show as "You" become the user. Meetings whose call page listed no participants
   (desktop calls, imports) get the names read in the frames, for the
   rename dialog and the notes.

#### Several people in one voice

A transcript can put two people under one speaker. Some diarizers glue voices
together (in a real call of 90 minutes a third of what one of
`gpt-4o-transcribe-diarize`'s speakers said was somebody else's), and a model
that doesn't tell voices apart leaves everyone but the user under "Others" (see
[Models without times or speakers](#models-without-times-or-speakers-openai)).
The frames tell who it is line by line (`offrecord_core::voices`):

- **Who is in it.** For a diarized speaker, everyone with two of its frames
  and 15% of those that name anybody; less is a mark that came late. For
  "Others", everyone marked whose name another frame shows too (one that no
  other frame has was misread). One person is enough, next to somebody on the
  phone or with a name that can't be read: they get their lines, and the rest
  stays.
- **Whose a line is.** Whoever is marked in a frame taken in it. For the lines
  between frames it depends on the call: in an interview people talk in long
  runs, and a frame speaks for the minutes around it; in a lively meeting it
  says nothing about the next line. The frames tell which it is. They speak
  for the lines between two neighbors that show the same person, or close to
  one, as far apart as four in five neighbors still agree. A frame that marks
  the user says nothing about the others: the mark is still there from what
  the user said. Only if the user's name is marked in more than a fifth of the
  others' frames does somebody on the call have the same name, and those lines
  stay open.
- **What stays in doubt** stays with the speaker ("Others", "Speaker 4"), and
  so do lines of somebody who is marked without a name that can be read. A
  wrong name on somebody's words is worse than none. Only when the doubtful
  lines are 15% of the speaker's talk or less, and nobody's name is
  unreadable, do they go to the nearest frame's person: a speaker with a few
  lines that are nobody's is more trouble than help. If an earlier reading had
  named the speaker, what is left is "Speaker 4" again: that name was read for
  all of it.
- **The result.** Everybody gets a speaker of their own ("s5-2"); when no line is
  left over, whoever talks most keeps the old one. The plan names and merges
  them like any other, and merging them undoes it. A line that an earlier merge
  had brought to the voice forgets where it came from: **Separate** would
  otherwise take it back from the person it is now known to be.

Measured on that call with a program that reads the outline of the active tile
off the video in place of the model: 99% of the others' talk got the right
name and 1% a wrong one, against 88% and 12% if every label had got the name
it fits best. With everyone but the user as one voice, as OpenAI leaves them,
79% got the right name (85% when the user's own is known), 2% a wrong one, and
the rest stayed "Others". In simulated meetings of three to five people who
take turns at random, 1 to 6% of that talk gets a wrong name, and from 20%
(turns of 10 s, 90 minutes) to 97% (90 s, 30 minutes) the right one. A first
version gave every line to the nearest frame: just as good on the real call,
and up to half of the talk under a wrong name in those meetings. So a key for
a provider that labels speakers stays the way to a group call, and the app
says so while anybody is "Others".

**The user's own tile** is marked while they talk too, and must not become one
of the others. When a tile shows the user's name as the call page or Offrecord
knows it, that is the one. Otherwise five frames of the user talking show it: a
name marked in three of them at least (one more for each that marks somebody
else), seldom in anybody else's frames, since some layouts keep showing whoever
spoke last, and not on the call page as another participant. Tiles labeled "You"
count too, in two frames or more. If that takes somebody for the user after all,
their lines stay "Others"; nobody else gets them.

**One person on the other side** needs fewer frames, which completes a
one-on-one call. Up to twelve are taken: the longest and the shortest line in
each sixth of the call, since someone who only puts in a sentence now and then
is never in the longest ones. If at least three name the same person, none
names another, and nobody else is in sight but the user, that is who "Others"
is. Somebody else in sight may just listen: then 24 frames must name that one
person, which takes the second look. Either way three of four frames with
tiles in sight must mark that person: somebody on the phone has no tile to
mark (and a shared screen may hide them all, which says nothing). With fewer,
the person gets only the lines whose frames show them, and the rest stays
"Others": a wrong name on a whole side of a call is worse. No frames are read
when the call page shows that it was [a call of two](#who-is-in-the-call): the
other person is named already.

**Review for meetings that already had speakers.** Right after
transcription the changes go in at once (`naming::Mode::Apply`): every name
is automatic then, and the notes wait for them (the Notes tab says meanwhile
that they come next: `MeetingDetail::work` tells the page what the app does
with the meeting). A meeting the user already
read, renamed or merged in is another matter, so there the run only
suggests (`Mode::Review`): **Name from video** on its page, and **Settings
→ General → Older video meetings → Name speakers…** for every transcribed
video meeting never named (`stages.speakers` pending or failed; the button
queues them all, one at a time).

- **In the background.** The run is a job like the others: the card says
  **Naming speakers…**, the Speakers block **Reading names from the
  video…**, and the user can go anywhere meanwhile.
- **When it is ready.** The changes go into `meeting.json`
  (`names_review`: who read them, how many frames, each change with the frames
  that show it, the lines of split speakers, and the speakers nobody could
  name, with why) and the index marks the meeting `review`. Three
  places say so: **Names to review** at the bottom of the sidebar (any
  page; it opens the newest meeting's review), a **Names to review** badge
  on the library card, and a banner in the Speakers block with
  **Review**. Nothing pops up by itself: the user decides when to look. A
  run that finds nothing new says "No new names in the video".
- **The review** (`NamesReviewDialog` in `Meeting.tsx`) lists every
  speaker as it is now: the current name crossed out, an arrow and what it
  becomes (a name field with the name read, "Same person as Anna" for a
  merge, "You" for the user), when they talk (a bar, which a kept merge
  colors as the person it joins), and up to three frames where the name was
  read; a frame opens large below its row. A split speaker has a row for each
  person, with their lines. Each change has a checkbox, a name can be corrected
  (it then counts as typed by the user), and a line shows the result
  ("After: 3 speakers (now 4): …"). With notes, **Write the notes again
  with the new names** (on) queues the main ones, from the same template or
  instructions. Other kinds would be a paid request each: their page says that
  the names are newer and offers to write them again.
- **What the video doesn't settle** stays, and the row says why: too little
  talk for a frame (with the line itself), not clear in the video (with its
  frames), lines left of several people, or someone in the user's room. The user often knows better, so
  instead of "Stays" they can pick **Same person as** anyone in the list, or
  **Someone else…** and type a name; the same goes for a change they untick.
  The dialog works out what becomes of everybody (`lib/review.ts`), on the
  meeting as it is then: speakers merged, separated or named while the review
  waited are followed, and a name the user typed meanwhile stays. It sends that
  result, not the clicks, so what it shows under "After" is what Apply does
  (compared on a quarter of a million random reviews and decisions).
- **Applying** (`naming::apply_review`, command `apply_names`) splits the
  speakers whose parts were kept, makes the merges (marked `by: video` when the
  review suggested them, else `by: user`; **Separate** works for both), gives
  the names and marks the user. What no longer fits (a speaker gone since) is
  left out. A suggested merge that was turned down is kept apart (`kept_apart`):
  the user said they are two people. With nothing ticked the button reads **Keep
  everything as is**;
  **Later** (or closing) keeps the review for another time. A new
  transcript drops the review.
- **Frames** are kept in the app data cache (`cache/names-review/<meeting
  id>/`, `naming::review_frames_dir`), not in the library, which keeps only
  the meeting's own files; the webview gets them as data URLs
  (`names_review_frames`), since it may read only the library folder.
  Applying the review, a new transcript, removing the video or deleting the
  meeting removes them, and at launch frames whose review is gone (a meeting deleted or a
  library left outside the app) are removed too; a lost cache costs only
  the pictures.
- **After a crash** mid-run the job is queued again as a review: whether
  it was a fresh transcript or the user's request is not recorded, and a
  review changes nothing without the user (a fresh transcript still gets
  its first notes).

Names typed in older meetings carry no `named_by` mark, so a name without
one counts as typed unless it is an automatic one ("Speaker 2", "Room 2",
"Others", "Me", the user's name from the call page, or the other
participant's when the page listed only one), and stays: a participant
picked from the rename dialog's list counts as typed. A name a speaker
already has is no change.

The answers are kept in `raw/names-video.json` (`look` says which of the two
requests a frame was in), the requests are counted in
usage (`speaker_names`, with notes in the totals). Naming that fails leaves
the automatic names and an error in the Speakers block; notes run either
way. Joining speakers after the parts are stitched, not during, keeps the
stitching free of a second provider and works the same for a one-part
transcript whose diarizer split a voice.

### Playing recordings

The player and the thumbnails load library files by `asset:` addresses. The
app answers them itself (`media.rs`), in place of Tauri's handler, which sends
at most 1000 KB per request. macOS asks for each table of an MP4 by its exact
size and doesn't ask again when less arrives. The tables grow with the length:
after about an hour the one of the sound is bigger than 1000 KB, so the video
played without sound, and an audio file of more than an hour and a half didn't
open. A request that names its end now gets all of it, whatever the length of
the recording. One without an end still gets 1000 KB at a time, so hours of
video stay out of memory. The asset protocol scope still decides which files
can be read: those in the library folder. On Linux Tauri's GStreamer plugin
reads the media itself; this handler serves the thumbnails there.

Tauri trusts a page from a scheme the app registers like the app's own pages
and lets it call every command, and the library holds text from outside: the
names people join a call with are in the transcript. So library files never
work as pages. Only sound, video and pictures (not SVG) get their type,
anything else is sent as unknown data, and every answer carries
`Content-Security-Policy: sandbox`, which stops scripts. Links in notes open
in the browser, so a click doesn't take the app's window to a website.

The windows also have a Content Security Policy (`app.security.csp` in
`tauri.conf.json`): scripts, styles and fonts come only from the app, pictures
and media also from the library, and nothing from a website. The app doesn't
need any, all requests to providers are made in Rust. So if text from a meeting
ever got into a window as HTML, it could neither run a script nor load
anything, such as a picture whose address carries a part of the meeting. The
policy doesn't cover where a window goes; links open in the browser as before.
Inline styles are allowed, because Radix adds style elements while the app
runs. The dev server
and the mocks run without the policy: something new that a window loads has to
be tried in a built app ([how to build one](development.md#testing-desktop-call-recording-macos-142)).

What plays is up to the web view. On macOS MP4 and M4A, the formats Offrecord
records in, are read in small parts, so a ten-hour recording opens as fast as
a short one. An imported WebM is loaded whole (WebKit's player for it works
that way): opening one of 450 MB took 1.3 GB of memory. Converting it to MP4
would take about five minutes for an hour of video and lose quality, so it
stays as it is. MKV, AVI and WMA don't play there, so the import converts them.
When a file still doesn't play, the player says so and offers **Show files**
instead of staying black.

### Speakers under the player

The player keeps its size however many speakers are listed below it. In a
wide window it stays at the top of its column and the speakers scroll under
it, so the video is in sight while the user clicks through who spoke when.
This column has no scroll bar, which would run along the video; a button at
the bottom ("2 more") tells how many speakers are further down and scrolls to
them. In a short window the video first slides up until the speakers have
200 px, with its controls still in sight (`PlayerColumn.tsx`).

### Following playback in the transcript

In a wide window the meeting page has two columns that scroll on their own,
so the player stays in place while the user reads. The transcript highlights
the line being played and follows it, with no switch to turn on: the line may
drift between 10% and 60% of the column before it is brought back to 30%, so
the text holds still while it is read (`lib/follow.ts`). Scrolling the line
out of view by hand stops following and shows **Back to current**; scrolling
back to it, playback reaching the lines on screen, or any seek (player,
speaker timeline, a timestamp) starts it again. Hand scrolling is told apart
from the page's own by the input that causes it (wheel, touch, keys, the
scroll bar), and the view is never moved while the user is scrolling.

While **Find in transcript** has text, the view holds still so the matches
don't jump. Clearing it keeps the match that was at the top of the screen in
the same place within the whole transcript, so the user can read around it;
unless that match is the line being played, following stops until they come
back (jumping to the playback position would lose what they found, while
**Back to current** is one click). In a
narrow window the columns stack, the page scrolls, and the transcript only
moves when the line leaves the screen, which keeps the player in sight longer.

## Choosing providers

With only an xAI, OpenAI or OpenRouter key, that provider both transcribes
and writes notes; Anthropic, Gemini and local models only write notes. For
each step Offrecord builds an ordered list of candidates
(`offrecord_core::providers`):

- **Auto**: the best provider the user has a key for, then the rest
  (transcription: OpenRouter, xAI, OpenAI; notes: Anthropic, OpenAI, xAI,
  Gemini, OpenRouter).
- **Explicit** provider and model: tried first; every other provider with a
  key follows, with its default model.
- The default model is the first of each provider's list. For Claude that is
  Sonnet, not Opus: half the price, for the notes and for the names read from
  the video. Opus is one choice away (Settings → AI notes → Provider, then
  Model).
- **Fallback off** (it is on by default): only the first of the list is used,
  also under Auto, so the recording goes to one company and no other.
- Local servers (Ollama, LM Studio) are used only when chosen. With fallback
  on, a local server that fails hands the transcript to the cloud providers
  that have keys.

Where the transcription order comes from: [Artificial
Analysis](https://artificialanalysis.ai/speech-to-text/non-streaming), an
independent benchmark, as of December 2026 (lower is better; the speaker tests
are short English conversations of 2 to 8 people):

| Default model | Wrong words | Words not under their speaker (WDER) | Both together (cpWER) |
| --- | --- | --- | --- |
| OpenRouter: ElevenLabs Scribe v2 | 2.2% | 11.5% | 8.4% |
| xAI: Grok Voice Transcribe 2.0 | 2.3% | 12.2% | 19.5% |
| OpenAI: GPT Transcribe | 3.3% | no speaker labels | no speaker labels |

OpenRouter comes first because Scribe v2 has the fewest errors when words and
speakers are counted together, which is what a meeting transcript needs.
OpenAI comes last because its model doesn't tell voices apart (see [Models
without times or speakers](#models-without-times-or-speakers-openai)); it
also makes the most errors in words and costs the most.

The order has a price. The audio passes through one more company, and parts of
10 minutes at most give a long call more seams, where someone who is silent
may come out as two speakers (see [Long recordings](#long-recordings)). xAI
costs about half as much as Scribe and can be chosen in Settings.

OpenRouter transcribes through its `/audio/transcriptions` endpoint with a
JSON body (base64 audio, `diarize`, and the provider's own option under
`provider.options`; the multipart form cannot carry `provider`). Its
speaker-labeling model is ElevenLabs Scribe v2: it answers in a fraction of
real time, so it is the fast choice for long calls with speakers. Deepgram
Nova-3 is listed as diarizing too but returned one speaker for two clearly
different voices through OpenRouter, and NVIDIA Nemotron diarizes on only one
of its endpoints, so neither is offered; any other model id can still be typed in,
and is then used without speaker labels (split tracks for recordings).

A transcription provider that is busy or down for a moment (HTTP 429 or 5xx, a
connection that broke off) is asked twice more, after the time it names in
`Retry-After`, since one failed part discards a long recording's other parts.
A spent quota comes as a 429 too and is not asked again. Running out of time
means a long part has to be shorter, so it is halved instead; what can't be
halved (a short recording, a part halved twice) is asked again then, and so is
a single line of speech, three times in all (`Transcriber::transcribe_line`).
Any error left after that stops the remaining requests and hands over to the
next candidate, "bad request" included: what one provider turns down (a
language, an option, a size) another may take. The same goes for notes: Claude,
for one, answers with a 400 when the account's spending limit is reached. A
refusal and a malformed answer hand over too. OpenRouter can also put an error inside a
200 answer; it counts as a failure, not as a recording without speech. The
provider that did the work and the failed attempts are recorded in
`meeting.json`.

## Notes

Templates are Markdown files with front matter; templates in
`<app data>/templates` replace built-ins with the same id. The id of a new one
ends in random characters, so none ever comes back: notes know by the id what
they were written from, and those of a deleted template would become the new
one's.

Two clients cover all providers: Anthropic Messages and OpenAI-compatible Chat
Completions (OpenAI, xAI, Gemini, OpenRouter, Ollama, LM Studio). An empty
answer is asked for once more.

### Kinds and versions

A meeting can have notes of every template, each in several versions, because
writing them again never replaces what was there (`offrecord_core::note_files`).

- **The main notes are `summary.md`** with `notes.json`: the newest version of
  the kind the meeting got first. It is where people, agents, search and older
  versions of Offrecord look, so it stays the summary of the meeting when
  somebody asks for its action items as well. Everything else is in `notes/`,
  two files per version, named by when and what:
  `2026-12-22 15.12.40 Key takeaways.md` and `.json`.
- **Some give up that place.** Those by the user's own instructions do it for
  any notes from a template (see below). Those of a template that isn't here,
  because it was deleted or is on another computer with the same library, can't
  be written again after a new transcript. So the notes that come by themselves
  take their place, but not others that somebody asks for.
- **Only the main notes name the meeting** (unless the user did). With several
  kinds the title would change with each.
- **A version tells about itself.** Its JSON says who wrote it, when and from
  what (`written`), and there is no list of versions elsewhere. One in
  `meeting.json` would be lost as soon as an older Offrecord saves that file:
  an agent's server that still runs after an update, or another computer with
  the same synced library. So notes can also be copied or removed in Finder, the
  two files of a version together: without its `.md` a version shows as it was
  written, without the user's changes. A `notes.json` from before versions has
  no `written`; `meeting.json` (`summary`) tells then. An older Offrecord that
  writes notes replaces the main ones, as it always did.
- **Told apart by time.** When a version was written is its id, which stays the
  same when it moves.
- **A change that stops half-way loses nothing.** New notes are complete in
  `notes/` before anything else happens, since they are paid for. Then the old
  main notes are copied there, and only then the new ones take `summary.md`
  (`settle`). So after a crash, on a full disk, or while another program holds
  `summary.md` open on Windows, a version is in both places at worst. It counts
  once, and the next change goes on from there. A unit test stops every kind of
  change at every file operation. What the user changed in `summary.md` by hand
  goes along, in the encoding their editor chose.
- **What isn't known isn't touched.** A file that can't be read just now (still
  in the cloud, no permission) doesn't pass for a missing one, and a copy of a
  version with another text, from another computer, is no copy: both stay as
  they are.
- **Deleting is for good**, not into the Trash: the files' names there would
  mean nothing, and the transcript can give notes again. After the main notes
  the next take their place: an earlier version of the same kind, or else the
  newest from a template, if possible one that is here, or else custom notes.
  While the next ones of the kind are being written, the place waits for them:
  others would have it for good. After the last ones the stage becomes
  `skipped`, so nothing writes notes again by itself, except after a new
  transcript.
- **Automatic notes** are of the main notes' template, also after the meeting
  is transcribed again, or else of the one in Settings (`note_files::usual`;
  the general notes if that template was deleted).
- **Search** looks in the newest version of each kind. A word that only an
  earlier version has would lead to notes without it. Opening what it found
  shows the kind with that line.
- **Which notes failed** is in `stages.summarize_from`, so the error shows
  where those notes would be and not over others. A card in the library says
  **Notes failed** only when there are no main notes, or those failed.

### Own instructions

**Custom notes…** in the list of kinds asks for notes in the user's own words.
They are for this meeting only, unless **Save as a template** is ticked. The
words are kept with the notes, so they can be changed and tried again, and
saved as a template once they turned out well: the notes become the first ones
of that template (`note_files::move_to_template`).

- All custom notes are one kind, however the words differ: changing them is
  how people get to what they want, and each try is a version. Two texts to
  keep side by side are what templates are for.
- They can be anything, such as an email. So they are the main notes only while
  there are no others, and then give up the place.
- The words don't get lost on the way. They are in `meeting.json`
  (`stages.unwritten`) from when they are sent until there are notes from them.
  Until then they stand after the versions as **Not written yet**, with **Try
  again** and **Delete**, also when other notes were written since. What was
  typed into the dialog and not sent is still there when it was closed by
  accident, or for a look at the transcript, until **Cancel** or until the app
  quits.
- The words are asked for like a template of the user's own, down to the same
  sentences around them (`notes::instruction`): saved as a template they go on
  giving the same. Unlike the built-in ones, both may name a language of their
  own, or ask for one text without the overview and the action items.
- Nothing in the request names Offrecord. A model that knew who asked put it
  into an email to a client, as the product the call was about.

### On the page

The list of kinds (`NotesPanel.tsx`, with its logic in `lib/notes.ts`) says
what there is of each. A kind without notes says so and offers to write it;
looking at a kind never writes it. The tab opens with the notes that a search
found, or else with what happened last: notes that are being written, that
failed (unless they would hide others behind an error), or that were written
last. From then on it stays with what the user reads or picks, also while they
look into the transcript and when other notes arrive, such as from another
computer. One kind is written at a time, and others can be read meanwhile. When
those fail while the page is open, a line says so and leads to the reason.

Several versions are rare, so nothing about them shows before the second one.
Then **‹ Version 2 of 2 ›** stands in one line with **Regenerate**, which makes
them. Below the notes it would move with their length, and comparing two
versions would mean scrolling each time. **Delete** is rarer still and stands at
the end of the notes, next to who wrote them and when. When the newest version
is older than the transcript, or than names read from the video, a line above
the notes says so.

## Usage and costs

Each finished transcription (one record for all its parts, from the provider
that finished), every answered notes request, empty, cut off, refused or
unusable answers included, and every answered request for speaker names from
the video becomes a `UsageRecord` (`offrecord_core::usage`): provider, model,
audio length or token counts, and a cost. Estimates count the recording's
length, not the overlap between parts (only the speech when it goes line by
line); parts a failed provider already transcribed are not counted. A model
that answers under a dated name costs what the one that was asked for does.
Costs are estimated from a dated price table
(`offrecord_core::pricing`). Where the provider reports the real cost, that is
used instead: OpenRouter does in every answer (`usage.cost`, for notes and for
each transcription part, overlaps included), xAI for notes and names
(`usage.cost_in_usd_ticks`). With the user's own provider key in OpenRouter,
`usage.cost` is only its fee, so the provider's bill from the details is added.
A cost some of the answers leave out is estimated for all of them. Thinking is
billed as output, but xAI and Gemini leave it out of `completion_tokens`, so
the output is what the total has beyond the prompt. Records are stored in the
meeting's `meeting.json` and appended to `<app data>/usage.jsonl`, so the
history survives deleting meetings. The **Usage and costs** screen aggregates
them by period, provider and meeting, and says there that sums are estimates
and the provider's invoice is the final word. A meeting's page shows its sums
without that remark: they come from the token counts the provider returned or
the length of the audio, and some are the real cost. A request to a model whose
price isn't in the table reads "price unknown" there, not $0. An optional
monthly budget pauses automatic transcription and notes once reached (a switch
in the budget dialog, on by default); manual runs still work.

Periods and the spend per day count calendar days of the system time zone,
read afresh each time (a laptop changes zones on arrival):
"Last 7 days" starts at midnight six days before today, which after a change of
the clocks is not 144 hours ago, and a day the clocks skip midnight on starts
when they jump.

## Storage

The meeting page shows how much space the meeting takes next to its length:
its folder without the temporary files of a running job, with the video's part
in the tooltip (`storage::meeting_size`). **Settings → Storage** has the total
of the library.

Videos take most of the library's space. **Keep audio only**
(`offrecord_core::storage`) extracts the video's sound into an `.m4a` file
(copied without re-encoding when it is AAC), checks that it is as long as the
video, points `meeting.json` at it and records `video_removed`; the app then
moves the video to the Trash and removes the frames a review of names kept.
Transcript, notes, separate tracks and thumbnail
stay. It runs for one meeting, for every recording older than a chosen age, or
automatically a few times a day (off by default). An import is as old as the
time it was added, when that is later than its date: a call from last year
imported today keeps its video as long as one recorded today, rather than
losing it at the next automatic run. The meeting is marked busy
meanwhile, so no transcription reads a file that is being replaced.

A video that the Trash doesn't take stays in the meeting's folder, although
the meeting no longer uses it. Nothing extra is recorded about that: a meeting
has a leftover video while the file that `video_removed` names is still there
(`storage::left_video`), so one that the user deletes by hand, or puts back
from the Trash, is seen for what it is. Since the app may delete this file for
good, `meeting.json` alone is not enough: the name has to be that of a plain
file in the folder, not a path or a link, the file has to be the size the video
had, and the meeting's audio has to be there in another file. Without the audio
the video is the only recording left, and the app doesn't offer to delete it.
For the same reason the new audio is flushed to the disk before the video goes
anywhere. Leftover videos count as video in the sizes above. "The Trash" below
says how the user gets rid of them.

### The Trash

**Move to Trash** sends a meeting's whole folder to the system Trash through
`crates/offrecord-trash`: `NSFileManager` on macOS, GIO on Linux, the Shell's
Recycle Bin on Windows.

- **It never deletes.** What the Trash can't take stays where it is, and the
  answer says why: the disk has no Trash (most network folders on macOS and
  Windows, shared memory on Linux, a Recycle Bin the user turned off), it is
  too big for the Recycle Bin (or its path is too long), or anything else, such
  as a file in use.
- **Then the user decides.** In the first two cases trying again can't help, so
  the app offers to delete the meeting permanently and says that nothing
  brings it back (`delete_meeting_permanently`). Otherwise a library on a
  network drive would keep every meeting forever. Other errors are only shown:
  the Trash may well take the meeting a minute later. The button for it works
  only after a second, because it takes the place of **Move to Trash** and a
  double click must not reach it (`TrashDialog` in the UI, the same for
  meetings and videos).
- **Videos the same way.** **Keep audio only** saves the audio first and then
  asks about the video the Trash can't take. Whoever keeps it sees **Video still
  in folder** on the meeting's page and finds **Delete video** in its **⋯** menu.
  **Settings → Storage** offers it for all leftover videos at once. Both try the
  Trash again before they offer to delete permanently: the file may have been in
  use, or the library may have moved to a disk that has a Trash. Only the videos
  the user was asked about are deleted, by the ids of their meetings, because an
  automatic run can leave more while the question is open. A video that somebody
  deleted meanwhile is reported as gone, not as one that stayed. Of a meeting
  folder copied outside the app only the one in the index is listed, because an
  id leads to one folder.
- **Never without an answer.** Keeping audio only for many recordings, by hand
  or automatically, deletes nothing permanently. It leaves the videos and
  Settings → Storage shows them.
- **Only this meeting, and whole.** The folder has to say in `meeting.json`
  that it is the meeting (the index can be behind when folders were renamed
  outside the app). The meeting is marked busy meanwhile, so no job starts on it
  and no update restarts the app. Deleting permanently refuses a folder that is
  a link, since its files are somewhere else, and deletes `meeting.json` last,
  so a meeting that can't be deleted whole stays in the library, where the user
  can try again.
- **Our own code, not a crate.** The `trash` crate did this until its author
  archived it (5.4.2, December 2026). No crate that is maintained and used was
  there to replace it, and the one that came closest deletes for good what
  Windows can't recycle. macOS and Linux need a single safe call to libraries
  the app has anyway. Windows needs COM, hence `unsafe` in a crate of its own,
  where the exception covers one small file.
- **`ITransferSource::RecycleItem`** on Windows, because it can only recycle.
  The better known `IFileOperation::DeleteItem` deletes from a network folder
  without a question.
- **GIO never copies between disks**, unlike the `trash` crate: a disk where
  it can't make a Trash counts as having none, as in the file managers.
- **NSFileManager, not Finder** on macOS: see "Hardened runtime".

## Menu bar

The app keeps running in the menu bar (the tray on Windows and Linux).
Closing the window hides it and removes the Dock icon (macOS accessory
activation policy); the menu bar icon reopens it and links to import, usage
and settings. "Open at login" starts it hidden (`--background`). macOS draws
the idle icon in the menu bar's color (a template image); Windows and Linux
show it as it is, on light and dark panels alike, so there it is a mid gray.
Opening Offrecord again shows the running copy: macOS does that itself, and
on Windows and Linux `tauri-plugin-single-instance` makes the second copy
hand over and quit, so two copies never finalize the same staging folder.
Only release builds do: a development build has the same identifier and
would hand over to an installed release instead of starting. A Windows
update ends the process from the updater, past Tauri's exit, so the app
cleans up first (`on_before_exit`): the tray icon goes, the lock is freed.

While anything records (a desktop call or the extension), the icon turns
red. On macOS (and Linux panels that show tray labels) the running time shows
next to it, in the system font with digits of equal width
(`offrecord_capture::steady_status_item`) so the item does not shift every
second; Windows has no tray labels, so there it shows only in the menu's
status line, which runs the same time everywhere. While a desktop app is in a
call the menu offers **Record Zoom Call** (or Teams, Webex…), which becomes
**Stop Recording Zoom Call** while it records, with **Show Recording
Controls**, an item added only while recording.

## ffmpeg

Offrecord reads, converts and writes all audio and video by running `ffmpeg`
and `ffprobe` (`offrecord_core::ffmpeg`). Installing them used to be the
hardest step of the setup: a command in Terminal, and on Intel Macs and older
macOS no ready-made package at all. The macOS app and the Windows installer
bring their own.

- **Where it is looked up.** `OFFRECORD_FFMPEG` and `OFFRECORD_FFPROBE`
  first, then `<app data>/bin`, then next to the app, where releases for macOS
  and Windows have theirs, then `PATH` and the folders of package managers. So
  a release runs with the ffmpeg it was tested with, whatever else is on the
  computer, and anyone can still choose another one.
- **License: LGPL 2.1, without x264.** Offrecord is MIT and runs ffmpeg as a
  separate program, so either license would leave the app's own alone. But a
  build with x264 is under the GPL as a whole, and an H.264 encoder of our own
  brings the format's patents with it, while the systems' encoders are the
  systems' business. macOS (VideoToolbox) and Windows (Media Foundation) both
  have one, and it is rarely needed: Chrome and the desktop recorder record
  H.264 already, so it is mostly imports in other formats that are encoded
  again. The price:
  the N editions of Windows without the Media Feature Pack can't convert such
  a file, and it stays as imported; at the same size, x264 looks somewhat
  better than Windows' encoder.
- **What the license asks for.** The text and the notices are in the app
  (`licenses/ffmpeg.txt`, and Settings → About names FFmpeg), with those of
  the files inside FFmpeg and of the MinGW-w64 runtime that ask for it. Every
  release carries `Offrecord_<version>_ffmpeg-sources.tar`: the unchanged
  sources of FFmpeg, libopus and dav1d with the script that builds them. The
  script stops when a file it compiled says it is under the GPL. Three files
  for Apple silicon do in 9.1, by a mistake that their authors corrected
  afterwards; the script names them, and they can go from there with the first
  FFmpeg release that has both corrections.
- **Built by us from pinned sources** (`scripts/build-ffmpeg.sh`), by version
  and SHA-256. Ready-made builds are several times larger, change under the
  same address or come from one person's site, and none for macOS was both LGPL
  and universal. The release builds it anew each time, in steps without
  secrets; CI keeps the result until the script changes. Not pinned are the
  compilers (Xcode's; Ubuntu 24.04's MinGW-w64, whose small runtime goes into
  the Windows programs): they come from Apple and Ubuntu as those ship them.
- **Only what the app uses.** ffmpeg is configured from nothing: the import
  formats and the codecs usually found in them, and the few formats the app
  writes. The rest of its decoders, for games, broadcast and long-gone cameras,
  would double the size, and a file from a stranger could reach all that code.
  No network protocols either. Two libraries go in: libopus (ffmpeg's own Opus
  encoder is experimental) and dav1d (ffmpeg's own AV1 decoder needs hardware
  for it, and OBS records AV1). `tests/formats.rs` takes a file of each format
  through an import, so a format missing from the lists fails there.
- **macOS:** universal, for macOS 13 or later, in `Contents/MacOS` next to the
  other helpers and signed like them. **Windows:** x64, built with MinGW-w64
  on Linux, because ffmpeg's configure takes many minutes on Windows; one file
  each, without DLLs. An update can meet a running ffmpeg there: it goes on for
  a while after Offrecord quits, and Windows doesn't replace a running program.
  The installer renames it first (`installer-hooks.nsh`), once Offrecord itself
  has quit.
- **Linux keeps the distribution's ffmpeg.** The `.deb` depends on it, so it is
  installed along and gets security updates with the system. The AppImage
  doesn't bring one either: Linux has no H.264 encoder of its own that an LGPL
  build could use, so ours would do less than the distribution's, and people
  who use AppImages have a package manager.
- **Size.** The macOS download and update grow from 21 to 44 MB, the Windows
  installer from 7.7 to 18.5 MB. Updates carry the whole app, so each one is
  that much larger. Most of it is there twice (two programs, on macOS for two
  architectures). Sharing it through libraries would save almost half of that,
  for one more thing to sign, load and get wrong.
- **Security updates are ours now** on macOS and Windows: a fixed ffmpeg
  reaches people with a release of Offrecord (docs/development.md, "Offrecord's
  own ffmpeg").

Development builds have none of this and use the ffmpeg on `PATH`:
`tauri.ffmpeg.conf.json` adds it to the bundle, and only the release scripts
use that file.

## Releases and updates

Releases are built by `.github/workflows/release.yml` from a version tag,
one job per platform and a last one that puts them together:

- **macOS** (`scripts/release-macos.sh`): one universal app (Apple silicon
  and Intel) signed with a Developer ID certificate, notarized by Apple with
  the ticket stapled, in a disk image that is notarized too. Every release is
  signed with the same certificate, so updates keep the app's identity: macOS
  keeps its permissions and the keychain keeps trusting it (see API keys
  above).
- **Windows** (`scripts/release-windows.sh`): an NSIS installer for the
  current user, into `%LOCALAPPDATA%\Offrecord`, without administrator
  rights, so updates never ask for them either. It is code-signed with Azure
  Artifact Signing when the workflow has its secrets: the bundler calls
  `scripts/sign-windows.ps1` for the helpers, ffmpeg, the app, the uninstaller and
  the installer, before the update signature is made. Without them it is
  unsigned and SmartScreen warns once per download; updates are protected by
  the updater key either way.
- **Linux** (`scripts/release-linux.sh`): an AppImage, which runs on any
  distribution with a glibc at least as new as Ubuntu 22.04's (the build
  machine) and carries its libraries, the tray's included; and a `.deb` that
  depends on ffmpeg and the system's WebKitGTK. Neither is signed beyond the
  updater signature: Linux has no equivalent of SmartScreen or Gatekeeper.
- **What works where.** The library, import, transcription, notes, search,
  usage, the MCP server and recording calls in Chrome through the extension
  and the native host work on all three. Recording calls in desktop apps is
  macOS only: `offrecord-capture` compiles to stubs elsewhere, and Settings →
  Calls says so. Windows would need WASAPI process loopback and Linux
  PipeWire (ROADMAP).

- **Hardened runtime.** Notarization requires it. Every executable in the
  bundle (the app, `offrecord-host`, `offrecord-mcp`, `ffmpeg`, `ffprobe`) is signed with it and
  with `src-tauri/Entitlements.plist`, which grants audio input and nothing
  else: a hardened app records silence from the microphone without it.
  ScreenCaptureKit and the process tap need only their permissions. The app
  sends no Apple Events: the Trash is used through NSFileManager, because
  asking Finder needs another entitlement and an "Offrecord wants to control
  Finder" prompt. `scripts/sign-dev-app.sh` signs test builds the same way,
  so they are allowed exactly what a release is.
- **The disk image** is laid out by dmgbuild (`scripts/dmg/`): the app on
  the left, an Applications shortcut on the right, an arrow and "Drag
  Offrecord to Applications" on a flat background drawn in code
  (`background.swift`), and the app's icon on the mounted disk. dmgbuild
  writes the window's settings into the image itself; the bundler's own disk
  image arranges its window through Finder scripting, which CI skips, so it
  came out as a bare folder. dmgbuild runs without the secrets in its
  environment and with the signing keychain locked; the script checks the
  app inside the image, then signs, notarizes and staples the image. In CI
  the certificate sits in a keychain of the script's own for that time, so
  both the bundler and codesign can sign with it.
- **Move to Applications.** Opened straight from the disk image, or from the
  read-only copy macOS makes of a fresh download (App Translocation),
  Offrecord can't update itself and is gone with the disk. At launch from
  such a place it offers to move itself to Applications
  (`src-tauri/src/applications.rs`): it copies itself there under a hidden
  name, and only once the copy is complete sends the copy already there to
  the Trash (as Finder's Replace does) and renames its own into place, so a
  failed copy changes nothing. It drops the quarantine flag the user already
  went past, quits, opens the new copy once the old process is gone and
  ejects the disk image.
- **Secrets apart from the build.** Each platform job compiles in one step
  and signs in the next, so dependencies' build scripts never see the keys.
  The macOS script checks that every executable has the hardened runtime,
  the Developer ID signature, a secure timestamp and both architectures, and
  that Gatekeeper accepts the app and the disk image as notarized. The Linux
  script unpacks the AppImage and the `.deb` and checks the helpers, the
  extension, the ffmpeg dependency and the package type the bundler writes
  into the executable (the updater reads it to choose how to install); the
  Windows script checks the Authenticode signatures when it signs. The last
  job checks every update file against the public key in tauri.conf.json and
  the version, writes `latest.json` (`scripts/release-manifest.sh`) and
  creates the release, which stays a draft until a maintainer publishes it.
  If any platform fails, there is no release: a release without one platform
  would leave that platform's installed apps on the old version without
  anyone noticing.
- **Dry runs.** A pull request that touches the release runs the workflow
  without secrets: Windows and Linux are built, packaged and their updates
  signed with a throwaway key made for the run, and `latest.json` is written
  and kept as an artifact. macOS is left out (it can't be packaged without
  the Apple certificate).
- **Updates** (`tauri-plugin-updater`, `src-tauri/src/updates.rs`). A release
  carries `latest.json` (version, and a URL and signature per platform:
  `darwin-aarch64` and `darwin-x86_64` share the universal archive,
  `windows-x86_64` is the installer, `linux-x86_64` the AppImage and
  `linux-x86_64-deb` the `.deb`; the updater looks for
  `<os>-<arch>-<package>` first, so only a `.deb` install gets the `.deb`). The app reads it
  from `releases/latest/download/latest.json`, which GitHub serves from the
  newest published full release, so pre-releases reach only testers
  (`OFFRECORD_UPDATE_URL` points an app at one). The archive is verified with
  the public key in tauri.conf.json, and `requireSignedVersion` rejects an
  archive signed for another version than `latest.json` announces, so a
  tampered manifest cannot install an older release. Checks run half a
  minute after launch, then daily (an hour later after a failure), while
  `config.json` → `check_for_updates` is on; Settings →
  About and Offrecord → **Check for Updates…** in the app menu check on
  demand. [PRIVACY.md](PRIVACY.md) says what GitHub sees. A new version
  downloads in the background and is installed by a restart, never during a
  recording. Every place that shows the update follows the same phase
  (`updates::Phase`, sent as `update-changed`): Settings → About; a card at
  the bottom of the sidebar while it downloads (with its percent) and once it
  is ready (Restart to update), but not for checks, which run daily and
  mostly find nothing; and the item under About Offrecord in the macOS app
  menu, which reads Check for Updates…, Checking for Updates…, Downloading
  Update…, Restart to Update or Installing Update…. It installs when the
  user picks **Restart to Update** (the sidebar, About, the app menu or the
  menu bar menu), or, with `install_updates` on (the default, as in most apps;
  it needs automatic checks on), at
  the first quiet moment: no call going on (its prompt would come back after a
  restart), nothing recorded, imported, saved or processed, no window open, and
  an app folder the user can write to (an automatic update must never ask for
  an administrator password). A restart keeps the launch arguments but not the
  window, so a marker file says whether to show it again (ignored after ten
  minutes, so an install that never restarted doesn't hide the window at the
  user's next launch). How the new version replaces the old one depends on
  the package, which the bundler writes into the executable:
  - macOS: the archive replaces Offrecord.app, then Offrecord restarts. The
    updater swaps the bundle for the new one, so both Offrecord.app and the
    folder holding it must be writable; where they aren't (an Offrecord.app
    another user installed, say), the swap needs an administrator password.
    Write access is asked of the system (`access`), not tried, so nothing is
    written into /Applications to find out.
  - Windows: the downloaded installer runs in passive mode (a progress bar,
    no questions), closes Offrecord, replaces the files in the install
    folder and starts the new version with the same arguments. The marker is
    written before, since Offrecord never gets to restart itself.
  - Linux AppImage: the new AppImage is written over the old file (moved
    aside first, so a failed write puts it back), then Offrecord restarts
    from the same path. Its folder must be writable.
  - Linux `.deb`: dpkg installs it as root through `pkexec`, which asks for
    the user's password, so it never installs by itself: Settings → About
    says so and waits for **Restart to update**. Downloads and
  updates need a public repository: GitHub serves release files without
  sign-in only then (a private repository still builds releases, for its
  members to download).
- **Builds from source don't update.** Only the release workflow compiles
  with `OFFRECORD_UPDATES=1`. Otherwise a build someone made, and maybe signed
  with their own certificate, would replace itself with ours and lose its
  macOS permissions with the change of signature.
- **One version.** `[workspace.package] version` in Cargo.toml is the app's
  version (tauri.conf.json has none), and the tag must be `v<version>`. The
  Chrome extension ships inside the app and takes it too (`wxt.config.ts`):
  Chrome's `version` holds only numbers (0.2.0), `version_name` the whole
  (0.2.0-rc.1). Inside a pre-release's `.deb` the version is `0.2.0~rc.1`:
  Debian sorts `0.2.0-rc.1` after `0.2.0`, and apt would call the final
  release a downgrade. Tauri can't write another version there, so
  `scripts/release-linux.sh` packs that package again and signs it again.

## MCP

`offrecord-mcp` is a stdio server that opens the index read-only per call
(and for writing only to re-index meetings whose tags it changed), so it
works while the app is closed. Tools: `list_recordings`, `list_tags`,
`get_recording`, `get_transcript`, `search_transcripts`, `get_recording_files`,
`add_tags` and `remove_tags`. `list_recordings` and `search_transcripts` take
a `tag`, so an agent can work with one client's or one project's meetings. A
new index schema (tags came with schema 2, the naming stage with schema 3) is
built by the app at its next launch; until then the server says to open the
app.

Tags are the one thing the server changes: an agent asked to "tag every Acme
call" should not need the user to click through them. Everything else stays
read-only, and the tools say so in their MCP annotations (`readOnlyHint` on
the readers; `add_tags` additive, `remove_tags` destructive, both idempotent),
so clients that ask before a change ask only for these two.

- `add_tags` and `remove_tags` take up to 500 meeting ids and 20 tags, with
  the app's rules (`offrecord_core::tags`): cleaned-up names, any case, the
  library's spelling for a tag it has. Each meeting's `meeting.json` is
  rewritten only if its tags change; the result lists each meeting's tags
  after the change, ids that match no meeting and meetings it could not
  update (one unreadable `meeting.json` doesn't stop the rest or hide what
  changed).
- The server then re-indexes those meetings through `index::open_for_update`,
  which opens an index of the current schema for writing and never creates
  or migrates one, so `list_recordings` with that tag finds them at once.
  Without such an index the result says the app catches up at its next
  launch. The app's library watcher notices the changed files within 5
  seconds either way and refreshes the library.
- Tool calls run concurrently (agents send several at once), so tag edits
  take turns within the server: a new tag sent in two spellings gets one.
  Edits by the app at the same moment are kept too, because both change
  `meeting.json` through `Meeting::update` ([Library](#library)).
- The tools the Claude extension's install window lists come from
  `offrecord_core::mcp_tools`, which a test keeps equal to the tools served.

**Long transcripts come in parts** (`parts.rs`). Apps limit a tool's answer:
Codex and ChatGPT cut it at about 10,000 tokens by default, Claude Code moves
more than 50,000 characters to a file. A 90-minute call in Russian is over
that, and to the agent a cut answer looks like the whole meeting. So an answer
has at most 32,000 bytes (Codex counts a token per 4 bytes), and says before
and after the text that it is a part and how to get the next one. Parts
continue by line number (`from_line`), not by time, because several lines can
share a second. Search takes one meeting (or a tag) and the lines around a hit, so a
question about a detail doesn't need the transcript at all; its answer has the
same limit (very long lines are cut in it) and says when there is more. No hits
in a meeting without a transcript is an error, because an empty answer reads as
"it was not said". These are parameters rather than new
tools: the more tools, the more often an agent picks the wrong one.

Besides tags, the server writes one thing, once per start:
`mcp-clients/<name>.json` in the
app data folder (`offrecord_core::mcp_clients`) with the name and version the
app sends, the server's path and the time. They come with `initialize`, or
with the request for the tools in protocol 2026-07-28, which has no
`initialize`. An app update that moves or
reformats its config leaves Offrecord's entry in a file nothing reads, and
only the app starting the server proves the connection works, so Settings →
Agents shows "Last loaded 2 hours ago" for a connected app (and the restart
it needs until then). One file per name, so apps starting the server at once
don't overwrite each other. Names are matched to rows by part (`claude-code`,
`claude`, `codex`/`chatgpt`/`openai`, `cursor`; Claude Desktop sends
`claude-ai` and `local-agent-mode-Offrecord`), and only starts of the current
server path count, so an old install doesn't vouch for a new entry. Connect
and Remove forget the app's record for the same reason.

Stdio rather than a local HTTP server: the agent starts the binary itself, so
there is no port, no access token to keep secret and nothing to switch on, and
it works while Offrecord is closed.

**Connecting Claude Desktop** (`claude_extension.rs`). Connect writes an
extension, `Offrecord.mcpb`, and opens it in Claude, which shows our name and
icon and asks to install it. A server listed in Claude's config file would
show as an unnamed "Local dev" entry instead (Claude ignores the icons a
server sends, [claude-ai-mcp#152](https://github.com/anthropics/claude-ai-mcp/issues/152)),
need a restart, and mean editing Claude's settings. The extension has no copy
of the server: its command is the path of the installed `offrecord-mcp`, which
updates with the app. Claude builds the extension's id from its author and
name, so those stay the same or a second extension appears.

Whether it is installed, switched on and starts the current path comes from
Claude's data folder (`Claude Extensions/<id>/manifest.json` and
`Claude Extensions Settings/<id>.json`); the row checks every two seconds
while the install window is open. Offrecord doesn't write there: removing and
switching happen in Claude. The config file is the fallback under "Set it up
by hand" (an organization can block extensions, and Linux uses it at once).
An entry there next to the extension makes Claude list Offrecord twice, so
the row offers to remove it.

**Connecting the other apps** (`agents.rs`, Settings → Agents). Codex and
Cursor read MCP servers from a config file at startup. The ChatGPT desktop
app, the Codex CLI and the IDE extension share `~/.codex/config.toml`, so one
row covers them. **Connect** adds the `offrecord` entry to that file
(`~/.codex/config.toml`, `~/.cursor/mcp.json`) and the row says what restart
the app needs. The same file holds each app's own settings, so the edit:

- changes only the `offrecord` entry: JSON values are kept as raw text in key
  order (`IndexMap` of `RawValue`), TOML through `toml_edit`;
- refuses a file it can't parse and shows the error with Show file;
- checks that the new text parses and lists the server before replacing the
  file, and reads the file back afterwards;
- writes through a symlink (dotfiles setups) and keeps the file's permissions
  (`fsutil::write_atomic_keeping_mode`; the library's `write_atomic` doesn't,
  because a shared or mounted drive may refuse that).

ChatGPT's MCPs page switches a server off with `enabled = false` in the entry;
the row then says so and offers to turn it on.

Connect also refuses when the app's config folder doesn't exist: the app isn't
installed, or a newer version keeps its settings elsewhere, and a new file
there would show "Connected" for a file nothing reads. Whenever Offrecord can't
connect (not found, a file it can't parse or write), the row says so and opens
steps to do it by hand; every connected row offers them too ("Not showing
up?"). The steps go through each app's own way, which survives a moved config:
Claude's Extensions page, `codex mcp add`, and Cursor's install link
(`cursor://anysphere.cursor-deeplink/mcp/install`, opened from Rust so the
webview's URL permissions stay at http and https).

Claude Desktop rewrites its config while running and keeps the entry.
Claude Code rewrites `~/.claude.json` constantly, so the app only reads it and
gives `claude mcp add --scope user …`, which goes through Claude Code's own
locking; user scope makes the server work in every project and in the Claude
app's Code tab. Every row shows whether the app lists the server with the
current path ("Update" when it points at another copy), re-read when the
window gets focus so a command run in Terminal shows up.

**Any other app** gets a prompt (`setupPrompt` in `src/lib/agents.ts`): the
server's data and the task to add it. Each app keeps MCP servers in its own
place and format, and they change; its agent knows them or can look them up,
while a list of ours would go stale. The prompt says that the server is
already installed, so the agent doesn't look for a package with this name and
run someone else's code, and to add it for all projects, because many command
line tools add it to the current folder only. The settings to paste by hand
are under "Set it up by hand", closed like in the other rows.

Offrecord can't read such an app's config, so the server's record of who
started it is the only sign that the prompt worked. Names that match no row are
listed under Other apps ("Last loaded by gemini-cli just now"): the title the
app sends, or its name without a `-client` ending. They stay for 30 days after
the last start, because nothing tells that Offrecord was removed there.

## UI

- Flat: no shadows, gradients or 3D; 1px borders and surface colors separate areas.
- Neutral zinc palette with a monochrome accent; red marks recording
  (`--record`), and a darker red (`--danger`) marks errors and destructive
  actions.
- Light, dark and system themes.
- **Back** shows the library as it was left: the search and the scroll position
  (`lib/place.ts`). The card that was opened comes back to the same height on
  the screen, so a call that was saved meanwhile doesn't push it away. The
  router keeps this for every page it can go back to; choosing a list in the
  sidebar opens it from the top.
- Inter Variable for Latin, Cyrillic, Greek and Vietnamese, falling back to system
  fonts for CJK, Arabic, Hebrew, Devanagari, Thai and others; tabular numbers for
  timestamps.
- Icons: Lucide. Components: the app's own (`src/components/ui.tsx`), on Radix
  primitives and Tailwind; third-party UI code must be MIT (see
  [CONTRIBUTING.md](../CONTRIBUTING.md)).
- A class passed to one of these components wins over its default:
  `<Input className="h-7">` is 28px high. They join classes with
  `tailwind-merge`; without it both classes stay and the order of Tailwind's
  stylesheet picks one (`h-8` over `h-7`, `w-full` over `w-44`). Defaults in a
  lower CSS layer would work too, but only for the classes moved there, away
  from the component and out of reach of unit tests. A field and a select in
  one row take the same height class.
- Focus. Buttons and other controls get a 2px ring with a gap, from the
  keyboard only. Text fields, which are focused by a click too, get a lighter
  sign instead: the 1px border darkens and a flat 3px ring at 10% of the text
  color grows out of it in 150 ms. A field its container already frames (the
  tag picker's search line) has neither, and text edited where it stands has
  none. The keyboard ring lives in Tailwind's base layer so that these
  components' own focus styles win over it.
- Text people rename where it is shown (a meeting's title) becomes the field
  in place: the same type at the same position, selected, so nothing around
  it moves. A text cursor on hover says it can be edited; no pencil. Enter or
  a click elsewhere saves, and so does leaving the page; Escape keeps the old
  text. Only a change the user typed is saved, so an untouched field doesn't
  undo a title the notes gave the meeting meanwhile. Switching to another app
  leaves the field open, and the Enter that ends an input method's composition
  belongs to it, not to the field.
