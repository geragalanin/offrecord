/**
 * Sample data for the pictures in the README, on top of the mock: open the UI
 * with `?demo`, or take them all with `scripts/readme-screens.ts`. A tidy
 * library of a made-up team, without the errors and odd cases the mock keeps
 * for reviewing the UI. Everyone and everything here is invented: never put
 * anything from a real meeting in.
 */
import type {
  AgentClient,
  AppInfo,
  MeetingCard,
  MeetingDetail,
  OtherAgent,
  Segment,
  UsageView,
} from "../lib/api";
import type { CallAppView, CallUi } from "../lib/calls";

const params = new URLSearchParams(location.search);
export const demo = params.has("demo");

const MIN = 60_000;
const H = 60 * MIN;

/** `days` ago at a time of day, so that the pictures don't depend on when they are taken. */
function at(days: number, hours: number, minutes = 0): string {
  const d = new Date();
  d.setDate(d.getDate() - days);
  d.setHours(hours, minutes, 0, 0);
  return d.toISOString();
}

// ---------- pictures of calls ----------

interface Person {
  name: string;
  wall: string;
  skin: string;
  hair: string;
  shirt: string;
  long?: boolean;
}

const alex: Person = {
  name: "Alex Morgan",
  wall: "#3b4252",
  skin: "#e8b992",
  hair: "#4a3527",
  shirt: "#7c93b8",
};
const maya: Person = {
  name: "Maya Chen",
  wall: "#4b4453",
  skin: "#f0c9a4",
  hair: "#1f1b1d",
  shirt: "#c97b63",
  long: true,
};
const daniel: Person = {
  name: "Daniel Reed",
  wall: "#37474a",
  skin: "#8d5a3c",
  hair: "#17120f",
  shirt: "#a08c66",
};
const priya: Person = {
  name: "Priya Shah",
  wall: "#4a4a3c",
  skin: "#b97f56",
  hair: "#241812",
  shirt: "#6d9b86",
  long: true,
};

/** One tile of a call: a flat drawing of somebody in front of a wall. */
function tile(p: Person, x: number, y: number, w: number, h: number, talking: boolean): string {
  const s = Math.min(w / 190, h / 170);
  return [
    `<svg x="${x}" y="${y}" width="${w}" height="${h}" viewBox="0 0 ${w} ${h}">`,
    `<rect width="${w}" height="${h}" rx="10" fill="${p.wall}"/>`,
    `<g transform="translate(${w / 2} ${h}) scale(${s})">`,
    p.long ? `<rect x="-37" y="-124" width="74" height="92" rx="34" fill="${p.hair}"/>` : "",
    `<path d="M-72 6C-72 -34 -44 -48 0 -48S72 -34 72 6Z" fill="${p.shirt}"/>`,
    `<rect x="-13" y="-64" width="26" height="30" rx="12" fill="${p.skin}"/>`,
    `<ellipse cx="0" cy="-87" rx="27" ry="32" fill="${p.skin}"/>`,
    p.long
      ? `<path d="M-31 -80C-38 -136 38 -136 31 -80C27 -98 14 -104 -4 -104C-18 -102 -28 -94 -31 -80Z" fill="${p.hair}"/>`
      : `<path d="M-29 -90C-34 -130 34 -130 29 -90C25 -106 12 -109 0 -109S-25 -106 -29 -90Z" fill="${p.hair}"/>`,
    "</g>",
    `<rect x="9" y="${h - 29}" width="${p.name.length * 7.2 + 12}" height="20" rx="5" fill="#18181b" fill-opacity="0.6"/>`,
    `<text x="15" y="${h - 15}" font-family="-apple-system,sans-serif" font-size="12.5" font-weight="500" fill="#fff">${p.name}</text>`,
    talking
      ? `<rect x="2" y="2" width="${w - 4}" height="${h - 4}" rx="9" fill="none" stroke="#7aa7ff" stroke-width="4"/>`
      : "",
    "</svg>",
  ].join("");
}

function picture(content: string): string {
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="1280" height="720" viewBox="0 0 640 360"><rect width="640" height="360" fill="#18181b"/>${content}</svg>`;
  return `data:image/svg+xml;charset=utf-8,${encodeURIComponent(svg)}`;
}

/** Everyone in equal tiles, `talking` by index. */
function gallery(people: Person[], talking: number): string {
  const rows = people.length > 2 ? 2 : 1;
  const w = 308;
  const h = rows === 2 ? 168 : 200;
  const top = rows === 2 ? 8 : 80;
  return picture(
    people
      .map((p, i) => tile(p, 8 + (i % 2) * 316, top + Math.floor(i / 2) * 176, w, h, i === talking))
      .join(""),
  );
}

/** A shared screen next to the people. */
function sharing(people: Person[], talking: number): string {
  const bars = [46, 74, 62, 98, 118, 142]
    .map(
      (h, i) =>
        `<rect x="${52 + i * 60}" y="${262 - h}" width="36" height="${h}" rx="4" fill="${i === 5 ? "#e5484d" : "#d4d4d8"}"/>`,
    )
    .join("");
  const h = 344 / people.length;
  return picture(
    [
      `<rect x="8" y="40" width="440" height="280" rx="10" fill="#fafafa"/>`,
      `<rect x="32" y="64" width="150" height="12" rx="6" fill="#18181b"/>`,
      `<rect x="32" y="86" width="230" height="8" rx="4" fill="#d4d4d8"/>`,
      bars,
      `<rect x="32" y="274" width="392" height="2" fill="#e4e4e7"/>`,
      ...people.map((p, i) => tile(p, 456, 8 + i * h, 176, h - 8, i === talking)),
    ].join(""),
  );
}

// ---------- library ----------

function card(
  c: Pick<MeetingCard, "id" | "title" | "started_at"> & { minutes: number } & Partial<MeetingCard>,
): MeetingCard {
  const { minutes, ...rest } = c;
  return {
    duration_ms: minutes * MIN + ((minutes * 37) % 60) * 1_000,
    source: "recorded",
    platform: "google-meet",
    media_kind: "video",
    thumbnail: null,
    transcribe: "done",
    speakers: "done",
    summarize: "done",
    tags: [],
    ...rest,
  };
}

type Older = [
  days: number,
  hour: number,
  title: string,
  minutes: number,
  platform: string,
  tags: string[],
  people: Person[],
];

const older: Older[] = [
  [12, 15, "Marketing check-in", 24, "google-meet", ["Marketing"], [priya, alex]],
  [13, 10, "Weekly product sync", 35, "google-meet", ["Product", "Weekly"], [maya, daniel, alex]],
  [15, 13, "Interview: product designer", 47, "zoom", ["Hiring"], [maya, alex]],
  [17, 11, "Customer call: Lakeside", 29, "zoom", ["Customers"], [priya, daniel]],
  [20, 10, "Weekly product sync", 38, "google-meet", ["Product", "Weekly"], [daniel, maya, alex]],
  [22, 16, "Website copy review", 31, "google-meet", ["Marketing"], [alex, priya]],
  [24, 14, "Interview: support lead", 42, "zoom", ["Hiring"], [priya, alex]],
  [27, 10, "Weekly product sync", 33, "google-meet", ["Product", "Weekly"], [alex, maya, priya]],
];

const cards: MeetingCard[] = [
  card({
    id: "m1",
    title: "Weekly product sync",
    started_at: at(0, 10),
    minutes: 32,
    thumbnail: gallery([maya, daniel, alex, priya], 0),
    tags: ["Product", "Weekly"],
  }),
  card({
    id: "m2",
    title: "Customer call: Acme",
    started_at: at(0, 9),
    minutes: 27,
    platform: "zoom",
    thumbnail: gallery([priya, alex], 0),
    summarize: "running",
    tags: ["Acme", "Customers"],
  }),
  card({
    id: "m3",
    title: "Quarterly results",
    started_at: at(1, 16, 30),
    minutes: 48,
    platform: "microsoft-teams",
    thumbnail: sharing([daniel, maya], 0),
    tags: ["Company"],
  }),
  card({
    id: "m4",
    title: "Interview: backend engineer",
    started_at: at(1, 14),
    minutes: 55,
    thumbnail: gallery([daniel, alex], 0),
    tags: ["Hiring"],
  }),
  card({
    id: "m5",
    title: "Voice memo: launch ideas",
    started_at: at(1, 11, 15),
    minutes: 6,
    source: "imported",
    platform: null,
    media_kind: "audio",
    tags: ["Product"],
  }),
  card({
    id: "m6",
    title: "Design review: onboarding",
    started_at: at(8, 15),
    minutes: 41,
    thumbnail: sharing([maya, priya], 1),
    tags: ["Design", "Product"],
  }),
  card({
    id: "m7",
    title: "Acme kickoff",
    started_at: at(9, 12),
    minutes: 38,
    platform: "zoom",
    thumbnail: gallery([alex, priya, maya], 2),
    tags: ["Acme", "Customers"],
  }),
  card({
    id: "m8",
    title: "Sprint planning",
    started_at: at(10, 10, 30),
    minutes: 44,
    platform: "microsoft-teams",
    thumbnail: gallery([daniel, maya, priya, alex], 2),
    tags: ["Weekly"],
  }),
  ...older.map(([days, hour, title, minutes, platform, tags, people], i) =>
    card({
      id: `m${9 + i}`,
      title,
      started_at: at(days, hour),
      minutes,
      platform,
      thumbnail: gallery(people, i % people.length),
      tags,
    }),
  ),
];

// ---------- the sample meeting ----------

/** Who says what, and for how long (seconds). */
const talk: [speaker: string, seconds: number, text: string][] = [
  ["me", 8, "Morning, everyone. Three things today: the launch date, onboarding and pricing."],
  [
    "maya",
    12,
    "On the launch: testing finished yesterday with no big surprises, so Thursday still works for us.",
  ],
  ["me", 3, "Great. Anything that could still move it?"],
  [
    "daniel",
    14,
    "Only the new sign-up emails. The texts are ready, I need one more day to connect them. Wednesday evening at the latest.",
  ],
  ["me", 5, "Good. Then we launch on Thursday. Let's call that decided."],
  [
    "priya",
    16,
    "I talked to Acme this morning. They want to be among the first to try it, and they asked whether we can train their team.",
  ],
  ["maya", 7, "I can do that. Half an hour should be enough. Next Tuesday?"],
  ["priya", 4, "Tuesday is perfect, I'll send the invite."],
  [
    "maya",
    18,
    "About onboarding: the new version has three steps instead of seven. In the tests people finished it in under two minutes.",
  ],
  ["daniel", 9, "From my side that's about two days of work, so right after the launch."],
  ["me", 6, "Agreed. And pricing? Do we keep the free plan as it is?"],
  [
    "priya",
    13,
    "I would. Nobody asked for changes, and the customers I spoke to say it's the reason they tried us.",
  ],
  ["me", 7, "Then it stays. Priya, could you write that down for the website?"],
  ["priya", 4, "Sure, you'll have it by Friday."],
];

const PAUSE_MS = 700;

/** The conversation again and again, up to the meeting's length: the timeline shows all of it. */
function conversation(durationMs: number): Segment[] {
  const out: Segment[] = [];
  let start = 1_000;
  for (let i = 0; start < durationMs - 20_000; i++) {
    const [speaker, seconds, text] = talk[i % talk.length] as (typeof talk)[number];
    // Later rounds run longer or shorter, or the timeline would look woven.
    const round = Math.floor(i / talk.length);
    const length = seconds * 1_000 * (round ? 0.6 + ((i * 7) % 11) / 7 : 1);
    out.push({ speaker, start_ms: start, end_ms: start + length, text });
    start += length + PAUSE_MS;
  }
  return out;
}

const notes = `# Weekly product sync

The launch stays on Thursday. The new onboarding follows right after it, and the free plan doesn't change.

## Key points

- Testing is done; only the sign-up emails are left [00:28].
- Acme wants early access and training for its team [00:51].
- The new onboarding takes three steps instead of seven [01:21].

## Decisions

- Launch on Thursday [00:44].
- Keep the free plan as it is [02:12].

## Action items

- [ ] Connect the sign-up emails: **Daniel Reed**, Wednesday [00:28]
- [ ] Train the Acme team: **Maya Chen**, next Tuesday [01:08]
- [ ] Write the pricing text for the website: **Priya Shah**, Friday [02:20]
`;

const stt = { provider: "xai", model: "grok-voice-transcribe-2.0" };
const llm = { provider: "anthropic", model: "claude-sonnet-5-5" };

/** xAI's price for an hour of audio, and what Claude takes for the notes and for
 * reading the names from the video of a call like these. */
const STT_USD_PER_HOUR = 0.1;
const NOTES_USD = 0.03;
const NAMES_USD = 0.06;

const sttCost = (c: MeetingCard) => ((c.duration_ms ?? 0) / H) * STT_USD_PER_HOUR;

function detail(c: MeetingCard): MeetingDetail {
  const duration = c.duration_ms ?? 0;
  const when = new Date(Date.parse(c.started_at) + duration + 3 * MIN).toISOString();
  return {
    meeting: {
      id: c.id,
      title: c.title,
      source: c.source,
      platform: c.platform ?? undefined,
      started_at: c.started_at,
      duration_ms: duration,
      media: { kind: c.media_kind ?? "video", file: "video.mp4" },
      tracks: { mic: "tracks/mic.opus", remote: "tracks/remote.opus" },
      thumbnail: c.thumbnail ?? undefined,
      participants: [alex, maya, daniel, priya].map((p) => ({
        name: p.name,
        is_self: p === alex || undefined,
      })),
      speakers: {
        me: { name: alex.name, is_me: true },
        maya: { name: maya.name, named_by: "video" },
        daniel: { name: daniel.name, named_by: "video" },
        priya: { name: priya.name, named_by: "video" },
      },
      stages: {
        finalize: { status: "done" },
        transcribe: { status: "done" },
        speakers: { status: "done" },
        summarize: { status: "done" },
      },
      recording: { mic_captured: true },
      transcription: { ...stt, at: when },
      naming: { ...llm, at: when },
      usage: [
        {
          at: when,
          kind: "transcription",
          ...stt,
          audio_ms: duration,
          cost_usd: sttCost(c),
        },
        ...(c.media_kind === "video"
          ? [{ at: when, kind: "speaker_names" as const, ...llm, cost_usd: NAMES_USD }]
          : []),
        { at: when, kind: "notes", ...llm, cost_usd: NOTES_USD },
      ],
      tags: c.tags,
    },
    dir: `/Users/you/Offrecord/${c.title}`,
    size: { total_bytes: 268_000_000, video_bytes: 231_000_000 },
    media_path: `/Users/you/Offrecord/${c.title}/video.mp4`,
    transcript: { language: "en", ...stt, segments: conversation(duration) },
    notes: [{ ...llm, at: when, template: "general-notes", markdown: notes, main: true }],
    usual_notes: { template: "general-notes" },
    notes_again: { template: "general-notes" },
    work: null,
    estimated_cost_usd: 0.08,
    stt_provider: "xAI (Grok)",
    labels_speakers: true,
  };
}

// ---------- the rest of the app ----------

/** `?demo=recording`: a Zoom call records meanwhile. */
function appInfo(info: AppInfo): AppInfo {
  const recording = params.get("demo") === "recording";
  return {
    ...info,
    recording,
    pending_recordings: recording
      ? [
          {
            id: "p1",
            title: "Zoom meeting",
            platform: "zoom",
            started_at: new Date(Date.now() - 754_000).toISOString(),
            duration_ms: null,
            media_kind: "video",
            state: "recording",
          },
        ]
      : [],
  };
}

function agents(clients: AgentClient[]): AgentClient[] {
  const seen: Record<string, number | null> = {
    claude_desktop: 12 * MIN,
    claude_code: 2 * H,
    codex: 26 * H,
    cursor: null,
  };
  return clients.map((c) => {
    const ago = seen[c.id] ?? null;
    return {
      ...c,
      connection: ago == null ? "not_connected" : "connected",
      // Claude Desktop connects with an extension, the others in their settings.
      extension: c.id === "claude_desktop",
      in_config: c.id !== "claude_desktop" && ago != null,
      error: null,
      last_seen_ms: ago == null ? null : Date.now() - ago,
    };
  });
}

const otherAgents: OtherAgent[] = [
  { name: "Visual Studio Code", last_seen_ms: Date.now() - 5 * H },
];

/** What the meetings of the library cost, all of them within the last 30 days. */
function usage(view: UsageView): UsageView {
  const by_meeting = cards.map((c) => ({
    meeting_id: c.id,
    title: c.title,
    last_at: c.started_at,
    transcription_usd: sttCost(c),
    notes_usd: NOTES_USD + (c.media_kind === "video" ? NAMES_USD : 0),
  }));
  const days = new Map<string, number>();
  for (const m of by_meeting) {
    const date = m.last_at.slice(0, 10);
    days.set(date, (days.get(date) ?? 0) + m.transcription_usd + m.notes_usd);
  }
  const by_day = [...days].map(([date, usd]) => ({ date, usd }));
  const month = new Date().toISOString().slice(0, 7);
  const sum = (values: number[]) => values.reduce((a, b) => a + b, 0);
  const transcription_usd = sum(by_meeting.map((m) => m.transcription_usd));
  const notes_usd = sum(by_meeting.map((m) => m.notes_usd));
  const audio_ms = sum(cards.map((c) => c.duration_ms ?? 0));
  const tokens = cards.length * 41_000;
  const requests = cards.length;
  return {
    ...view,
    summary: {
      total_usd: transcription_usd + notes_usd,
      transcription_usd,
      notes_usd,
      audio_ms,
      tokens,
      meetings: cards.length,
      unpriced_requests: 0,
      by_provider: [
        { provider: stt.provider, transcription_usd, notes_usd: 0, audio_ms, tokens: 0, requests },
        { provider: llm.provider, transcription_usd: 0, notes_usd, audio_ms: 0, tokens, requests },
      ],
      by_meeting,
      by_day,
      this_month_usd: sum(by_day.filter((d) => d.date.startsWith(month)).map((d) => d.usd)),
    },
  };
}

const zoom: CallAppView = {
  id: "zoom",
  name: "Zoom",
  short_name: "Zoom",
  call_noun: "meeting",
  icon: null,
};

const callUi: CallUi = {
  mode: "prompt",
  app: zoom,
  shown_at_ms: Date.now(),
  expires_at_ms: null,
  record_mic: true,
  video: true,
};

/** Lets the drawn pictures stand in for files of the library. */
export function showPictures() {
  const internals = (
    window as unknown as {
      __TAURI_INTERNALS__: { convertFileSrc: (path: string, protocol?: string) => string };
    }
  ).__TAURI_INTERNALS__;
  const convert = internals.convertFileSrc;
  internals.convertFileSrc = (path, protocol) => {
    const i = path.indexOf("data:image/");
    return i < 0 ? convert(path, protocol) : path.slice(i);
  };
}

/** The demo's answer to a command in place of the mock's. */
export function demoAnswer(cmd: string, args: Record<string, unknown>, mocked: unknown): unknown {
  switch (cmd) {
    case "app_info":
      return appInfo(mocked as AppInfo);
    case "list_meetings":
      return structuredClone(cards);
    case "get_meeting":
      return detail(cards.find((c) => c.id === args.id) ?? (cards[0] as MeetingCard));
    case "agent_clients":
      return agents(mocked as AgentClient[]);
    case "other_agents":
      return otherAgents;
    case "usage_summary":
      return usage(mocked as UsageView);
    case "call_ui_state":
      return callUi;
    default:
      return mocked;
  }
}
