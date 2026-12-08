# Roadmap

## v1 — Google Meet, local library, BYO keys

- Chrome extension: record Google Meet (video + audio or audio only) with a
  confirmation popover, mute-aware microphone capture, speaker hints.
- Native messaging host with crash-safe chunked writes.
- Library folder chosen by the user (changeable in Settings); recorded and
  imported meetings side by side; import of any audio/video file.
- Transcription with speaker separation: xAI and OpenAI.
- AI notes with templates: Anthropic, OpenAI, xAI, Gemini, OpenRouter, Ollama.
- Full-text search across transcripts.
- MCP server for AI agents.
- Light and dark themes.

## v1.1

- OpenAI without the deprecated diarization model (before 2027-02-26):
  transcribe our own voice-activity segments of the microphone and meeting
  tracks with `gpt-transcribe`, which returns text without timestamps.
- Chat with a single meeting.
- Optional notice to participants in the Meet chat.
- Chrome Web Store listing.
- Auto-record rules.
- Inbox folder with automatic import.
- Command palette (⌘K).
- Local transcription (Parakeet v3 / whisper.cpp + local diarization).
- More speech-to-text providers: ElevenLabs Scribe, Deepgram, AssemblyAI,
  Soniox, Gladia, Mistral.
- Collections and tags.
- Transcript translation.
- Rename the meeting folder together with the meeting.

## v2

- Zoom and Microsoft Teams in the browser.
- Native capture: macOS call detection and audio recording for desktop
  Teams, Zoom, Webex and Slack (audio and call window video) is in; next:
  offering only after joining (not in the lobby), reading mute state,
  FaceTime, Windows (WASAPI) and Linux (PipeWire).
- Calendar integration.
- Chat across the whole library (local embeddings).
- Clips and highlights, speaker insights, follow-up emails.
- Export to Notion, Obsidian, Slack.
- MCP write tools and HTTP transport.
- Signed and notarized builds, auto-update, Homebrew cask.
- Windows and Linux releases.
