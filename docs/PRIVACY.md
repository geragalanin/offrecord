# Privacy

Offrecord has no servers and no telemetry.

## What stays on your computer

- Recordings, transcripts, notes and metadata, in the library folder you choose.
- The search index, app settings, the usage history (with meeting titles),
  logs, recordings in progress and a waveform cache, in the app data folder.
- API keys, in your operating system's keychain.
- Which AI apps started the MCP server and when (the app's name and version),
  in the app data folder, so Settings → Agents can show that a connection
  works.
- Frames of a video whose speaker names wait for your review, in the app data
  folder, until you apply the review or remove the video.
- Deleted meetings, and videos removed by **Keep audio only**, go to the
  system Trash, so they stay on your computer until you empty it. When the
  Trash can't take a meeting or a video (many network drives have none),
  Offrecord asks before it deletes it permanently. Until you say yes, the video
  stays in the meeting's folder, also after the automatic rule kept only the
  audio. Notes you delete are gone at once.

## What leaves your computer

Only to the providers you have API keys for. Once you add a key, new
recordings and imports are transcribed and summarized automatically (both on
by default; Settings → General turns them off). Each step goes to the
provider you chose, or under **Auto** to the first one you have a key for
(audio: OpenRouter, xAI, OpenAI; transcripts: Anthropic, OpenAI, xAI, Gemini,
OpenRouter). If it fails, the audio or transcript goes to the next provider
you have a key for, unless you turn off **Use another provider if this one
fails** (Settings → Transcription and Settings → AI notes).

- **Speech-to-text:** the meeting audio is sent to the provider (for example
  xAI, OpenAI, or OpenRouter, which passes it to the model's own provider such
  as ElevenLabs).
- **Notes:** the transcript, with the meeting's title, date and participant
  names, and the template or your own instructions are sent to the language
  model provider (for example Anthropic, OpenAI, xAI, Gemini, or OpenRouter,
  which passes them to the model it picks) or to a local model (Ollama, LM
  Studio). A local model keeps the notes on your computer only while fallback
  is off or no cloud keys are saved.
- **Speaker names from the video:** after a video meeting is transcribed,
  still frames of the video, taken while someone talks, go to the same
  provider as the notes (and in the same order when one fails), with the
  participant names the call page listed: 24 at most, and once up to 36 more
  when those don't show who talks. The frames show what the video
  shows: people's faces and names, and a shared screen if one was on.
  Offrecord keeps only the names read, except for a meeting whose names you
  review before they apply (an older meeting, or **Name from video**): up to
  three frames per speaker stay in the app data folder, to show you
  where each name was read, until you apply the review, or the video is
  removed, or the meeting is transcribed again or deleted. Turn off **Settings → General → Name
  speakers from the video** to send no frames from new recordings.

Each provider's own data policy applies to what you send them.

- **AI agents (MCP):** apps you connect in Settings → Agents (Claude,
  ChatGPT and Codex, Cursor and others) can search and read your meetings,
  add or remove their tags, and send what they read to their own model
  provider. Offrecord's server sends nothing itself.

## Update checks

Offrecord downloaded from GitHub Releases asks GitHub (github.com and its
download servers) whether a new version is out, half a minute after launch and
then once a day, and downloads new versions from there, on macOS, Windows and
Linux alike. These requests carry nothing about you, your computer or your
recordings; like any download, GitHub sees your IP address. Turn off
**Settings → About → Check for updates automatically** to stop the checks:
**Check for updates** then asks only when you click it. Copies built from
source never check.

## Microphone and muting

On Google Meet and Microsoft Teams pages the extension records your microphone
only while you are unmuted. It reads the mute button once a second, so up to
about a second after you mute can still be recorded. If Offrecord cannot read
the mute state, it does not record your microphone. Whenever your voice is not
being recorded, "mic off" stands next to the timer on the call page. On any
other tab there is no mute button to follow, so the microphone (if you include
it) is recorded the whole time; the extension says so before you start.

Calls in desktop apps (Zoom, Microsoft Teams and others) are different: Offrecord
cannot read the app's mute button, so it records your microphone for the
whole call, including while you are muted, and says so in the recording
prompt and in Settings → Calls. Turn off **Record my microphone** there to
record only the other participants.

Video of a desktop call contains only the call window, never the rest of your
screen. Settings → Calls → Video or audio records any service as audio only.

Offrecord only records a desktop call after you click **Record**. Detecting a
call reads which apps use the microphone and, during a call, which windows the
call app has open (their size, whether they are on screen and have a title, not
what they show), so that the recording gets the right one; it records nothing.

## Recording consent

Recording laws differ by country and state; many require consent from everyone
on the call. Offrecord always shows a recording indicator on the Meet or Teams
page, and a red menu bar icon (the tray icon on Windows and Linux) while
anything records, Chrome tabs included. These indicators are only on your
screen: other participants see nothing from Offrecord. You are responsible for
informing participants and obtaining consent where required.
