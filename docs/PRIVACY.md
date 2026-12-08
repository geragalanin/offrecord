# Privacy

Offrecord has no servers and no telemetry.

## What stays on your computer

- Recordings, transcripts, notes and metadata, in the library folder you choose.
- The search index and app settings, in the app data folder.
- API keys, in your operating system's keychain.

## What leaves your computer

Only when processing is enabled, and only to the providers you configure with
your own API keys:

- **Speech-to-text:** the meeting audio is sent to the selected provider
  (for example xAI, OpenAI, or OpenRouter, which passes it to the model's own
  provider such as ElevenLabs or Deepgram).
- **Notes:** the transcript is sent to the selected language model provider
  (for example Anthropic, OpenAI, xAI, Gemini, OpenRouter) or to a local model
  (Ollama, LM Studio), in which case nothing leaves your computer.

Each provider's own data policy applies to what you send them.

## Update checks

Offrecord downloaded from GitHub Releases asks GitHub (github.com and its
download servers) whether a new version is out, at launch and once a day,
and downloads new versions from there, on macOS, Windows and Linux alike.
These requests carry nothing about you, your computer or your recordings;
like any download, GitHub sees your IP address. Turn off **Settings → About → Check
for updates automatically** to stop the checks: **Check for updates** then
asks only when you click it. Copies built from source never check.

## Microphone and muting

On Google Meet and Microsoft Teams pages the extension records your microphone
only while you are unmuted. If Offrecord cannot read the mute state, it does
not record your microphone and shows "mic off" next to the timer. On any other
tab there is no mute button to follow, so the microphone (if you include it) is
recorded the whole time; the extension says so before you start.

Calls in desktop apps (Microsoft Teams and others) are different: Offrecord
cannot read the app's mute button, so it records your microphone for the
whole call, including while you are muted, and says so in the recording
prompt and in Settings → Calls. Turn off **Record my microphone** there to
record only the other participants.

Video of a desktop call contains only the call window, never the rest of your
screen. Settings → Calls → Video or audio records any service as audio only.

Offrecord only records a desktop call after you click **Record**. Detecting a call reads which apps use the microphone; it records
nothing.

## Recording consent

Recording laws differ by country and state; many require consent from everyone
on the call. Offrecord always shows a recording indicator on the Meet or Teams page, and the
recording time in the menu bar while it records a desktop call app. You
are responsible for informing participants and obtaining consent where required.
