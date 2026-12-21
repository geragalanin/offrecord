import type { UsageRecord } from "./api";

/** `1:05`, `12:30`, `1:02:05` */
export function formatClock(ms: number): string {
  const total = Math.max(0, Math.floor(ms / 1000));
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = total % 60;
  const ss = String(s).padStart(2, "0");
  return h ? `${h}:${String(m).padStart(2, "0")}:${ss}` : `${m}:${ss}`;
}

/** `00:12`, `01:02:05` - matches transcript timestamps. */
export function formatTimestamp(ms: number): string {
  const total = Math.max(0, Math.floor(ms / 1000));
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = total % 60;
  const pad = (n: number) => String(n).padStart(2, "0");
  return h ? `${pad(h)}:${pad(m)}:${pad(s)}` : `${pad(m)}:${pad(s)}`;
}

/** `45 min`, `1 h 20 min`, `40 s` */
export function formatDuration(ms: number | null | undefined): string {
  if (ms == null) return "";
  const minutes = Math.round(ms / 60_000);
  if (minutes < 1) return `${Math.max(1, Math.round(ms / 1000))} s`;
  if (minutes < 60) return `${minutes} min`;
  const h = Math.floor(minutes / 60);
  const m = minutes % 60;
  return m ? `${h} h ${m} min` : `${h} h`;
}

export function formatDateTime(iso: string): string {
  const d = new Date(iso);
  return d.toLocaleString(undefined, {
    month: "short",
    day: "numeric",
    year: d.getFullYear() === new Date().getFullYear() ? undefined : "numeric",
    hour: "numeric",
    minute: "2-digit",
  });
}

/** `2025-03-04T15:30`: the local time an `<input type="datetime-local">` holds. */
export function toLocalInput(iso: string): string {
  const d = new Date(iso);
  const pad = (n: number, width = 2) => String(n).padStart(width, "0");
  const day = `${pad(d.getFullYear(), 4)}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
  return `${day}T${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

/** The moment a `datetime-local` value means here, as ISO; null if it is incomplete. */
export function fromLocalInput(value: string): string | null {
  // Without an offset, a date with a time is read as local time.
  if (!/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}/.test(value)) return null;
  const d = new Date(value);
  return Number.isNaN(d.getTime()) ? null : d.toISOString();
}

/** `Dec 8`, or `Dec 8, 2025` for other years. */
export function formatDate(iso: string): string {
  const d = new Date(iso);
  return d.toLocaleDateString(undefined, {
    month: "short",
    day: "numeric",
    year: d.getFullYear() === new Date().getFullYear() ? undefined : "numeric",
  });
}

/** `just now`, `5 minutes ago`, `yesterday`, `3 days ago`, or `on Dec 8`. */
export function formatAgo(ms: number, now = Date.now()): string {
  const minutes = Math.floor((now - ms) / 60_000);
  if (minutes < 1) return "just now";
  if (minutes < 60) return minutes === 1 ? "a minute ago" : `${minutes} minutes ago`;
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return hours === 1 ? "an hour ago" : `${hours} hours ago`;
  const days = Math.floor(hours / 24);
  if (days === 1) return "yesterday";
  if (days < 7) return `${days} days ago`;
  return `on ${formatDate(new Date(ms).toISOString())}`;
}

export function formatTime(iso: string): string {
  return new Date(iso).toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit" });
}

/** Group label for the library grid: Today, Yesterday, This week, or month. */
export function dateGroup(iso: string, now = new Date()): string {
  const d = new Date(iso);
  const startOfDay = (x: Date) => new Date(x.getFullYear(), x.getMonth(), x.getDate()).getTime();
  const days = Math.round((startOfDay(now) - startOfDay(d)) / 86_400_000);
  if (days <= 0) return "Today";
  if (days === 1) return "Yesterday";
  if (days < 7) return "This week";
  return d.toLocaleDateString(undefined, {
    month: "long",
    year: d.getFullYear() === now.getFullYear() ? undefined : "numeric",
  });
}

/** Parses `[mm:ss]` / `hh:mm:ss` into ms, or null. */
export function parseTimestamp(s: string): number | null {
  const parts = s.replace(/[[\]]/g, "").trim().split(":").map(Number);
  if (!parts.length || parts.some((n) => Number.isNaN(n))) return null;
  return parts.reduce((acc, n) => acc * 60 + n, 0) * 1000;
}

/** A choice in words: "a", "a or b", "a, b or c". */
export function either(names: string[]): string {
  const last = names[names.length - 1] ?? "";
  return names.length > 1 ? `${names.slice(0, -1).join(", ")} or ${last}` : last;
}

/** Text typed into a one-line field: pasted line breaks become spaces. */
export function oneLine(text: string): string {
  return text.replace(/[^\S\n\r]*[\n\r]+\s*/g, " ");
}

export function initials(name: string): string {
  const words = name.trim().split(/\s+/).filter(Boolean);
  const first = words[0]?.[0] ?? "?";
  const second = words.length > 1 ? (words[words.length - 1]?.[0] ?? "") : "";
  return (first + second).toUpperCase();
}

/** Muted speaker colors that read well on light and dark backgrounds. */
export const SPEAKER_COLORS = [
  "#4f7df3",
  "#e0913a",
  "#2fa37a",
  "#9b6cf0",
  "#d1609a",
  "#3aa8b8",
  "#8a9a3a",
  "#c47a5a",
];

export function speakerColor(index: number): string {
  return SPEAKER_COLORS[index % SPEAKER_COLORS.length] ?? "#888";
}

export const LANGUAGES: [code: string, label: string][] = [
  ["en", "English"],
  ["ru", "Russian"],
  ["uk", "Ukrainian"],
  ["es", "Spanish"],
  ["de", "German"],
  ["fr", "French"],
  ["pt", "Portuguese"],
  ["it", "Italian"],
  ["pl", "Polish"],
  ["tr", "Turkish"],
  ["nl", "Dutch"],
  ["zh", "Chinese"],
  ["ja", "Japanese"],
  ["ko", "Korean"],
  ["ar", "Arabic"],
  ["hi", "Hindi"],
];

const PLATFORM_LABELS: Record<string, string> = {
  "google-meet": "Google Meet",
  zoom: "Zoom",
  "microsoft-teams": "Microsoft Teams",
  webex: "Webex",
  slack: "Slack",
  "browser-tab": "Browser tab",
};

/** Where a recording came from: `Google Meet`, `Microsoft Teams`, `Imported`. */
export function sourceLabel(source: "recorded" | "imported", platform: string | null): string {
  if (source === "imported") return "Imported";
  return (platform && PLATFORM_LABELS[platform]) || "Recorded";
}

/** `$0.42`, `$12.30`, `<$0.01`, `$0` */
export function formatUsd(usd: number): string {
  if (usd === 0) return "$0";
  if (usd < 0.01) return "<$0.01";
  return `$${usd.toLocaleString(undefined, { minimumFractionDigits: 2, maximumFractionDigits: 2 })}`;
}

/**
 * What processing a meeting cost: `$0.19 spent`, and what it was spent on. A
 * request to a model without a known price is named in both, not shown as $0.
 */
export function meetingCost(usage: UsageRecord[]): { spent: string; details: string } {
  const add = (records: UsageRecord[]) =>
    formatUsd(records.reduce((a, u) => a + (u.cost_usd ?? 0), 0));
  const part = (label: string, kind: UsageRecord["kind"]) => {
    const records = usage.filter((u) => u.kind === kind);
    const priced = records.filter((u) => u.cost_usd != null);
    if (records.length === priced.length) return `${label} ${add(records)}`;
    return priced.length
      ? `${label} ${add(priced)} and some at an unknown price`
      : `${label}: price unknown`;
  };
  const details = [part("Transcription", "transcription"), part("Notes", "notes")];
  // Free or not read at all: nothing to say.
  if (usage.some((u) => u.kind === "speaker_names" && u.cost_usd !== 0)) {
    details.push(part("Names from the video", "speaker_names"));
  }
  const unknown = usage.some((u) => u.cost_usd == null);
  const paid = usage.some((u) => u.cost_usd);
  let spent = `${add(usage)} spent`;
  if (unknown) spent = paid ? `${add(usage)} + unknown price` : "Price unknown";
  return { spent, details: details.join(" · ") };
}

/** `1.2 h`, `45 min` of audio. */
export function formatHours(ms: number): string {
  const minutes = ms / 60_000;
  if (minutes < 60) return `${Math.round(minutes)} min`;
  return `${(minutes / 60).toFixed(minutes < 600 ? 1 : 0)} h`;
}

/** `840 KB`, `48 MB`, `1.4 GB` (decimal units, like Finder). */
export function formatBytes(bytes: number): string {
  if (bytes < 1000) return `${bytes} B`;
  const units = ["KB", "MB", "GB", "TB"];
  let value = bytes / 1000;
  let unit = 0;
  while (value >= 1000 && unit < units.length - 1) {
    value /= 1000;
    unit += 1;
  }
  const digits = value < 10 || (unit >= 2 && value < 100) ? 1 : 0;
  return `${value.toFixed(digits)} ${units[unit]}`;
}

/** `950`, `12.4K`, `1.3M` */
export function formatCount(n: number): string {
  if (n < 1000) return String(n);
  if (n < 1_000_000) return `${(n / 1000).toFixed(n < 10_000 ? 1 : 0)}K`;
  return `${(n / 1_000_000).toFixed(1)}M`;
}
