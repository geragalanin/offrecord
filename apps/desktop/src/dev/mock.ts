/**
 * Development-only mock of the Tauri backend, so the UI can be designed and
 * reviewed in a regular browser (`bun run dev`, then open localhost:1420).
 * Never loaded inside the app.
 */
import { emit } from "@tauri-apps/api/event";
import { mockConvertFileSrc, mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import type {
  AgentClient,
  AppInfo,
  ConfigPatch,
  KeptAudio,
  LeftVideo,
  MeetingCard,
  MeetingDetail,
  NamesChoice,
  NotesFrom,
  NotesVersion,
  OtherAgent,
  RemovedVideos,
} from "../lib/api";
import type { CallAppView, CallsStatus, CallUi } from "../lib/calls";
import { invalidateAll } from "../lib/data";
import { normalizeTag, sameTag, tagCounts } from "../lib/tags";
import type { UpdateStatus } from "../lib/updates";
import { demo, demoAnswer, showPictures } from "./demo";

const now = Date.now();
const iso = (msAgo: number) => new Date(now - msAgo).toISOString();
const H = 3_600_000;

const cards: MeetingCard[] = [
  {
    id: "m1",
    title: "Weekly product sync",
    started_at: iso(2 * H),
    duration_ms: 46 * 60_000,
    source: "recorded",
    platform: "google-meet",
    media_kind: "video",
    thumbnail: null,
    transcribe: "done",
    speakers: "done",
    summarize: "done",
    tags: ["Product", "Weekly"],
  },
  {
    id: "m6",
    title: "Microsoft Teams call",
    started_at: iso(3 * H),
    duration_ms: 18 * 60_000,
    source: "recorded",
    platform: "microsoft-teams",
    media_kind: "audio",
    thumbnail: null,
    transcribe: "done",
    speakers: "pending",
    summarize: "running",
    tags: [],
  },
  {
    id: "m2",
    title: "Интервью: бэкенд-разработчик",
    started_at: iso(5 * H),
    duration_ms: 62 * 60_000,
    source: "recorded",
    platform: "microsoft-teams",
    media_kind: "video",
    thumbnail: null,
    transcribe: "running",
    speakers: "pending",
    summarize: "pending",
    tags: ["Hiring"],
  },
  {
    id: "m3",
    title: "Customer call — Acme",
    started_at: iso(28 * H),
    duration_ms: 31 * 60_000,
    source: "imported",
    platform: null,
    media_kind: "audio",
    thumbnail: null,
    transcribe: "failed",
    speakers: "pending",
    summarize: "pending",
    tags: ["Acme", "Customers"],
  },
  {
    id: "m4",
    title: "Design review: onboarding",
    started_at: iso(4 * 24 * H),
    duration_ms: 25 * 60_000,
    source: "recorded",
    platform: "google-meet",
    media_kind: "video",
    thumbnail: null,
    transcribe: "done",
    speakers: "review",
    summarize: "done",
    tags: ["Design", "Product"],
  },
  {
    id: "m7",
    title: "Sprint planning",
    started_at: iso(5 * 24 * H),
    duration_ms: 38 * 60_000,
    source: "recorded",
    platform: "microsoft-teams",
    media_kind: "video",
    thumbnail: null,
    transcribe: "done",
    speakers: "running",
    summarize: "done",
    tags: [],
  },
  {
    id: "m5",
    title: "会議：四半期計画",
    started_at: iso(40 * 24 * H),
    duration_ms: 54 * 60_000,
    source: "imported",
    platform: null,
    media_kind: "video",
    thumbnail: null,
    transcribe: "pending",
    speakers: "pending",
    summarize: "pending",
    tags: [],
  },
];

/** When the imported cards were added, and which of them the user dated. */
const added: Record<string, string> = { m3: iso(27 * H), m5: iso(40 * 24 * H - H) };
const dated = new Set<string>();

const info: AppInfo = {
  version: "0.1.0",
  config: {
    library_dir: "/Users/you/Offrecord",
    theme: "system",
    auto_transcribe: true,
    auto_summarize: true,
    name_speakers_from_video: true,
    transcription: { provider: null, model: null, language: null, fallback: true },
    summary: {
      provider: null,
      model: null,
      base_url: null,
      template: "general-notes",
      language: null,
      fallback: true,
    },
    check_for_updates: true,
    install_updates: true,
  },
  library_ok: true,
  suggested_library: "/Users/you/Offrecord",
  ffmpeg_ok: true,
  providers: [
    {
      id: "xai",
      name: "xAI (Grok)",
      has_key: true,
      needs_key: true,
      key_url: "",
      stt_models: ["grok-voice-transcribe-2.0"],
      llm_models: ["grok-4.7"],
      stt_usd_per_hour: 0.1,
      labels_speakers: true,
    },
    {
      id: "openai",
      name: "OpenAI",
      has_key: true,
      needs_key: true,
      key_url: "",
      stt_models: ["gpt-transcribe"],
      llm_models: ["gpt-6.2-sol", "gpt-6.2-astra", "gpt-6-luna"],
      stt_usd_per_hour: 0.27,
      labels_speakers: false,
    },
    {
      id: "anthropic",
      name: "Anthropic (Claude)",
      has_key: true,
      needs_key: true,
      key_url: "",
      stt_models: [],
      llm_models: ["claude-sonnet-5-5", "claude-opus-5-5", "claude-haiku-5-5"],
      stt_usd_per_hour: null,
      labels_speakers: false,
    },
    {
      id: "gemini",
      name: "Google Gemini",
      has_key: false,
      needs_key: true,
      key_url: "",
      stt_models: [],
      llm_models: ["gemini-3.8-flash"],
      stt_usd_per_hour: null,
      labels_speakers: false,
    },
    {
      id: "openrouter",
      name: "OpenRouter",
      has_key: true,
      needs_key: true,
      key_url: "",
      stt_models: ["elevenlabs/scribe-v2"],
      llm_models: ["openrouter/auto"],
      stt_usd_per_hour: 0.22,
      labels_speakers: true,
    },
    {
      id: "ollama",
      name: "Ollama (local)",
      has_key: true,
      needs_key: false,
      key_url: "",
      stt_models: [],
      llm_models: ["llama3.3"],
      stt_usd_per_hour: null,
      labels_speakers: false,
    },
  ],
  stt_chain: [
    {
      provider: "openrouter",
      name: "OpenRouter",
      model: "elevenlabs/scribe-v2",
      labels_speakers: true,
    },
    {
      provider: "xai",
      name: "xAI (Grok)",
      model: "grok-voice-transcribe-2.0",
      labels_speakers: true,
    },
    { provider: "openai", name: "OpenAI", model: "gpt-transcribe", labels_speakers: false },
  ],
  stt_error: null,
  llm_chain: [
    {
      provider: "anthropic",
      name: "Anthropic (Claude)",
      model: "claude-sonnet-5-5",
      labels_speakers: false,
    },
    { provider: "openai", name: "OpenAI", model: "gpt-6.2-sol", labels_speakers: false },
    { provider: "xai", name: "xAI (Grok)", model: "grok-4.7", labels_speakers: false },
    {
      provider: "openrouter",
      name: "OpenRouter",
      model: "openrouter/auto",
      labels_speakers: false,
    },
  ],
  llm_error: null,
  templates: [
    {
      id: "general-notes",
      name: "General notes",
      description: "Summary, key points, decisions and next steps for any meeting",
      prompt: "…",
      builtin: true,
      customized: false,
    },
    {
      id: "key-takeaways",
      name: "Key takeaways",
      description: "The few insights and decisions that matter most",
      prompt: "…",
      builtin: true,
      customized: false,
    },
    {
      id: "action-items",
      name: "Action items",
      description: "Who does what by when, with context",
      prompt: "…",
      builtin: true,
      customized: false,
    },
    {
      id: "questions-answers",
      name: "Questions and answers",
      description: "Every question asked and how it was answered",
      prompt: "…",
      builtin: true,
      customized: false,
    },
  ],
  extension_id: "dliknlimicbmmofejghbldneclgkofel",
  extension_dir: "/Users/you/offrecord/apps/extension/.output/chrome-mv3",
  host_installed: true,
  mcp_path: "/Users/you/Library/Application Support/Offrecord/bin/offrecord-mcp",
  recording: true,
  over_budget: false,
  failed_recordings: [],
  pending_recordings: [
    {
      id: "p1",
      title: "Microsoft Teams call",
      platform: "microsoft-teams",
      started_at: new Date(now - 754_000).toISOString(),
      duration_ms: null,
      media_kind: "video",
      state: "recording",
    },
    {
      id: "p2",
      title: "Weekly sync",
      platform: "microsoft-teams",
      started_at: new Date(now - 1.2 * H).toISOString(),
      duration_ms: 56 * 60_000,
      media_kind: "audio",
      state: "processing",
    },
  ],
};

/** What comes back when the user's version of one is deleted. */
const builtins = structuredClone(info.templates);

const lines: [string, number, string][] = [
  [
    "s1",
    0,
    "Okay, let's start. Quick agenda: the release date, the onboarding redesign, and the pricing page.",
  ],
  [
    "s2",
    9_000,
    "Sounds good. On the release, QA signed off yesterday, so Friday still works for us.",
  ],
  ["s1", 17_000, "Great. Any open blockers?"],
  [
    "s2",
    20_000,
    "Only the analytics events for the new signup flow. Sergey said he'd finish them by Wednesday.",
  ],
  ["s3", 31_000, "Yes, I'll have them merged by Wednesday evening and I'll ping the channel."],
  ["s1", 38_000, "Perfect. Then onboarding: Anna, where are we with the designs?"],
  [
    "s2",
    44_000,
    "Final mockups are in Figma. The main change is that the checklist moves into the sidebar.",
  ],
  ["s3", 55_000, "From the engineering side that's fine, maybe two days of work."],
  ["s1", 62_000, "Let's ship the release first, then start onboarding next sprint. Decision made."],
  ["s2", 71_000, "Agreed. I'll write the release notes and share them on Thursday."],
];

/** `?speakers=8`: more people talk in the sample meeting (up to 10), for a long list. */
const speakerCount = Math.min(10, Number(new URLSearchParams(location.search).get("speakers")));
const moreSpeakers = Object.fromEntries(
  Array.from({ length: Math.max(0, speakerCount - 3) }, (_, i) => [
    `s${4 + i}`,
    { name: `Speaker ${4 + i}` },
  ]),
);

// The conversation repeated across the first minutes of the meeting, so the
// transcript is long enough to scroll and to follow playback. Each extra
// speaker takes Sergey's lines in one of the repeats.
const ROUND_MS = 80_000;
const segments = Array.from({ length: 8 }, (_, round) =>
  lines.map(
    ([speaker, start, text]) =>
      [
        speaker === "s3" && 3 + round <= speakerCount ? `s${3 + round}` : speaker,
        start + round * ROUND_MS,
        text,
      ] as const,
  ),
)
  .flat()
  .map(([speaker, start, text], i, all) => ({
    speaker,
    // Anna's lines in the last rounds came back as a new speaker (s4) and
    // were merged from the video.
    original_speaker: speaker === "s2" && start >= 6 * ROUND_MS ? "s4" : undefined,
    start_ms: start,
    end_ms: (all[i + 1]?.[1] ?? start + 8000) - 500,
    text,
  }));

/** Older video meetings not named from the video (Settings → General). */
let namingBacklog = { meetings: 7 };

/** Preview naming speakers from the video with `?names=running|first|failed|stale`. */
function namingStage(): MeetingDetail["meeting"]["stages"]["speakers"] {
  const mode = new URLSearchParams(location.search).get("names");
  if (mode === "running") return { status: "running" };
  if (mode === "stale") return { status: "done", updated_at: iso(H / 2) };
  if (mode === "failed")
    return {
      status: "failed",
      error: "every provider failed to read the video: ollama: llama3.3 does not support images",
    };
  return { status: "done" };
}

const llm = { provider: "anthropic", model: "claude-opus-5-5" };
const EMAIL =
  "A short follow-up email to the whole team: what we agreed on and who does what by when. Friendly, no more than ten lines.";

/**
 * Notes of the sample meeting: general ones in two versions, key takeaways and
 * an email by own instructions. The other templates have none yet.
 */
const notes: NotesVersion[] = [
  {
    ...llm,
    model: "claude-haiku-5-5",
    at: iso(1.8 * H),
    template: "general-notes",
    template_name: "General notes",
    main: false,
    markdown:
      "# Product sync\n\nThe team talked about the release, onboarding and pricing.\n\n## Key points\n\n- The release is on Friday [00:09].\n- Onboarding comes after it [01:02].\n\n## Action items\n\n- [ ] Write the release notes — **Speaker 2** [01:11]\n",
  },
  {
    ...llm,
    at: iso(1.5 * H),
    template: "key-takeaways",
    template_name: "Key takeaways",
    main: false,
    markdown:
      "# Weekly product sync\n\nThe release goes out on Friday, and onboarding is next.\n\n## Key takeaways\n\n- The release stays on Friday: QA signed off [00:09].\n- One blocker is left, the analytics events of the new signup flow [00:20].\n- The onboarding redesign starts next sprint and takes about two days [00:55].\n",
  },
  {
    ...llm,
    at: iso(1.4 * H),
    instructions: EMAIL,
    main: false,
    markdown:
      "# Weekly product sync\n\nHi all,\n\nthank you for the call today. In short:\n\n- We ship on **Friday**. QA has signed off.\n- Sergey merges the analytics events by Wednesday evening.\n- Anna shares the release notes on Thursday.\n- Onboarding starts right after the release.\n\nTalk to you next week,\n\nGeorgy\n",
  },
  {
    ...llm,
    at: iso(H),
    template: "general-notes",
    template_name: "General notes",
    main: true,
    markdown:
      "# Weekly product sync\n\nThe team confirmed the Friday release and agreed to start the onboarding redesign next sprint.\n\n## Key points\n\n- QA signed off; the release stays on Friday [00:09].\n- Analytics events for the new signup flow are the only blocker [00:20].\n- Onboarding mockups are final; the checklist moves into the sidebar [00:44].\n\n## Decisions\n\n- Ship the release first, start onboarding next sprint [01:02].\n\n## Action items\n\n- [ ] Merge the signup analytics events — **Sergey Ivanov** (due Wednesday) [00:31]\n- [ ] Write and share the release notes — **Anna Petrova** (due Thursday) [01:11]\n",
  },
];

const detail: MeetingDetail = {
  meeting: {
    id: "m1",
    title: "Weekly product sync",
    source: "recorded",
    platform: "google-meet",
    started_at: iso(2 * H),
    duration_ms: 46 * 60_000,
    media: { kind: "video", file: "video.mp4" },
    tracks: { mic: "tracks/mic.opus", remote: "tracks/remote.opus" },
    participants: [
      { name: "Georgy", is_self: true },
      { name: "Anna Petrova" },
      { name: "Sergey Ivanov" },
    ],
    speakers: {
      ...moreSpeakers,
      s1: { name: "Georgy", is_me: true },
      s2: { name: "Anna Petrova", named_by: "video" },
      s3: { name: "Sergey Ivanov", named_by: "video" },
    },
    merges: [{ from: "s4", into: "s2", speaker: { name: "Speaker 3" }, by: "video", at: iso(H) }],
    stages: {
      finalize: { status: "done" },
      transcribe: { status: "done" },
      speakers: namingStage(),
      summarize: { status: "done" },
    },
    recording: { mic_captured: true },
    usage: [
      {
        at: iso(H),
        kind: "transcription",
        provider: "xai",
        model: "grok-voice-transcribe-2.0",
        audio_ms: 46 * 60_000,
        cost_usd: 0.077,
      },
      {
        at: iso(H),
        kind: "speaker_names",
        provider: "anthropic",
        model: "claude-opus-5-5",
        input_tokens: 9_800,
        output_tokens: 600,
        cost_usd: 0.051,
      },
      {
        at: iso(H),
        kind: "notes",
        provider: "anthropic",
        model: "claude-opus-5-5",
        input_tokens: 21_000,
        output_tokens: 1_400,
        cost_usd: 0.112,
      },
    ],
    transcription: {
      provider: "xai",
      model: "grok-voice-transcribe-2.0",
      at: new URLSearchParams(location.search).get("notes") === "stale" ? iso(H / 2) : iso(1.9 * H),
    },
    naming: {
      provider: "anthropic",
      model: "claude-opus-5-5",
      at: new URLSearchParams(location.search).get("names") === "stale" ? iso(H / 2) : iso(1.9 * H),
    },
  },
  dir: "/Users/you/Offrecord/2026/2026-12-08 14.30 Weekly product sync",
  size: { total_bytes: 1_468_000_000, video_bytes: 1_420_000_000 },
  left_video: null,
  media_path: "/Users/you/Offrecord/2026/2026-12-08 14.30 Weekly product sync/video.mp4",
  transcript: {
    language: "en",
    provider: "xai",
    model: "grok-voice-transcribe-2.0",
    segments,
  },
  notes,
  usual_notes: { template: "general-notes" },
  notes_again: { template: "general-notes" },
  work: null,
  estimated_cost_usd: 0.17,
  stt_provider: "OpenRouter",
  labels_speakers: true,
};

/**
 * The sample meeting just transcribed (`?names=first`): the names are being
 * read, and the first notes wait for them.
 */
function justTranscribed(d: MeetingDetail): MeetingDetail {
  const { naming: _, merges: __, ...meeting } = d.meeting;
  return {
    ...d,
    meeting: {
      ...meeting,
      speakers: { ...meeting.speakers, s2: { name: "Speaker 2" }, s3: { name: "Speaker 3" } },
      stages: {
        ...meeting.stages,
        speakers: { status: "running" },
        summarize: { status: "pending" },
      },
    },
    notes: [],
    work: { kind: "reading_names", notes_follow: true },
  };
}

/**
 * Transcripts by a model that doesn't tell voices apart, with `?stt=openai`
 * (an OpenAI key only) or `?stt=openai-first` (chosen although another key
 * is there): "Microsoft Teams call" has the user and everyone else,
 * "Customer call — Acme", an import, has no speakers.
 */
const stt = new URLSearchParams(location.search).get("stt");
if (stt) {
  const openai = info.stt_chain.filter((c) => c.provider === "openai");
  const others = info.stt_chain.filter((c) => c.provider !== "openai");
  info.stt_chain = stt === "openai" ? openai : [...openai, ...others];
  if (stt === "openai") {
    for (const p of info.providers) p.has_key = p.id === "openai" || !p.needs_key;
  } else {
    info.config.transcription.provider = "openai";
  }
  const acme = cards.find((c) => c.id === "m3");
  if (acme) acme.transcribe = "done";
}

/** A meeting as such a model leaves it. */
function withoutVoices(d: MeetingDetail, tracks: boolean): MeetingDetail {
  const out = structuredClone(d);
  out.labels_speakers = false;
  out.meeting.merges = undefined;
  out.meeting.naming = undefined;
  out.meeting.transcription = { provider: "openai", model: "gpt-transcribe", at: iso(H) };
  out.meeting.speakers = tracks
    ? { me: { name: "Georgy", is_me: true }, remote: { name: "Others" } }
    : {};
  if (out.transcript) {
    out.transcript.provider = "openai";
    out.transcript.model = "gpt-transcribe";
  }
  for (const s of out.transcript?.segments ?? []) {
    s.speaker = tracks ? (s.speaker === "s1" ? "me" : "remote") : undefined;
    s.original_speaker = undefined;
  }
  return out;
}

/** A call frame for the review: four tiles, one marked as talking. */
function fakeFrame(names: string[], talking: number): string {
  const tiles = names.map((name, i) => {
    const x = 8 + (i % 2) * 316;
    const y = 8 + Math.floor(i / 2) * 176;
    const initials = name
      .split(" ")
      .map((p) => p[0])
      .join("")
      .slice(0, 2);
    const on = i === talking;
    return [
      `<rect x="${x}" y="${y}" width="308" height="168" rx="10" fill="#3f3f46"`,
      on ? ' stroke="#60a5fa" stroke-width="5"/>' : "/>",
      `<circle cx="${x + 154}" cy="${y + 76}" r="30" fill="#71717a"/>`,
      `<text x="${x + 154}" y="${y + 84}" font-family="sans-serif" font-size="22" fill="#fafafa" text-anchor="middle">${initials}</text>`,
      `<text x="${x + 12}" y="${y + 156}" font-family="sans-serif" font-size="15" fill="#fafafa">${name}</text>`,
      on ? `<circle cx="${x + 290}" cy="${y + 20}" r="7" fill="#60a5fa"/>` : "",
    ].join("");
  });
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="640" height="360" viewBox="0 0 640 360"><rect width="640" height="360" fill="#18181b"/>${tiles.join("")}</svg>`;
  return `data:image/svg+xml;charset=utf-8,${encodeURIComponent(svg)}`;
}

const tiles = ["Georgy", "Anna Petrova", "Sergey Ivanov", "Maria Lopez"];
const reviewFrames: Record<string, string> = {
  "frame-01.jpg": fakeFrame(tiles, 1),
  "frame-04.jpg": fakeFrame(tiles, 1),
  "frame-02.jpg": fakeFrame(tiles, 2),
  "frame-05.jpg": fakeFrame(tiles, 2),
  "frame-07.jpg": fakeFrame(tiles, 1),
  "frame-08.jpg": fakeFrame(tiles, 2),
  "frame-09.jpg": fakeFrame(tiles, 1),
  "frame-10.jpg": fakeFrame(tiles, -1),
  "frame-11.jpg": fakeFrame(tiles, -1),
  "frame-12.jpg": fakeFrame(tiles, -1),
};

/**
 * Design review: an older meeting whose names were read from the video in
 * the background and wait for review. The transcript gave Anna a second id
 * (s4) in its last part and took her and Sergey for one voice (s5) in the
 * middle, where the frames don't tell whose every line is (an earlier reading
 * called all of it Anna); nobody is marked while s6 talks, and s7 says too
 * little.
 */
const reviewed: MeetingDetail = (() => {
  const d = structuredClone(detail);
  d.meeting = {
    ...d.meeting,
    id: "m4",
    title: "Design review: onboarding",
    started_at: iso(4 * 24 * H),
    duration_ms: 25 * 60_000,
    speakers: {
      s1: { name: "Georgy", is_me: true },
      s2: { name: "Speaker 1" },
      s3: { name: "Speaker 2" },
      s4: { name: "Speaker 3" },
      s5: { name: "Anna Petrova", named_by: "video" },
      s6: { name: "Speaker 5" },
      s7: { name: "Speaker 6" },
    },
    merges: undefined,
    naming: undefined,
    stages: {
      finalize: { status: "done" },
      transcribe: { status: "done" },
      speakers: { status: "done" },
      summarize: { status: "done" },
    },
    names_review: {
      info: { provider: "anthropic", model: "claude-opus-5-5", at: iso(H / 4) },
      frames_read: 27,
      changes: [
        {
          kind: "rename",
          speaker: "s2",
          name: "Anna Petrova",
          frames: [
            { file: "frame-01.jpg", at_ms: 9_500 },
            { file: "frame-04.jpg", at_ms: 92_000 },
          ],
        },
        {
          kind: "rename",
          speaker: "s3",
          name: "Sergey Ivanov",
          frames: [
            { file: "frame-02.jpg", at_ms: 32_000 },
            { file: "frame-05.jpg", at_ms: 113_000 },
          ],
        },
        {
          kind: "merge",
          from: "s4",
          into: "s2",
          frames: [{ file: "frame-07.jpg", at_ms: 497_000 }],
        },
        {
          kind: "merge",
          from: "s5-2",
          into: "s2",
          frames: [{ file: "frame-09.jpg", at_ms: 252_000 }],
        },
        {
          kind: "merge",
          from: "s5-3",
          into: "s3",
          frames: [{ file: "frame-08.jpg", at_ms: 272_000 }],
        },
      ],
      splits: [
        { from: "s5", id: "s5-2", lines: [], rest: "Speaker 4" },
        { from: "s5", id: "s5-3", lines: [], rest: "Speaker 4" },
      ],
      unclear: [
        {
          speaker: "s5",
          why: "unsure",
          frames: [{ file: "frame-12.jpg", at_ms: 262_000 }],
        },
        {
          speaker: "s6",
          why: "unread",
          frames: [
            { file: "frame-10.jpg", at_ms: 112_000 },
            { file: "frame-11.jpg", at_ms: 135_000 },
          ],
        },
        { speaker: "s7", why: "short", frames: [] },
      ],
    },
  };
  for (const s of d.transcript?.segments ?? []) {
    s.original_speaker = undefined;
    const round = Math.floor(s.start_ms / ROUND_MS);
    if (round === 1 && s.speaker === "s3") s.speaker = "s6";
    if (round === 5 && s.speaker === "s3") {
      s.speaker = "s7";
      s.text = "Yeah, exactly.";
    }
    if (round === 3 || round === 4) {
      const [anna, sergey] = d.meeting.names_review?.splits ?? [];
      if (s.speaker === "s3") sergey?.lines.push(s.start_ms);
      if (s.speaker === "s2" && s.start_ms % ROUND_MS > 25_000) anna?.lines.push(s.start_ms);
      if (s.speaker !== "s1") s.speaker = "s5";
    }
    if (s.speaker === "s2" && round >= 6) s.speaker = "s4";
  }
  return d;
})();

/**
 * Writes notes for the sample meeting as the backend does, in three seconds;
 * with `?notes=failed` they fail. An answer to anything is the same text.
 */
function writeNotes(from: NotesFrom) {
  const { stages } = detail.meeting;
  stages.summarize = { status: "running" };
  stages.summarize_from = from;
  if ("instructions" in from) stages.unwritten = from.instructions;
  detail.work = { kind: "writing_notes", from };
  changed();
  setTimeout(() => {
    detail.work = null;
    if (new URLSearchParams(location.search).get("notes") === "failed") {
      const error =
        "anthropic returned HTTP 400: You have reached your specified API usage limits.";
      stages.summarize = { status: "failed", error, updated_at: new Date().toISOString() };
    } else {
      stages.summarize = { status: "done" };
      if ("instructions" in from) stages.unwritten = undefined;
      const template = info.templates.find((t) => "template" in from && t.id === from.template);
      const main = notes.find((v) => v.main);
      const replaces = !main || main.template === template?.id || !main.template;
      if (main && replaces) main.main = false;
      const title = template?.name ?? "Custom notes";
      const number = notes.filter((v) => v.template === template?.id).length + 1;
      notes.push({
        ...llm,
        ...from,
        template_name: template?.name,
        at: new Date().toISOString(),
        main: replaces,
        markdown: `# Weekly product sync\n\nWritten just now: ${title}, number ${number}.\n\n## Key points\n\n- The release stays on Friday [00:09].\n`,
      });
      setNext();
    }
    void invalidateAll();
  }, 3_000);
}

/** What notes are written from by themselves, and again: `note_files.rs` in short. */
function setNext() {
  const main = notes.find((v) => v.main);
  const has = (id: string | undefined) => info.templates.some((t) => t.id === id);
  const template = main?.template;
  const usual = template && has(template) ? template : info.config.summary.template;
  detail.usual_notes = { template: usual };
  const words = main?.instructions;
  detail.notes_again = words == null ? detail.usual_notes : { instructions: words };
}

function deleteNotes(at: string) {
  const i = notes.findIndex((v) => v.at === at);
  const [gone] = i < 0 ? [] : notes.splice(i, 1);
  const newest = [...notes].reverse();
  const next =
    newest.find((v) => v.template === gone?.template) ??
    newest.find((v) => info.templates.some((t) => t.id === v.template)) ??
    newest.find((v) => v.template) ??
    newest[0];
  if (gone?.main && next) next.main = true;
  setNext();
  changed();
}

function saveTemplate(name: string, prompt: string): string {
  const id = `mine-${info.templates.length}`;
  const own = { builtin: false, customized: false };
  info.templates.push({ id, name, description: "", prompt, ...own });
  return id;
}

/** What the app does with the choices made in a review, on the mock. */
function applyReview(choice: NamesChoice) {
  const m = reviewed.meeting;
  const review = m.names_review;
  if (!review) return;
  const segments = reviewed.transcript?.segments ?? [];
  const speakers = { ...m.speakers };
  for (const split of review.splits ?? []) {
    if (!choice.splits.includes(split.id)) continue;
    for (const s of segments) {
      if (s.speaker === split.from && split.lines.includes(s.start_ms)) s.speaker = split.id;
    }
    if (split.rest) speakers[split.from] = { name: split.rest };
    speakers[split.id] = speakers[split.from] ?? { name: split.id };
  }
  for (const [from, into] of Object.entries(choice.merges)) {
    for (const s of segments) {
      if (s.speaker !== from) continue;
      s.speaker = into;
      s.original_speaker ??= from;
    }
    const suggested = review.changes.some((c) => c.kind === "merge" && c.from === from);
    const by = suggested ? "video" : "user";
    m.merges = [...(m.merges ?? []), { from, into, speaker: speakers[from], by, at: iso(0) }];
    delete speakers[from];
  }
  for (const [id, name] of Object.entries(choice.names)) {
    const read = review.changes.some((c) => c.kind === "rename" && c.name === name);
    if (speakers[id]) speakers[id] = { name, named_by: read ? "video" : "user" };
  }
  m.speakers = speakers;
  m.naming = { ...review.info, at: iso(0) };
  m.names_review = undefined;
  const card = cards.find((c) => c.id === "m4");
  if (card) card.speakers = "done";
}

const teams: CallAppView = {
  id: "microsoft-teams",
  name: "Microsoft Teams",
  short_name: "Teams",
  call_noun: "call",
  icon: null,
};

/**
 * Preview a call window state with `prompt.html?ui=prompt|offer|starting|recording|notice|saved|error`
 * (`&audio`: a prompt for an app set to audio only).
 */
function callUi(): CallUi {
  const mode = new URLSearchParams(location.search).get("ui") ?? "prompt";
  switch (mode) {
    case "recording":
      return {
        mode,
        app: teams,
        started_at_ms: now - 754_000,
        mic: "MacBook Pro Microphone",
        mic_note: null,
        video: true,
        video_note: null,
        panel: true,
      };
    case "starting":
    case "offer":
      return { mode, app: teams };
    case "notice":
      return {
        mode,
        app: teams,
        title: "Recording Teams without video",
        message: "Allow Screen Recording, then restart Offrecord after the call.",
        permission: "screen_recording",
      };
    case "saved":
      return {
        mode,
        app: teams,
        id: "p2",
        needs_key: new URLSearchParams(location.search).has("key"),
      };
    case "error":
      return {
        mode,
        app: teams,
        message: "Offrecord can't hear Teams. Allow it under System Audio Recording.",
        permission: "system_audio",
      };
    default:
      return {
        mode: "prompt",
        app: teams,
        shown_at_ms: now,
        expires_at_ms: null,
        record_mic: true,
        video: !new URLSearchParams(location.search).has("audio"),
      };
  }
}

const agentClients: AgentClient[] = [
  {
    id: "claude_desktop",
    name: "Claude Desktop",
    config_path: "/Users/you/Library/Application Support/Claude/claude_desktop_config.json",
    can_connect: true,
    found: true,
    connection: "not_connected",
    error: null,
    last_seen_ms: null,
    installer: true,
    extension: false,
    in_config: false,
    off: false,
  },
  {
    id: "claude_code",
    name: "Claude Code",
    config_path: "/Users/you/.claude.json",
    can_connect: false,
    found: true,
    connection: "connected",
    error: null,
    last_seen_ms: now - 2 * H,
    installer: false,
    extension: false,
    in_config: true,
    off: false,
  },
  {
    id: "codex",
    name: "ChatGPT and Codex",
    config_path: "/Users/you/.codex/config.toml",
    can_connect: true,
    found: true,
    connection: "outdated",
    error: null,
    last_seen_ms: null,
    installer: false,
    extension: false,
    in_config: true,
    off: false,
  },
  {
    id: "cursor",
    name: "Cursor",
    config_path: "/Users/you/.cursor/mcp.json",
    can_connect: true,
    found: true,
    connection: "not_connected",
    error: "mcp.json isn't a JSON object: expected value at line 3 column 1",
    last_seen_ms: null,
    installer: false,
    extension: false,
    in_config: false,
    off: false,
  },
];

const otherAgents: OtherAgent[] = [
  { name: "Visual Studio Code", last_seen_ms: now - 5 * 60_000 },
  { name: "gemini-cli", last_seen_ms: now - 30 * H },
];

function setAgent(id: unknown, connection: AgentClient["connection"]) {
  const client = agentClients.find((c) => c.id === id);
  if (client) {
    Object.assign(client, { connection, error: null, in_config: connection === "connected" });
  }
  return agentClients.map((c) => ({ ...c }));
}

const callsStatus: CallsStatus = {
  unsupported: null,
  detect: true,
  record_mic: true,
  shrink_prompt: false,
  modes: { webex: "audio" },
  records_video: true,
  apps: [
    { id: "zoom", name: "Zoom", short_name: "Zoom", ask: true, installed: true, icon: null },
    {
      id: "microsoft-teams",
      name: "Microsoft Teams",
      short_name: "Teams",
      ask: true,
      installed: true,
      icon: null,
    },
    { id: "webex", name: "Webex", short_name: "Webex", ask: true, installed: false, icon: null },
    { id: "slack", name: "Slack", short_name: "Slack", ask: false, installed: false, icon: null },
  ],
  permissions: {
    microphone: "granted",
    system_audio: "not_determined",
    screen_recording: "not_determined",
  },
  recording: null,
  recordable: "microsoft-teams",
  transcription: null,
  active: ["microsoft-teams"],
};

/**
 * Preview the update in Settings → About and the sidebar with
 * `?update=ready|password|downloading|installing|checking|failed|source|never` (default:
 * up to date; `password`: ready in a copy that asks for a password to install,
 * like the .deb package).
 */
function updateStatus(): UpdateStatus {
  const mode = new URLSearchParams(location.search).get("update");
  const base = {
    enabled: mode !== "source",
    checked_at_ms: mode === "never" ? null : now - H,
    unattended: mode !== "password",
  };
  switch (mode) {
    case "ready":
    case "password":
      return { ...base, state: "ready", version: "0.2.0" };
    case "downloading":
      return { ...base, state: "downloading", version: "0.2.0", percent: 42 };
    case "installing":
      return { ...base, state: "installing", version: "0.2.0" };
    case "checking":
      return { ...base, state: "checking" };
    case "failed":
      return {
        ...base,
        state: "failed",
        error: "Couldn't reach GitHub. Check your internet connection.",
      };
    default:
      return { ...base, state: "idle" };
  }
}

function usageView() {
  const day = (n: number) => {
    const d = new Date(now - n * 24 * H);
    return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}`;
  };
  const by_day = [0, 1, 3, 4, 6, 9, 12, 13, 17, 20, 24, 27].map((n, i) => ({
    date: day(n),
    usd: [0.18, 0.06, 0.31, 0.12, 0.09, 0.22, 0.05, 0.4, 0.11, 0.08, 0.26, 0.14][i] ?? 0,
  }));
  const total = by_day.reduce((a, d) => a + d.usd, 0);
  return {
    summary: {
      total_usd: total,
      transcription_usd: total * 0.62,
      notes_usd: total * 0.38,
      audio_ms: 14.5 * H,
      tokens: 412_000,
      meetings: 17,
      unpriced_requests: 0,
      by_provider: [
        {
          provider: "xai",
          transcription_usd: total * 0.5,
          notes_usd: 0,
          audio_ms: 12 * H,
          tokens: 0,
          requests: 14,
        },
        {
          provider: "anthropic",
          transcription_usd: 0,
          notes_usd: total * 0.33,
          audio_ms: 0,
          tokens: 380_000,
          requests: 15,
        },
        {
          provider: "openai",
          transcription_usd: total * 0.12,
          notes_usd: total * 0.05,
          audio_ms: 2.5 * H,
          tokens: 32_000,
          requests: 4,
        },
      ],
      by_meeting: cards.map((c, i) => ({
        meeting_id: c.id,
        title: c.title,
        last_at: c.started_at,
        transcription_usd: [0.08, 0.1, 0.05, 0.04, 0.09][i] ?? 0,
        notes_usd: [0.04, 0.05, 0, 0.03, 0][i] ?? 0,
      })),
      by_day,
      this_month_usd: total * 0.8,
    },
    budget_usd: 5,
    pause_when_over_budget: true,
    prices_as_of: "2026-12",
  };
}

/** The mock sends no events; refetch as library-changed would. */
function changed() {
  setTimeout(() => void invalidateAll());
}

/**
 * `?saving`: the recording that is being processed (Weekly sync) gets into the
 * library, then its transcript and notes, a few seconds each. With
 * `?saving=failed` it can't be saved, until **Try again**.
 */
const saving = new URLSearchParams(location.search).get("saving");
const STEP_MS = 6_000;

function save() {
  const p = info.pending_recordings.find((r) => r.id === "p2");
  if (!p) return;
  const card: MeetingCard = {
    id: p.id,
    title: p.title,
    started_at: p.started_at,
    duration_ms: p.duration_ms,
    source: "recorded",
    platform: p.platform,
    media_kind: p.media_kind,
    thumbnail: null,
    transcribe: "running",
    speakers: "pending",
    summarize: "pending",
    tags: [],
  };
  const steps: (() => void)[] = [
    () => {
      info.pending_recordings = info.pending_recordings.filter((r) => r !== p);
      cards.unshift(card);
    },
    () => Object.assign(card, { transcribe: "done", summarize: "running" }),
    () => Object.assign(card, { summarize: "done" }),
  ];
  for (const [i, step] of steps.entries()) {
    setTimeout(
      () => {
        step();
        void invalidateAll();
      },
      (i + 1) * STEP_MS,
    );
  }
}

function failToSave() {
  info.failed_recordings = ["p2"];
  const failed = info.pending_recordings.filter((r) => r.id === "p2");
  info.pending_recordings = info.pending_recordings.filter((r) => r.id !== "p2");
  return () => {
    info.failed_recordings = [];
    info.pending_recordings.push(...failed);
    changed();
    save();
  };
}

let retry = () => {};

function addTag(tags: string[], tag: string): string[] {
  return tags.some((t) => sameTag(t, tag))
    ? tags
    : [...tags, tag].sort((a, b) => a.toLowerCase().localeCompare(b.toLowerCase()));
}

/** `?broken`: files don't play, and the last one of an import fails. */
const broken = new URLSearchParams(location.search).has("broken");

/** `?trash=none|big`: there is no Trash for the meetings, or they don't fit. */
const trash = new URLSearchParams(location.search).get("trash");
const noRoom = trash === "big" ? "does_not_fit" : "no_trash";

/** Videos that keeping audio only could not move to the Trash. */
let leftVideos: LeftVideo[] = trash
  ? [
      { id: "m3", bytes: 1_310_000_000 },
      { id: "m6", bytes: 890_000_000 },
    ]
  : [];
const MEETING_VIDEO = 1_420_000_000;
const MEETING_AUDIO = 43_000_000;

/** Keeps only the audio of the first meeting (Weekly product sync). */
function keepAudioOnly(id: unknown): KeptAudio {
  if (id === "m1") {
    const { meeting } = detail;
    meeting.media = { kind: "audio", file: "audio.m4a" };
    meeting.video_removed = { at: iso(0), file: "video.mp4", bytes: MEETING_VIDEO };
    if (trash) leftVideos = [...leftVideos, { id: "m1", bytes: MEETING_VIDEO }];
    void emit("library-changed", { id });
  }
  return {
    video_bytes: MEETING_VIDEO,
    audio_bytes: MEETING_AUDIO,
    video: trash ? noRoom : "in_trash",
    error: null,
  };
}

function removeLeftVideos(ids: string[], permanently: boolean): RemovedVideos {
  const asked = leftVideos.filter((v) => ids.includes(v.id));
  const stay = !!trash && !permanently;
  if (!stay) leftVideos = leftVideos.filter((v) => !asked.includes(v));
  void emit("library-changed", { id: null });
  return {
    removed: stay ? 0 : asked.length,
    removed_bytes: stay ? 0 : asked.reduce((sum, v) => sum + v.bytes, 0),
    refused: stay ? asked.map(({ id }) => ({ id, why: noRoom })) : [],
    failed: 0,
    error: null,
  };
}

/** The meeting with its left video, if it has one. */
function withFiles(d: MeetingDetail): MeetingDetail {
  const left = leftVideos.find((v) => v.id === d.meeting.id) ?? null;
  const video = left?.bytes ?? (d.meeting.media?.kind === "video" ? d.size.video_bytes : 0);
  const others = d.size.total_bytes - d.size.video_bytes;
  const removed = left && { at: iso(H), file: "video.mp4", bytes: left.bytes };
  return {
    ...d,
    size: { total_bytes: others + video, video_bytes: video },
    left_video: left,
    meeting: { ...d.meeting, video_removed: d.meeting.video_removed ?? removed ?? undefined },
  };
}

function deleteMeeting(id: unknown) {
  const at = cards.findIndex((c) => c.id === id);
  if (at >= 0) cards.splice(at, 1);
  void emit("library-changed", { id: null });
}

/** Goes through the files as the backend does, a few seconds for each. */
async function importFiles(paths: string[]): Promise<number> {
  const names = paths.map((path) => path.split("/").pop() ?? path);
  for (const [i, file] of names.entries()) {
    await emit("import-progress", {
      file,
      number: i + 1,
      total: names.length,
      converting: /\.(mkv|avi|wma)$/i.test(file),
    });
    await new Promise((r) => setTimeout(r, 5_000));
  }
  await emit("import-progress", null);
  if (broken) throw `Couldn't import ${names.at(-1)}: No space left on device (os error 28)`;
  return names.length;
}

/** There are no media files here, so no player could open its file. */
function hideMediaErrors() {
  if (broken) return;
  const hide = (e: Event) => {
    if (e.target instanceof HTMLMediaElement) e.stopImmediatePropagation();
  };
  window.addEventListener("error", hide, true);
}

/** Keeps changed settings until a reload; a new provider starts with its default
 * model, as in the backend. */
function updateConfig(patch: ConfigPatch) {
  const { config } = info;
  for (const [key, value] of Object.entries(patch)) {
    const [, group, field] = key.match(/^(transcription|summary)_(.+)$/) ?? [];
    if (!group || !field) {
      Object.assign(config, { [key]: value });
      continue;
    }
    const part = group === "summary" ? config.summary : config.transcription;
    if (field === "provider") Object.assign(part, { model: null });
    if (key === "summary_provider") Object.assign(part, { base_url: null });
    Object.assign(part, { [field]: value });
  }
  return structuredClone(config);
}

export function install() {
  mockWindows("main");
  mockConvertFileSrc("macos");
  hideMediaErrors();
  const answer = (cmd: string, args: unknown) => {
    const a = (args ?? {}) as Record<string, unknown>;
    switch (cmd) {
      case "app_info":
        return structuredClone(info);
      case "update_config":
        return updateConfig(a.patch as ConfigPatch);
      case "list_meetings":
        // A copy, as the backend sends: the UI must see the changes.
        return structuredClone(cards);
      case "get_meeting": {
        const card = cards.find((c) => c.id === a.id);
        // A new object each time, as a real answer is: the page re-renders.
        if (!card) {
          // The README's library has its own meetings (see demo.ts).
          if (demo) return null;
          throw "This meeting no longer exists.";
        }
        if (a.id === "m1") {
          const params = new URLSearchParams(location.search);
          const d = params.get("names") === "first" ? justTranscribed(detail) : detail;
          const kind = params.get("work");
          return structuredClone(
            withFiles({
              ...d,
              work: kind
                ? ({ kind, notes_follow: false, from: null } as MeetingDetail["work"])
                : d.work,
              meeting: { ...d.meeting, title: card.title, tags: card.tags },
            }),
          );
        }
        if (a.id === "m4")
          return structuredClone({
            ...reviewed,
            meeting: { ...reviewed.meeting, title: card.title, tags: card.tags },
          });
        const base =
          stt && (a.id === "m6" || a.id === "m3") ? withoutVoices(detail, a.id === "m6") : detail;
        return withFiles({
          ...base,
          meeting: {
            ...base.meeting,
            video_removed: undefined,
            id: card.id,
            title: card.title,
            source: card.source,
            platform: card.platform ?? undefined,
            started_at: card.started_at,
            duration_ms: card.duration_ms ?? undefined,
            started_at_is_custom: dated.has(card.id) || undefined,
            import: added[card.id]
              ? {
                  original_path: `/Users/me/Downloads/${card.title}.m4a`,
                  imported_at: added[card.id] as string,
                  mode: "copy",
                }
              : undefined,
            media:
              card.media_kind === "audio"
                ? { kind: "audio", file: `${card.title}.m4a` }
                : detail.meeting.media,
            stages: {
              finalize: { status: "done" },
              transcribe:
                card.transcribe === "failed"
                  ? { status: "failed", error: "xai returned HTTP 402: Insufficient balance" }
                  : { status: card.transcribe },
              // "review" is for the fourth meeting, which has a page of its own.
              speakers: { status: card.speakers === "review" ? "done" : card.speakers },
              summarize: { status: card.summarize },
            },
            merges: undefined,
            naming: undefined,
            tags: card.tags,
          },
          size:
            card.media_kind === "audio" ? { total_bytes: 21_400_000, video_bytes: 0 } : detail.size,
          media_path:
            card.media_kind === "audio" ? `${detail.dir}/${card.title}.m4a` : detail.media_path,
          transcript: card.transcribe === "done" ? base.transcript : null,
          notes: card.summarize === "done" ? detail.notes.filter((v) => v.main) : [],
        });
      }
      case "separate_speakers": {
        const m = detail.meeting;
        const merge = m.merges?.find((x) => x.from === a.speaker);
        if (merge) {
          m.merges = m.merges?.filter((x) => x !== merge);
          for (const s of detail.transcript?.segments ?? []) {
            if (s.original_speaker === merge.from) {
              s.speaker = merge.from;
              s.original_speaker = undefined;
            }
          }
          if (merge.speaker) m.speakers = { ...m.speakers, [merge.from]: merge.speaker };
        }
        setTimeout(() => void invalidateAll());
        return null;
      }
      case "naming_backlog":
        return namingBacklog;
      case "name_speakers_in_library": {
        const queued = namingBacklog.meetings;
        namingBacklog = { meetings: 0 };
        setTimeout(() => void invalidateAll());
        return queued;
      }
      case "names_review_frames":
        return Object.entries(reviewFrames).map(([file, url]) => ({ file, url }));
      case "apply_names":
        applyReview(a.choice as NamesChoice);
        setTimeout(() => void invalidateAll());
        return null;
      case "name_speakers": {
        detail.meeting.stages.speakers = { status: "running" };
        setTimeout(() => {
          detail.meeting.stages.speakers = { status: "done" };
          void invalidateAll();
        }, 3000);
        setTimeout(() => void invalidateAll());
        return null;
      }
      case "rename_meeting": {
        const title = String(a.title ?? "").trim();
        if (!title) throw "The title is empty.";
        const card = cards.find((c) => c.id === a.id);
        if (card) card.title = title;
        changed();
        return null;
      }
      case "set_meeting_date": {
        const card = cards.find((c) => c.id === a.id);
        if (card?.source !== "imported") throw "Only an imported recording's date can be changed.";
        const end = Date.parse(String(a.startedAt)) + (card.duration_ms ?? 0);
        if (end > Date.parse(added[card.id] ?? iso(0))) throw "It would end after it was added.";
        card.started_at = String(a.startedAt);
        dated.add(card.id);
        changed();
        return null;
      }
      case "summarize":
        writeNotes(a.from as NotesFrom);
        return null;
      case "delete_meeting":
        if (trash) return noRoom;
        deleteMeeting(a.id);
        return "in_trash";
      case "delete_meeting_permanently":
        return new Promise((r) => setTimeout(r, 1_500)).then(() => deleteMeeting(a.id));
      case "delete_notes":
        deleteNotes(String(a.at));
        return null;
      case "save_template": {
        const old = info.templates.find((t) => t.id === a.id);
        if (!old) return saveTemplate(String(a.name), String(a.prompt));
        const customized = old.builtin || old.customized;
        Object.assign(old, { ...a, builtin: false, customized });
        return old.id;
      }
      case "delete_template": {
        const original = builtins.find((t) => t.id === a.id);
        info.templates = info.templates.flatMap((t) => (t.id === a.id ? (original ?? []) : t));
        const { summary } = info.config;
        if (!original && summary.template === a.id) summary.template = "general-notes";
        setNext();
        return null;
      }
      case "notes_to_template": {
        const template = info.templates.find((t) => t.id === a.template);
        if (!template) throw "The template is gone.";
        const moved = { template: template.id, template_name: template.name };
        for (const v of notes) {
          if (v.instructions !== a.instructions) continue;
          Object.assign(v, { ...moved, instructions: undefined });
        }
        const { stages } = detail.meeting;
        const from = stages.summarize_from;
        if (stages.unwritten === a.instructions) stages.unwritten = undefined;
        if (from && "instructions" in from && from.instructions === a.instructions)
          stages.summarize_from = { template: template.id };
        setNext();
        changed();
        return null;
      }
      case "discard_instructions": {
        const { stages } = detail.meeting;
        stages.unwritten = undefined;
        if (stages.summarize_from && "instructions" in stages.summarize_from) {
          stages.summarize = { status: notes.length ? "done" : "skipped" };
          stages.summarize_from = undefined;
        }
        changed();
        return null;
      }
      case "skip_transcription": {
        const card = cards.find((c) => c.id === a.id);
        if (card) card.transcribe = "skipped";
        changed();
        return null;
      }
      case "add_meeting_tag": {
        const typed = normalizeTag(String(a.tag ?? ""));
        if (!typed) throw "The tag is empty.";
        const tag = tagCounts(cards).find((t) => sameTag(t.name, typed))?.name ?? typed;
        const card = cards.find((c) => c.id === a.id);
        if (card) card.tags = addTag(card.tags, tag);
        changed();
        return tag;
      }
      case "remove_meeting_tag": {
        const card = cards.find((c) => c.id === a.id);
        if (card) card.tags = card.tags.filter((t) => !sameTag(t, String(a.tag)));
        changed();
        return null;
      }
      case "rename_tag": {
        const to = normalizeTag(String(a.to ?? ""));
        if (!to) throw "The name is empty.";
        for (const card of cards) {
          if (!card.tags.some((t) => sameTag(t, String(a.from)) || sameTag(t, to))) continue;
          const rest = card.tags.filter((t) => !sameTag(t, String(a.from)) && !sameTag(t, to));
          card.tags = addTag(rest, to);
        }
        changed();
        return to;
      }
      case "delete_tag": {
        let n = 0;
        for (const card of cards) {
          const kept = card.tags.filter((t) => !sameTag(t, String(a.tag)));
          if (kept.length !== card.tags.length) n += 1;
          card.tags = kept;
        }
        changed();
        return n;
      }
      case "search":
        if (a.tag && !sameTag(String(a.tag), "Product") && !sameTag(String(a.tag), "Weekly"))
          return [];
        if (a.source === "imported") return [];
        return [
          {
            meeting_id: "m1",
            title: "Weekly product sync",
            started_at_ms: now - 2 * H,
            start_ms: 20_000,
            speaker: "Anna Petrova",
            snippet: "Only the \ue000analytics\ue001 events for the new signup flow…",
          },
        ];
      case "retry_failed_recordings":
        retry();
        return null;
      case "call_ui_state":
        return callUi();
      case "calls_status":
        return callsStatus;
      case "calls_update": {
        const patch = a.patch as { mode?: [string, "video" | "audio"] } | undefined;
        if (patch?.mode)
          callsStatus.modes = { ...callsStatus.modes, [patch.mode[0]]: patch.mode[1] };
        return null;
      }
      case "calls_request_permission":
        return "granted";
      case "usage_summary":
        return usageView();
      case "update_status":
      case "update_check":
        return updateStatus();
      case "update_install":
        return null;
      case "get_launch_at_login":
        return true;
      case "waveform": {
        // Speech-like loudness with pauses, the same every time.
        let seed = String(a.id ?? "m").length * 9301 + 49297;
        const rand = () => {
          seed = (seed * 9301 + 49297) % 233280;
          return seed / 233280;
        };
        const peaks = Array.from({ length: 600 }, (_, i) => {
          const pause = Math.sin(i / 7) > 0.85 || Math.sin(i / 23) > 0.95;
          return pause ? 0.05 + rand() * 0.08 : 0.35 + rand() * 0.6;
        });
        return { duration_ms: 46 * 60_000, peaks };
      }
      case "agent_clients":
        return agentClients.map((c) => ({ ...c }));
      case "other_agents":
        return otherAgents;
      case "connect_agent":
        return setAgent(a.id, "connected");
      case "disconnect_agent":
        return setAgent(a.id, "not_connected");
      case "open_agent_installer":
        // As if the user clicked Install in Claude a moment later.
        setTimeout(() => {
          const client = agentClients.find((c) => c.id === a.id);
          if (client) Object.assign(client, { connection: "connected", extension: true });
        }, 4000);
        return null;
      case "agent_extension_file":
        return "/Users/you/Library/Application Support/Offrecord/Offrecord.mcpb";
      case "audio_only_estimate":
        return { video_bytes: MEETING_VIDEO, audio_bytes: MEETING_AUDIO };
      case "keep_audio_only":
        return keepAudioOnly(a.id);
      case "trash_left_videos":
        return removeLeftVideos(a.ids as string[], false);
      case "delete_left_videos_permanently":
        return new Promise((r) => setTimeout(r, 1_500)).then(() =>
          removeLeftVideos(a.ids as string[], true),
        );
      case "storage_summary": {
        const days = Number(a.olderThanDays ?? 30);
        const older = days <= 14 ? 9 : days <= 30 ? 6 : days <= 90 ? 3 : 0;
        return {
          library: "/Users/me/Offrecord",
          usage: {
            total_bytes: 14_800_000_000,
            meetings: 31,
            video_bytes: 13_900_000_000,
            video_meetings: 24,
            left_videos: leftVideos,
          },
          older_count: older,
          older_bytes: older * 1_150_000_000,
          auto_days: null,
          running: false,
        };
      }
      case "keep_audio_only_older_than":
      case "set_auto_audio_only":
        return 0;
      case "plugin:dialog|open": {
        // The import dialog; the others choose a folder.
        const options = a.options as { directory?: boolean } | undefined;
        return options?.directory
          ? null
          : ["/Users/me/Movies/2026-12-14 10-00-00.mkv", "/Users/me/Downloads/Interview.mp4"];
      }
      case "import_files":
        return importFiles(a.paths as string[]);
      default:
        return null;
    }
  };
  if (demo) showPictures();
  if (saving === "failed") {
    setTimeout(() => {
      retry = failToSave();
      void invalidateAll();
    }, STEP_MS);
  } else if (saving != null) save();
  mockIPC(
    (cmd, args) =>
      demo
        ? demoAnswer(cmd, (args ?? {}) as Record<string, unknown>, answer(cmd, args))
        : answer(cmd, args),
    { shouldMockEvents: true },
  );
}
