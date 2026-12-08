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
  (for example xAI or OpenAI).
- **Notes:** the transcript is sent to the selected language model provider
  (for example Anthropic, OpenAI, xAI, Gemini, OpenRouter) or to a local model
  (Ollama, LM Studio), in which case nothing leaves your computer.

Each provider's own data policy applies to what you send them.

## Microphone and muting

The extension records your microphone only while you are unmuted in Google
Meet. If Offrecord cannot read Meet's mute state, it does not record your
microphone and tells you so.

Calls in desktop apps (Microsoft Teams and others) are different: Offrecord
cannot read the app's mute button, so it records your microphone for the
whole call, including while you are muted, and says so in the recording
prompt and in Settings → Calls. Turn off **Record my microphone** there to
record only the other participants.

Video of a desktop call contains only the call window, never the rest of your
screen, and can be turned off in Settings → Calls.

Offrecord only records a desktop call after you click **Record**. Detecting a call reads which apps use the microphone; it records
nothing.

## Recording consent

Recording laws differ by country and state; many require consent from everyone
on the call. Offrecord always shows a recording indicator on the Meet page, and a floating
indicator while it records a desktop call app. You
are responsible for informing participants and obtaining consent where required.
