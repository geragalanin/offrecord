/**
 * Development-only mock of the Tauri backend, so the UI can be designed and
 * reviewed in a regular browser (`bun run dev`, then open localhost:1420).
 * Never loaded inside the app.
 */
import { emit } from "@tauri-apps/api/event";
import { mockConvertFileSrc, mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import type { AgentClient, AppInfo, MeetingCard, MeetingDetail, OtherAgent } from "../lib/api";
import type { CallAppView, CallsStatus, CallUi } from "../lib/calls";
import { invalidateAll } from "../lib/data";
import { normalizeTag, sameTag, tagCounts } from "../lib/tags";
import type { UpdateStatus } from "../lib/updates";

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
    summarize: "done",
    tags: ["Design", "Product"],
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
    summarize: "pending",
    tags: [],
  },
];

const info: AppInfo = {
  version: "0.1.0",
  config: {
    library_dir: "/Users/you/Offrecord",
    theme: "system",
    auto_transcribe: true,
    auto_summarize: true,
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
    },
    {
      id: "openai",
      name: "OpenAI",
      has_key: true,
      needs_key: true,
      key_url: "",
      stt_models: ["gpt-4o-transcribe-diarize", "whisper-1"],
      llm_models: ["gpt-6.2-sol", "gpt-6.2-astra", "gpt-6-luna"],
      stt_usd_per_hour: 0.36,
    },
    {
      id: "anthropic",
      name: "Anthropic (Claude)",
      has_key: true,
      needs_key: true,
      key_url: "",
      stt_models: [],
      llm_models: ["claude-opus-5-5", "claude-sonnet-5-5", "claude-haiku-5-5"],
      stt_usd_per_hour: null,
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
    },
  ],
  stt_chain: [
    { provider: "openrouter", name: "OpenRouter", model: "elevenlabs/scribe-v2" },
    { provider: "xai", name: "xAI (Grok)", model: "grok-voice-transcribe-2.0" },
    { provider: "openai", name: "OpenAI", model: "gpt-4o-transcribe-diarize" },
  ],
  stt_error: null,
  llm_chain: [
    { provider: "anthropic", name: "Anthropic (Claude)", model: "claude-opus-5-5" },
    { provider: "openai", name: "OpenAI", model: "gpt-6.2-sol" },
    { provider: "xai", name: "xAI (Grok)", model: "grok-4.7" },
    { provider: "openrouter", name: "OpenRouter", model: "openrouter/auto" },
  ],
  llm_error: null,
  templates: [
    {
      id: "general-notes",
      name: "General notes",
      description: "Summary, key points, decisions and next steps for any meeting",
      prompt: "…",
      builtin: true,
    },
    {
      id: "key-takeaways",
      name: "Key takeaways",
      description: "The few insights and decisions that matter most",
      prompt: "…",
      builtin: true,
    },
    {
      id: "action-items",
      name: "Action items",
      description: "Who does what by when, with context",
      prompt: "…",
      builtin: true,
    },
    {
      id: "questions-answers",
      name: "Questions and answers",
      description: "Every question asked and how it was answered",
      prompt: "…",
      builtin: true,
    },
  ],
  extension_id: "dliknlimicbmmofejghbldneclgkofel",
  extension_dir: "/Users/you/offrecord/apps/extension/.output/chrome-mv3",
  host_installed: true,
  mcp_path: "/Users/you/Library/Application Support/Offrecord/bin/offrecord-mcp",
  recording: true,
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
    start_ms: start,
    end_ms: (all[i + 1]?.[1] ?? start + 8000) - 500,
    text,
  }));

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
      s2: { name: "Anna Petrova" },
      s3: { name: "Sergey Ivanov" },
    },
    stages: {
      finalize: { status: "done" },
      transcribe: { status: "done" },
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
        kind: "notes",
        provider: "anthropic",
        model: "claude-opus-5-5",
        input_tokens: 21_000,
        output_tokens: 1_400,
        cost_usd: 0.112,
      },
    ],
    transcription: { provider: "xai", model: "grok-voice-transcribe-2.0", at: iso(H) },
    summary: {
      provider: "anthropic",
      model: "claude-opus-5-5",
      at: iso(H),
      template: "general-notes",
    },
  },
  dir: "/Users/you/Offrecord/2026/2026-12-08 14.30 Weekly product sync",
  size: { total_bytes: 1_468_000_000, video_bytes: 1_420_000_000 },
  media_path: "/Users/you/Offrecord/2026/2026-12-08 14.30 Weekly product sync/video.mp4",
  transcript: {
    language: "en",
    provider: "xai",
    model: "grok-voice-transcribe-2.0",
    segments,
  },
  notes: null,
  summary_markdown:
    "# Weekly product sync\n\nThe team confirmed the Friday release and agreed to start the onboarding redesign next sprint.\n\n## Key points\n\n- QA signed off; the release stays on Friday [00:09].\n- Analytics events for the new signup flow are the only blocker [00:20].\n- Onboarding mockups are final; the checklist moves into the sidebar [00:44].\n\n## Decisions\n\n- Ship the release first, start onboarding next sprint [01:02].\n\n## Action items\n\n- [ ] Merge the signup analytics events — **Sergey Ivanov** (due Wednesday) [00:31]\n- [ ] Write and share the release notes — **Anna Petrova** (due Thursday) [01:11]\n",
  busy: false,
  estimated_cost_usd: 0.17,
  stt_provider: "OpenRouter",
};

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
      return { mode, app: teams, needs_key: new URLSearchParams(location.search).has("key") };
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
  modes: { zoom: "audio" },
  records_video: true,
  apps: [
    {
      id: "microsoft-teams",
      name: "Microsoft Teams",
      short_name: "Teams",
      ask: true,
      installed: true,
      icon: null,
    },
    { id: "zoom", name: "Zoom", short_name: "Zoom", ask: true, installed: true, icon: null },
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

function addTag(tags: string[], tag: string): string[] {
  return tags.some((t) => sameTag(t, tag))
    ? tags
    : [...tags, tag].sort((a, b) => a.toLowerCase().localeCompare(b.toLowerCase()));
}

/** `?broken`: files don't play, and the last one of an import fails. */
const broken = new URLSearchParams(location.search).has("broken");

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

export function install() {
  mockWindows("main");
  mockConvertFileSrc("macos");
  hideMediaErrors();
  const answer = (cmd: string, args: unknown) => {
    const a = (args ?? {}) as Record<string, unknown>;
    switch (cmd) {
      case "app_info":
        return info;
      case "list_meetings":
        // A copy, as the backend sends: the UI must see the changes.
        return structuredClone(cards);
      case "get_meeting": {
        const card = cards.find((c) => c.id === a.id);
        if (!card) return detail;
        if (a.id === "m1") return { ...detail, meeting: { ...detail.meeting, tags: card.tags } };
        return {
          ...detail,
          meeting: {
            ...detail.meeting,
            id: card.id,
            title: card.title,
            source: card.source,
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
              summarize: { status: card.summarize },
            },
            summary: undefined,
            tags: card.tags,
          },
          size:
            card.media_kind === "audio" ? { total_bytes: 21_400_000, video_bytes: 0 } : detail.size,
          media_path:
            card.media_kind === "audio" ? `${detail.dir}/${card.title}.m4a` : detail.media_path,
          transcript: card.transcribe === "done" ? detail.transcript : null,
          summary_markdown: card.summarize === "done" ? detail.summary_markdown : null,
        };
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
        return [
          {
            meeting_id: "m1",
            title: "Weekly product sync",
            started_at_ms: now - 2 * H,
            start_ms: 20_000,
            speaker: "Anna Petrova",
            snippet: "Only the «analytics» events for the new signup flow…",
          },
        ];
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
        return { video_bytes: 1_420_000_000, audio_bytes: 43_000_000 };
      case "keep_audio_only":
        return { video_bytes: 1_420_000_000, audio_bytes: 43_000_000, in_trash: true, note: null };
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
  mockIPC(answer, { shouldMockEvents: true });
}
