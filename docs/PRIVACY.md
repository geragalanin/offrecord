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

## Recording consent

Recording laws differ by country and state; many require consent from everyone
on the call. Offrecord always shows a recording indicator on the Meet page. You
are responsible for informing participants and obtaining consent where required.
