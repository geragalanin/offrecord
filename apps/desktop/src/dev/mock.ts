/**
 * Development-only mock of the Tauri backend, so the UI can be designed and
 * reviewed in a regular browser (`bun run dev`, then open localhost:1420).
 * Never loaded inside the app.
 */
import { mockConvertFileSrc, mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import type { AppInfo, MeetingCard, MeetingDetail } from "../lib/api";
import type { CallAppView, CallsStatus, CallUi } from "../lib/calls";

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
  },
  {
    id: "m2",
    title: "Интервью: бэкенд-разработчик",
    started_at: iso(5 * H),
    duration_ms: 62 * 60_000,
    source: "recorded",
    platform: "google-meet",
    media_kind: "video",
    thumbnail: null,
    transcribe: "running",
    summarize: "pending",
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
      has_key: false,
      needs_key: true,
      key_url: "",
      stt_models: [],
      llm_models: ["openrouter/auto"],
      stt_usd_per_hour: null,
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
    { provider: "xai", name: "xAI (Grok)", model: "grok-voice-transcribe-2.0" },
    { provider: "openai", name: "OpenAI", model: "gpt-4o-transcribe-diarize" },
  ],
  stt_error: null,
  llm_chain: [
    { provider: "anthropic", name: "Anthropic (Claude)", model: "claude-opus-5-5" },
    { provider: "openai", name: "OpenAI", model: "gpt-6.2-sol" },
    { provider: "xai", name: "xAI (Grok)", model: "grok-4.7" },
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
    transcription: { provider: "xai", model: "grok-voice-transcribe-2.0", at: iso(H) },
    summary: {
      provider: "anthropic",
      model: "claude-opus-5-5",
      at: iso(H),
      template: "general-notes",
    },
  },
  dir: "/Users/you/Offrecord/2026/2026-12-08 14.30 Weekly product sync",
  media_path: null,
  transcript: {
    language: "en",
    provider: "xai",
    model: "grok-voice-transcribe-2.0",
    segments: lines.map(([speaker, start, text], i) => ({
      speaker,
      start_ms: start,
      end_ms: (lines[i + 1]?.[1] ?? start + 8000) - 500,
      text,
    })),
  },
  notes: null,
  summary_markdown:
    "# Weekly product sync\n\nThe team confirmed the Friday release and agreed to start the onboarding redesign next sprint.\n\n## Key points\n\n- QA signed off; the release stays on Friday [00:09].\n- Analytics events for the new signup flow are the only blocker [00:20].\n- Onboarding mockups are final; the checklist moves into the sidebar [00:44].\n\n## Decisions\n\n- Ship the release first, start onboarding next sprint [01:02].\n\n## Action items\n\n- [ ] Merge the signup analytics events — **Sergey Ivanov** (due Wednesday) [00:31]\n- [ ] Write and share the release notes — **Anna Petrova** (due Thursday) [01:11]\n",
  busy: false,
  estimated_cost_usd: 0.08,
  stt_provider: "xAI (Grok)",
};

const teams: CallAppView = {
  id: "microsoft-teams",
  name: "Microsoft Teams",
  short_name: "Teams",
  call_noun: "call",
  icon: null,
};

/** Preview a call window state with `prompt.html?ui=prompt|recording|starting|saved|error`. */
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
      };
    case "permissions":
      return { mode, app: teams, rows: 4 };
    case "starting":
      return { mode, app: teams };
    case "saved":
      return { mode, app: teams, needs_key: true };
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
      };
  }
}

const callsStatus: CallsStatus = {
  unsupported: null,
  detect: true,
  record_mic: true,
  record_video: true,
  shrink_prompt: false,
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

export function install() {
  mockWindows("main");
  mockConvertFileSrc("macos");
  mockIPC((cmd, args) => {
    const a = (args ?? {}) as Record<string, unknown>;
    switch (cmd) {
      case "app_info":
        return info;
      case "list_meetings":
        return cards;
      case "get_meeting": {
        const card = cards.find((c) => c.id === a.id);
        if (a.id === "m1" || !card) return detail;
        return {
          ...detail,
          meeting: {
            ...detail.meeting,
            id: card.id,
            title: card.title,
            source: card.source,
            stages: {
              finalize: { status: "done" },
              transcribe:
                card.transcribe === "failed"
                  ? { status: "failed", error: "xai returned HTTP 402: Insufficient balance" }
                  : { status: card.transcribe },
              summarize: { status: card.summarize },
            },
            summary: undefined,
          },
          transcript: card.transcribe === "done" ? detail.transcript : null,
          summary_markdown: card.summarize === "done" ? detail.summary_markdown : null,
        };
      }
      case "search":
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
      case "calls_request_permission":
        return "granted";
      case "plugin:event|listen":
        return 1;
      default:
        return null;
    }
  });
}
