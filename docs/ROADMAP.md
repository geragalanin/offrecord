# Roadmap

## v1 — Meet and Teams in Chrome, local library, BYO keys

- Chrome extension: record Google Meet and Microsoft Teams on the web (video +
  audio or audio only) from the toolbar, with a shortcut or from the call page,
  with mute-aware microphone capture and speaker hints. Any other tab can be
  recorded too.
- Native messaging host with crash-safe chunked writes.
- Library folder chosen by the user (changeable in Settings); recorded and
  imported meetings side by side; import of any audio/video file.
- Transcription with speaker separation: xAI and OpenRouter (ElevenLabs
  Scribe v2), long recordings in parallel parts; OpenAI, which returns only
  text, line by line: the user and everyone else, whom the video tells apart
  where it clearly shows who talks.
- AI notes with templates: Anthropic, OpenAI, xAI, Gemini, OpenRouter, Ollama,
  LM Studio. Auto picks the best provider for each step and falls back when
  one fails.
- Several kinds of notes for one meeting: from every template and from the
  user's own instructions, which can be saved as a template. Earlier versions
  stay until they are deleted.
- Rename, merge and separate speakers; export transcripts as Markdown, plain
  text, SRT or WebVTT.
- Speakers named from the video: frames taken while one voice talks go to
  the notes provider, which reads the name the call app marks as talking;
  speakers the frames show as one person are merged (and can be separated),
  and one they show as several people is split line by line.
  For older meetings, and when asked from a meeting, the names are read in
  the background and wait for review: before and after, with the frames,
  each change kept or dropped, names corrected, speakers the video doesn't
  settle matched by hand, notes rewritten if asked.
- Full-text search across titles, notes and transcripts.
- Tags: add and remove them on a meeting, browse and search a tag from the
  sidebar, rename, merge and delete tags; agents can filter by tag and add
  or remove tags.
- MCP server for AI agents.
- Usage and costs: spending per request, service, meeting and period, with an
  optional monthly budget that pauses automatic processing.
- Menu bar app: no Dock icon while the window is closed, open at login.
- Storage: keep only the audio of a recording (one, older than N days, or
  automatically) to save space.
- Desktop call apps on macOS 14.2 or later: Zoom, Teams, Webex and Slack calls
  are detected and offered for recording (audio, or audio and the call
  window's video), with a permissions setup, per-app settings and menu bar
  controls.
- Video or audio only per service (Meet, Zoom, Teams, Webex, Slack, other
  tabs), changeable for a single call.
- Light and dark themes.
- Releases: a signed and notarized universal macOS app, a Windows installer
  and a Linux AppImage and `.deb` on GitHub Releases, built by CI from a
  version tag, with automatic updates that can be turned off. macOS and
  Windows bring ffmpeg along, so a download needs nothing else. Next: check a
  release on a clean Mac, Windows 10 and 11, Ubuntu and Fedora; sign the
  Windows installer (see development.md for the options).

## v1.1

- Windows and Linux wording in the UI: it says "menu bar", "Finder", ⌥⇧R
  and ⌘⇧G (the extension steps) everywhere; the window keeps room for
  macOS's window buttons.
- Linux on ARM (aarch64) and Windows on ARM builds.
- Build releases and run CI on Apple-silicon runners again (`macos-latest`)
  before GitHub retires its Intel macOS images in fall 2027.
- Chat with a single meeting.
- Optional notice to participants in the call chat.
- Chrome Web Store listing.
- Auto-record rules.
- Inbox folder with automatic import.
- Command palette (⌘K).
- Local transcription (Parakeet v3 / whisper.cpp + local diarization). The
  diarization alone would also tell the others apart in group calls without
  video that OpenAI transcribes, which returns no speakers.
- More speech-to-text providers with their own keys: ElevenLabs (Scribe
  already works through OpenRouter), Deepgram, AssemblyAI, Soniox, Gladia,
  Mistral.
- Choose the notes model from the list the provider itself gives, with a
  search. The lists are built in today: OpenRouter's has only its automatic
  choice, Ollama's one model whether or not it is installed, and LM Studio's
  none, so there the model id has to be typed in.
- Tags, next: tag several recordings at once from the library, and suggest
  tags with the AI notes.
- Transcript translation.
- Rename the meeting folder together with the meeting.
- Speakers from the video, next: a frame for every line of a group that OpenAI
  transcribed, read by a small model of the same provider (Claude's read the
  frames of a real call as well as the largest, at a thirtieth of the price), so
  that nobody stays "Others"; speakers
  for imported calls that OpenAI transcribes; show the frame a name was read
  from; check the reading on real Meet, Zoom and Teams layouts with each
  provider, screen sharing included.
- Long recordings: keep each part's offset with the raw responses.
- Finalize long recordings faster: one ffmpeg pass for all outputs instead of
  one per file.

## v2

- Zoom in the browser.
- Native capture, next: test Webex, Slack and Zoom breakout rooms on real
  calls, read the mute state, FaceTime, Windows (WASAPI) and Linux (PipeWire).
- Calendar integration.
- Chat across the whole library (local embeddings).
- Clips and highlights, speaker insights, follow-up emails.
- Export to Notion, Obsidian, Slack.
- More MCP write tools (tags are writable already) and HTTP transport.
- Homebrew cask, winget and Flathub listings.
