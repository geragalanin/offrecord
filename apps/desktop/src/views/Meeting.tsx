import { save } from "@tauri-apps/plugin-dialog";
import {
  AlertCircle,
  ArrowLeft,
  ArrowRight,
  AudioLines,
  ChevronDown,
  Download,
  FolderOpen,
  LocateFixed,
  Merge,
  MoreHorizontal,
  Pencil,
  RefreshCw,
  ScanFace,
  Search,
  Sparkles,
  Split,
  Trash2,
  Users,
} from "lucide-react";
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import ReactMarkdown from "react-markdown";
import remarkGfm from "remark-gfm";
import { MediaPlayer, useSpans } from "../components/MediaPlayer";
import { MeetingDate } from "../components/MeetingDate";
import { MeetingTitle } from "../components/MeetingTitle";
import { PlayerColumn } from "../components/PlayerColumn";
import { MeetingTags } from "../components/Tags";
import {
  Badge,
  Button,
  clsx,
  Dialog,
  Input,
  Menu,
  Notice,
  PillTabs,
  Select,
  Spinner,
} from "../components/ui";
import {
  type AppInfo,
  type AudioOnlyEstimate,
  api,
  type ChosenBy,
  errorText,
  type KeptAudio,
  type MeetingDetail,
  type NamesReview,
  type ProviderInfo,
  type Segment,
  type UsageRecord,
} from "../lib/api";
import { useMeeting, useMeetings, useReviewFrames } from "../lib/data";
import { followDelta, isVisible } from "../lib/follow";
import {
  either,
  formatBytes,
  formatClock,
  formatDate,
  formatDuration,
  formatTimestamp,
  formatUsd,
  initials,
  parseTimestamp,
  sourceLabel,
  speakerColor,
} from "../lib/format";
import { isEnter } from "../lib/keys";
import {
  asRead,
  changeFor,
  choiceOf,
  type Decisions,
  endsAs,
  fateOf,
  isKept,
  keep,
  left,
  match,
  type Present,
  restName,
  reviewSummary,
  stillFits,
  upToDate,
} from "../lib/review";
import type { Router } from "../lib/route";
import { tagCounts } from "../lib/tags";

type Seek = (ms: number) => void;

function providerName(info: AppInfo, id: string): string {
  return info.providers.find((p) => p.id === id)?.name ?? id;
}

function ProducedBy({ info, p, what }: { info: AppInfo; p?: ProviderInfo; what: string }) {
  if (!p) return null;
  return (
    <div className="text-[12px] text-fg-subtle">
      {what} by {providerName(info, p.provider)} · {p.model}
      {p.failed?.length ? (
        <span title={p.failed.map((f) => `${f.provider}: ${f.error}`).join("\n")}>
          {" "}
          (after {p.failed.map((f) => providerName(info, f.provider)).join(", ")} failed)
        </span>
      ) : null}
    </div>
  );
}

// ---------- keep audio only ----------

function KeepAudioOnlyDialog({
  meetingId,
  open,
  onOpenChange,
  onDone,
}: {
  meetingId: string;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onDone: (kept: KeptAudio) => void;
}) {
  const [estimate, setEstimate] = useState<AudioOnlyEstimate | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [running, setRunning] = useState(false);

  useEffect(() => {
    if (!open) return;
    setEstimate(null);
    setError(null);
    api.audioOnlyEstimate(meetingId).then(setEstimate, (e) => setError(errorText(e)));
  }, [open, meetingId]);

  const run = async () => {
    setRunning(true);
    setError(null);
    try {
      const kept = await api.keepAudioOnly(meetingId);
      onOpenChange(false);
      onDone(kept);
    } catch (e) {
      setError(errorText(e));
    } finally {
      setRunning(false);
    }
  };

  return (
    <Dialog
      open={open}
      onOpenChange={(v) => {
        if (!running) onOpenChange(v);
      }}
      title="Keep only the audio?"
      description={
        estimate
          ? `The video (${formatBytes(estimate.video_bytes)}) goes to the Trash. Offrecord keeps the audio (about ${formatBytes(estimate.audio_bytes)}), the transcript and the notes.`
          : "Checking the recording…"
      }
      footer={
        <>
          <Button onClick={() => onOpenChange(false)} disabled={running}>
            Cancel
          </Button>
          <Button
            variant="primary"
            disabled={!estimate}
            loading={running}
            onClick={() => void run()}
          >
            {running ? "Saving audio…" : "Keep audio only"}
          </Button>
        </>
      }
    >
      <p className="text-[13px] text-fg-muted">
        The space is freed once you empty the Trash. To do this for many recordings at once, use
        Settings → Storage.
      </p>
      {error ? (
        <Notice tone="danger" className="mt-3">
          {error}
        </Notice>
      ) : null}
    </Dialog>
  );
}

// ---------- speakers ----------

/** The row of lines the transcript gives to nobody. */
const NOBODY = "unknown";

/** Lines without a speaker that the user gave no name either. */
const isNobody = (row: SpeakerRow | undefined) => row?.id === NOBODY && row.name === "Unknown";

interface SpeakerRow {
  id: string;
  name: string;
  /** The name was read from the video (or typed by the user). */
  namedBy?: ChosenBy;
  color: string;
  talkMs: number;
  segments: Segment[];
  /** Speakers merged into this one, who can be separated again. */
  merged: { from: string; name: string; by: ChosenBy }[];
}

function useSpeakers(detail: MeetingDetail): SpeakerRow[] {
  return useMemo(() => {
    const segs = detail.transcript?.segments ?? [];
    const rows = new Map<string, SpeakerRow>();
    for (const s of segs) {
      const id = s.speaker ?? NOBODY;
      let row = rows.get(id);
      if (!row) {
        row = {
          id,
          name: detail.meeting.speakers?.[id]?.name ?? (id === NOBODY ? "Unknown" : id),
          namedBy: detail.meeting.speakers?.[id]?.named_by,
          color: speakerColor(rows.size),
          talkMs: 0,
          segments: [],
          merged: (detail.meeting.merges ?? [])
            .filter((m) => m.into === id)
            .map((m) => ({ from: m.from, name: m.speaker?.name ?? m.from, by: m.by })),
        };
        rows.set(id, row);
      }
      row.talkMs += Math.max(0, s.end_ms - s.start_ms);
      row.segments.push(s);
    }
    return [...rows.values()];
  }, [detail]);
}

function SpeakerTimeline({
  speakers,
  durationMs,
  onSeek,
  onRename,
  onMerge,
  onSeparate,
}: {
  speakers: SpeakerRow[];
  durationMs: number;
  onSeek: Seek;
  onRename: (row: SpeakerRow) => void;
  onMerge: (row: SpeakerRow) => void;
  onSeparate: (from: string) => void;
}) {
  // Speakers whose merges are listed. Folded until asked for: once the
  // speakers are right, nobody needs them.
  const [listed, setListed] = useState<Record<string, boolean>>({});
  const total = speakers.reduce((a, s) => a + s.talkMs, 0) || 1;
  const span = Math.max(durationMs, ...speakers.flatMap((s) => s.segments.map((x) => x.end_ms)), 1);
  return (
    <div className="flex flex-col gap-3">
      {speakers.map((s) => (
        <div key={s.id} data-speaker className="group/row">
          <div className="mb-1.5 flex items-center gap-2 text-[13px]">
            <span className="h-2 w-2 rounded-full" style={{ background: s.color }} />
            <button
              type="button"
              onClick={() => onRename(s)}
              className="group inline-flex items-center gap-1 font-medium hover:underline"
              title={s.namedBy === "video" ? "Name read from the video. Rename" : "Rename speaker"}
            >
              {s.name}
              {s.namedBy === "video" ? (
                <ScanFace className="h-3 w-3 text-fg-subtle" aria-label="Read from the video" />
              ) : null}
              <Pencil className="h-3 w-3 opacity-0 transition-opacity group-hover:opacity-60" />
            </button>
            {s.merged.length ? (
              <button
                type="button"
                aria-expanded={!!listed[s.id]}
                onClick={() => setListed((l) => ({ ...l, [s.id]: !l[s.id] }))}
                className="inline-flex items-center gap-0.5 rounded-md px-1.5 py-0.5 text-[12px] text-fg-subtle hover:bg-subtle hover:text-fg"
                title={`Includes ${s.merged.map((m) => m.name).join(", ")}`}
              >
                {s.merged.length} merged
                <ChevronDown
                  className={clsx("h-3 w-3 transition-transform", listed[s.id] && "rotate-180")}
                />
              </button>
            ) : null}
            {speakers.length > 1 ? (
              <button
                type="button"
                onClick={() => onMerge(s)}
                className="inline-flex items-center gap-1 rounded-md px-1.5 py-0.5 text-[12px] text-fg-subtle opacity-0 transition-opacity group-hover/row:opacity-100 hover:bg-subtle hover:text-fg focus-visible:opacity-100"
                title="The same person as another speaker"
              >
                <Merge className="h-3 w-3" />
                Merge
              </button>
            ) : null}
            <span className="flex-1" />
            <span className="tabular text-[12px] text-fg-muted">
              {Math.round((s.talkMs / total) * 100)}% · {formatDuration(s.talkMs)}
            </span>
          </div>
          <div className="relative h-2 overflow-hidden rounded-full bg-subtle">
            {s.segments.map((seg) => (
              <button
                key={`${seg.start_ms}-${seg.end_ms}`}
                type="button"
                aria-label={`Play from ${formatClock(seg.start_ms)}`}
                onClick={() => onSeek(seg.start_ms)}
                className="absolute top-0 h-full hover:opacity-70"
                style={{
                  left: `${(seg.start_ms / span) * 100}%`,
                  width: `max(2px, ${((seg.end_ms - seg.start_ms) / span) * 100}%)`,
                  background: s.color,
                }}
              />
            ))}
          </div>
          {(listed[s.id] ? s.merged : []).map((m) => (
            <div
              key={m.from}
              className="mt-1.5 flex items-center gap-1.5 text-[12px] text-fg-subtle"
            >
              <Merge className="h-3 w-3 shrink-0" />
              <span className="truncate">
                Includes {m.name}
                {m.by === "video" ? ", matched by the video" : ""}
              </span>
              <button
                type="button"
                onClick={() => onSeparate(m.from)}
                className="inline-flex shrink-0 items-center gap-1 rounded-md px-1.5 py-0.5 hover:bg-subtle hover:text-fg"
                title={`Give ${m.name}'s lines back to ${m.name}`}
              >
                <Split className="h-3 w-3" />
                Separate
              </button>
            </div>
          ))}
        </div>
      ))}
    </div>
  );
}

/**
 * Why the others share one name, or nobody has any: the model that made the
 * transcript doesn't tell voices apart. Says which providers do.
 */
function MixedVoices({
  detail,
  info,
  speakers,
  onSettings,
}: {
  detail: MeetingDetail;
  info: AppInfo;
  speakers: SpeakerRow[];
  onSettings: (section: "keys" | "transcription") => void;
}) {
  if (detail.labels_speakers !== false) return null;
  const nobody = speakers.every(isNobody);
  // A name the video or the user gave them settles it.
  const others = speakers.some((s) => s.id === "remote" && s.name === "Others");
  // The video may still tell who they are.
  const reading =
    detail.work?.kind === "reading_names" || detail.meeting.stages.speakers?.status === "running";
  if (!(nobody || others) || reading) return null;
  // The video named those it clearly showed.
  const some = speakers.some((s) => s.id.startsWith("remote-"));
  const made = detail.transcript?.provider;
  const provider = info.providers.find((p) => p.id === made)?.name;
  const able = info.providers.filter((p) => p.labels_speakers && p.id !== made);
  const ready = able.filter((p) => p.has_key);
  // Settings may have changed since, or the first provider failed that time.
  const next = info.stt_chain[0];
  const link = (section: "keys" | "transcription", label: string) => (
    <button
      type="button"
      onClick={() => onSettings(section)}
      className="underline underline-offset-2 hover:text-fg"
    >
      {label}
    </button>
  );
  return (
    <Notice className={nobody ? undefined : "mt-3"}>
      {provider ?? "This model"} doesn't tell voices apart
      {nobody
        ? ", so this transcript has no speakers"
        : some
          ? ". Lines are “Others” where the video doesn't clearly show who talks"
          : ", so everyone but you is “Others”"}
      .{" "}
      {next?.labels_speakers ? (
        `For separate speakers, transcribe again with ${next.name}.`
      ) : ready.length ? (
        <>
          For separate speakers, choose {either(ready.map((p) => p.name))} in{" "}
          {link("transcription", "Settings → Transcription")} and transcribe again.
        </>
      ) : able.length ? (
        <>
          For separate speakers, add a key for {either(able.map((p) => p.name))} in{" "}
          {link("keys", "Settings → API keys")} and transcribe again.
        </>
      ) : null}
    </Notice>
  );
}

/**
 * Reads who is talking from frames of the video: shown while it runs, and
 * as a button to run it again (or for the first time, when it was off).
 */
function NameFromVideo({
  detail,
  info,
  onError,
}: {
  detail: MeetingDetail;
  info: AppInfo;
  onError: (e: string) => void;
}) {
  const { meeting } = detail;
  // After a run the user asked for: was there anything new?
  const [phase, setPhase] = useState<"idle" | "asked" | "working" | "settled">("idle");
  const working =
    detail.work?.kind === "reading_names" || meeting.stages.speakers?.status === "running";
  useEffect(() => {
    setPhase((p) =>
      p === "asked" && working ? "working" : p === "working" && !working ? "settled" : p,
    );
  }, [working]);
  // That run found something: once applied, "no new names" would be wrong.
  const found = !!meeting.names_review;
  useEffect(() => {
    if (found) setPhase("idle");
  }, [found]);
  if (meeting.media?.kind !== "video" || !detail.media_path || !detail.transcript) return null;
  // A review waiting for the user has its own banner.
  if (meeting.names_review) return null;
  if (meeting.stages.speakers?.status === "running") {
    return (
      <span className="inline-flex items-center gap-1.5 text-[12px] text-fg-muted">
        <Spinner className="h-3 w-3" /> Reading names from the video…
      </span>
    );
  }
  if (detail.work?.kind === "reading_names") {
    return <span className="text-[12px] text-fg-muted">Waiting to read names from the video</span>;
  }
  const read = meeting.stages.speakers?.status === "done";
  const nothingNew = phase === "settled" && read;
  return (
    <span className="inline-flex items-center gap-2">
      {nothingNew ? (
        <span className="text-[12px] text-fg-subtle">No new names in the video</span>
      ) : null}
      <button
        type="button"
        disabled={!!detail.work || !!info.llm_error}
        onClick={() => {
          setPhase("asked");
          void api.nameSpeakers(meeting.id).catch((e) => {
            setPhase("idle");
            onError(errorText(e));
          });
        }}
        className="inline-flex items-center gap-1 rounded-md px-1.5 py-0.5 text-[12px] text-fg-muted hover:bg-subtle hover:text-fg disabled:pointer-events-none disabled:opacity-50"
        title={
          info.llm_error ??
          "Shows a few frames to your notes provider to read who is talking, in the background. You review the names before anything changes."
        }
      >
        <ScanFace className="h-3 w-3" />
        {read ? "Read names again" : "Name from video"}
      </button>
    </span>
  );
}

/** Names read from the video are ready: the way to the review. */
function NamesReviewBanner({ review, onReview }: { review: NamesReview; onReview: () => void }) {
  return (
    <div className="mb-3 flex items-center gap-3 rounded-lg border border-border bg-subtle px-3 py-2.5 text-[13px]">
      <ScanFace className="h-4 w-4 shrink-0 text-fg-muted" />
      <span className="min-w-0 flex-1">
        Names from the video are ready: {reviewSummary(review)}. Nothing changes until you apply
        them.
      </span>
      <Button size="sm" variant="primary" onClick={onReview}>
        Review
      </Button>
    </div>
  );
}

/** When a speaker talks, as a thin bar. */
function MiniTimeline({
  segments,
  span,
  color,
}: {
  segments: Segment[];
  span: number;
  color: string;
}) {
  return (
    <div className="relative h-1.5 min-w-0 flex-1 overflow-hidden rounded-full bg-subtle">
      {segments.map((s) => (
        <span
          key={`${s.start_ms}-${s.end_ms}`}
          className="absolute top-0 h-full transition-colors"
          style={{
            left: `${(s.start_ms / span) * 100}%`,
            width: `max(2px, ${((s.end_ms - s.start_ms) / span) * 100}%)`,
            background: color,
          }}
        />
      ))}
    </div>
  );
}

/**
 * The speakers of a review: the transcript's, with the lines that the video
 * shows to be another person's as a row of their own.
 */
function reviewRows(rows: SpeakerRow[], review: NamesReview): SpeakerRow[] {
  const withLines = (row: SpeakerRow, segments: Segment[]) => ({
    ...row,
    segments,
    talkMs: segments.reduce((ms, s) => ms + Math.max(0, s.end_ms - s.start_ms), 0),
  });
  let colors = rows.length;
  return rows
    .filter((r) => r.id !== NOBODY)
    .flatMap((row) => {
      const splits = review.splits?.filter((s) => s.from === row.id) ?? [];
      const moved = new Set(splits.flatMap((s) => s.lines));
      const own = row.segments.filter((s) => !moved.has(s.start_ms));
      // Its other lines went elsewhere since: no more two people.
      if (!own.length) return [row];
      return [
        withLines(row, own),
        ...splits.map((split, i) =>
          withLines(
            {
              ...row,
              id: split.id,
              name: `${row.name}, part ${i + 2}`,
              color: speakerColor(colors++),
              merged: [],
            },
            row.segments.filter((s) => split.lines.includes(s.start_ms)),
          ),
        ),
      ];
    })
    .filter((row) => row.segments.length);
}

/** Why the video leaves a speaker as it is. */
const WHY = {
  short: "too little talk for a frame",
  unread: "not clear in the video",
  room: "in the room with you",
  unsure: "not clear whose lines these are",
};

/**
 * Before and after for names read from the video: each speaker as now, what
 * it would become, when it talks and the frames that show it. The user keeps
 * or drops each change, corrects a name, and says who a speaker is where the
 * video doesn't; nothing changes before Apply.
 */
function NamesReviewDialog({
  detail,
  info,
  rows: speakers,
  open,
  onClose,
}: {
  detail: MeetingDetail;
  info: AppInfo;
  rows: SpeakerRow[];
  open: boolean;
  onClose: () => void;
}) {
  const { meeting } = detail;
  const read = meeting.names_review;
  const { data: images } = useReviewFrames(meeting.id, read?.info.at, open);
  const urls = useMemo(() => new Map((images ?? []).map((i) => [i.file, i.url])), [images]);
  const rows = useMemo(() => (read ? reviewRows(speakers, read) : []), [speakers, read]);
  const now: Present = useMemo(
    () => ({
      shown: rows.map((r) => r.id),
      mine: rows.filter((r) => meeting.speakers?.[r.id]?.is_me).map((r) => r.id),
      named: rows.filter((r) => r.namedBy === "user").map((r) => r.id),
      merges: meeting.merges ?? [],
    }),
    [rows, meeting.speakers, meeting.merges],
  );
  /** What was read, for the speakers as they are now. */
  const review = useMemo(() => read && upToDate(read, now), [read, now]);
  const [made, setDecisions] = useState<Decisions>(asRead);
  const [rewrite, setRewrite] = useState(true);
  const [zoom, setZoom] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  // biome-ignore lint/correctness/useExhaustiveDependencies: start over once per review
  useEffect(() => {
    setDecisions(asRead);
    setZoom(null);
    setError(null);
  }, [read?.info.at]);

  if (!review) return null;
  const decisions = stillFits(review, made, now);
  const ids = now.shown;
  const rowOf = (id: string) => rows.find((r) => r.id === id);
  const selfName = meeting.participants?.find((p) => p.is_self)?.name;
  /** What the speaker who has `id`'s lines in the end is called. */
  const finalName = (id: string): string => {
    const end = endsAs(review, decisions, id);
    const fate = fateOf(review, decisions, end);
    if (fate.kind === "named") return fate.name;
    if (fate.kind === "me") {
      const change = changeFor(review, end);
      return selfName ?? (change?.kind === "me" ? change.name : undefined) ?? "Me";
    }
    return restName(review, decisions, end) ?? rowOf(end)?.name ?? end;
  };
  const after = left(review, decisions, ids);
  const before = speakers.filter((r) => r.id !== NOBODY).length;
  const { changes, choice } = choiceOf(review, decisions, ids);
  const span = Math.max(
    meeting.duration_ms ?? 0,
    ...rows.flatMap((r) => r.segments.map((s) => s.end_ms)),
    1,
  );
  const hasNotes = !!detail.summary_markdown;
  const setName = (id: string, name: string) =>
    setDecisions((d) => ({ ...d, names: { ...d.names, [id]: name } }));
  const pick = (id: string, value: string) =>
    setDecisions((d) =>
      match(review, d, id, value === "stays" ? undefined : value === "name" ? "" : value),
    );

  const apply = async () => {
    setBusy(true);
    setError(null);
    try {
      await api.applyNames(meeting.id, choice, hasNotes && rewrite && changes > 0);
      onClose();
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Dialog
      open={open}
      onOpenChange={(o) => !o && onClose()}
      width="max-w-2xl"
      title="Names from the video"
      description={`Read from ${review.frames_read} frames by ${providerName(info, review.info.provider)} · ${review.info.model}. Untick what is wrong or correct a name; nothing changes until you apply.`}
      footer={
        <>
          <Button onClick={onClose}>Later</Button>
          <Button
            variant="primary"
            loading={busy}
            disabled={!!detail.work}
            onClick={() => void apply()}
          >
            {changes
              ? `Apply ${changes === 1 ? "1 change" : `${changes} changes`}`
              : "Keep everything as is"}
          </Button>
        </>
      }
    >
      <div className="max-h-[min(58vh,560px)] divide-y divide-border overflow-y-auto rounded-lg border border-border">
        {rows.map((r) => {
          const c = changeFor(review, r.id);
          const picked = decisions.picks[r.id];
          const on = isKept(review, decisions, r.id);
          const unclear = review.unclear?.find((u) => u.speaker === r.id);
          const voice = review.splits?.find((s) => s.id === r.id)?.from;
          const fate = fateOf(review, decisions, r.id);
          const end = endsAs(review, decisions, r.id);
          const target = end === r.id ? undefined : rowOf(end);
          const frames = c?.frames.length ? c.frames : (unclear?.frames ?? []);
          const zoomed = frames.find((f) => f.file === zoom);
          const settled = meeting.speakers?.[r.id]?.is_me
            ? "you, by your microphone"
            : r.namedBy === "user" && !voice
              ? "named by you"
              : null;
          const rest = restName(review, decisions, r.id);
          const why = unclear
            ? WHY[unclear.why]
            : r.namedBy === "video"
              ? "the video agrees"
              : WHY.unread;
          const longest = r.segments.reduce((a, b) =>
            b.end_ms - b.start_ms > a.end_ms - a.start_ms ? b : a,
          );
          return (
            <div key={r.id} className="px-3 py-2.5">
              {review.splits?.some((s) => s.from === r.id) ? (
                <p className="mb-2 pl-[26px] text-[12px] text-fg-muted">
                  The video shows several people talking as {r.name}. Lines go to whoever is marked.
                </p>
              ) : null}
              <div className="flex items-center gap-2.5">
                {c ? (
                  <input
                    type="checkbox"
                    checked={on}
                    onChange={(e) => setDecisions((d) => keep(review, d, r.id, e.target.checked))}
                    aria-label={`Apply the change for ${r.name}`}
                    className="h-4 w-4 shrink-0 accent-[var(--fg)]"
                  />
                ) : (
                  <span className="w-4 shrink-0" />
                )}
                <span className="flex w-36 shrink-0 items-center gap-1.5 text-[13px]">
                  <span className="h-2 w-2 shrink-0 rounded-full" style={{ background: r.color }} />
                  <span
                    className={clsx(
                      "truncate",
                      (target || finalName(r.id) !== r.name) && "text-fg-muted line-through",
                    )}
                  >
                    {r.name}
                  </span>
                </span>
                <ArrowRight
                  className={clsx(
                    "h-3.5 w-3.5 shrink-0",
                    settled ? "text-transparent" : "text-fg-muted",
                  )}
                />
                <div className="flex min-w-0 flex-1 items-center gap-2 text-[13px]">
                  {on && fate.kind === "named" ? (
                    <Input
                      value={decisions.names[r.id] ?? fate.name}
                      onChange={(e) => setName(r.id, e.target.value)}
                      aria-label={`New name for ${r.name}`}
                      className="h-7"
                    />
                  ) : on && fate.kind === "same" ? (
                    <span className="inline-flex min-w-0 items-center gap-1.5">
                      Same person as
                      <span
                        className="h-2 w-2 shrink-0 rounded-full"
                        style={{ background: target?.color }}
                      />
                      <span className="truncate font-medium">{finalName(end)}</span>
                    </span>
                  ) : on && fate.kind === "me" ? (
                    <span>You{finalName(r.id) === "Me" ? "" : ` (${finalName(r.id)})`}</span>
                  ) : settled ? (
                    <span className="text-[12px] text-fg-subtle">Stays: {settled}</span>
                  ) : (
                    <>
                      <Select
                        ariaLabel={`Who is ${r.name}`}
                        value={picked === "" ? "name" : picked ? end : "stays"}
                        onChange={(v) => pick(r.id, v)}
                        options={[
                          {
                            value: "stays",
                            label: voice
                              ? `Stays with ${rowOf(voice)?.name ?? voice}`
                              : c
                                ? `Stays ${r.name}`
                                : `${rest ? `Becomes ${rest}` : "Stays"}: ${why}`,
                          },
                          ...after
                            .filter((id) => id !== r.id)
                            .map((id) => ({
                              value: id,
                              label: `Same person as ${finalName(id)}`,
                            })),
                          { value: "name", label: "Someone else…" },
                        ]}
                        onCloseAutoFocus={(e) => {
                          // Straight to the name after "Someone else…".
                          const field = document.getElementById(`review-name-${r.id}`);
                          if (!field) return;
                          e.preventDefault();
                          field.focus();
                        }}
                        className={clsx("h-7", picked === "" ? "w-36 shrink-0" : "w-full")}
                      />
                      {picked === "" ? (
                        <Input
                          id={`review-name-${r.id}`}
                          value={decisions.names[r.id] ?? ""}
                          onChange={(e) => setName(r.id, e.target.value)}
                          placeholder="Name"
                          aria-label={`New name for ${r.name}`}
                          className="h-7"
                        />
                      ) : null}
                    </>
                  )}
                </div>
                <span className="tabular w-14 shrink-0 text-right text-[12px] text-fg-muted">
                  {formatDuration(r.talkMs)}
                </span>
              </div>
              <div className="mt-2 flex items-center gap-3 pl-[26px]">
                <MiniTimeline
                  segments={r.segments}
                  span={span}
                  color={target ? target.color : r.color}
                />
                {frames.length ? (
                  <div className="flex shrink-0 gap-1.5">
                    {frames.map((f) => {
                      const url = urls.get(f.file);
                      return (
                        <button
                          key={f.file}
                          type="button"
                          onClick={() => setZoom(zoom === f.file ? null : f.file)}
                          className={clsx(
                            "relative overflow-hidden rounded-md border",
                            zoom === f.file ? "border-fg" : "border-border hover:border-fg-subtle",
                          )}
                          title={`The frame at ${formatClock(f.at_ms)}`}
                        >
                          {url ? (
                            <img
                              src={url}
                              alt=""
                              className="h-11 w-[78px] object-cover"
                              draggable={false}
                            />
                          ) : (
                            <span className="flex h-11 w-[78px] items-center justify-center bg-subtle">
                              <ScanFace className="h-3.5 w-3.5 text-fg-subtle" />
                            </span>
                          )}
                          <span className="tabular absolute right-0.5 bottom-0.5 rounded bg-black/70 px-1 text-[10px] text-white">
                            {formatClock(f.at_ms)}
                          </span>
                        </button>
                      );
                    })}
                  </div>
                ) : null}
              </div>
              {unclear && !frames.length ? (
                <p className="mt-1.5 truncate pl-[26px] text-[12px] text-fg-muted">
                  At {formatClock(longest.start_ms)}: “{longest.text}”
                </p>
              ) : null}
              {zoomed ? (
                <div
                  className="mt-2 pl-[26px]"
                  ref={(el) => el?.scrollIntoView({ block: "nearest", behavior: "smooth" })}
                >
                  {urls.get(zoomed.file) ? (
                    <img
                      src={urls.get(zoomed.file)}
                      alt={`The frame at ${formatClock(zoomed.at_ms)}`}
                      className="w-full rounded-lg border border-border"
                      draggable={false}
                    />
                  ) : (
                    <Notice>
                      {meeting.media?.kind === "video"
                        ? "This frame is no longer kept. Read the names again to see it."
                        : "This frame was removed with the video."}
                    </Notice>
                  )}
                  <p className="mt-1 text-[12px] text-fg-muted">
                    At {formatClock(zoomed.at_ms)}, while {r.name} talked alone: the call app marks
                    who is talking.
                  </p>
                </div>
              ) : null}
            </div>
          );
        })}
      </div>
      <p className="mt-3 text-[12px] text-fg-muted">
        After: {after.length === 1 ? "1 speaker" : `${after.length} speakers`}
        {after.length !== before ? ` (now ${before})` : ""}: {after.map(finalName).join(", ")}
      </p>
      {hasNotes ? (
        <label className="mt-3 flex items-start gap-2.5 text-[13px]">
          <input
            type="checkbox"
            checked={rewrite}
            disabled={!changes}
            onChange={(e) => setRewrite(e.target.checked)}
            className="mt-0.5 h-4 w-4 shrink-0 accent-[var(--fg)]"
          />
          <span>
            Write the notes again with the new names
            <span className="block text-[12px] text-fg-muted">
              One more request to your AI notes provider, with the same template.
            </span>
          </span>
        </label>
      ) : null}
      {detail.work ? (
        <Notice className="mt-3">Wait until processing finishes to apply the names.</Notice>
      ) : null}
      {error ? (
        <Notice tone="danger" className="mt-3">
          {error}
        </Notice>
      ) : null}
    </Dialog>
  );
}

function RenameSpeaker({
  row,
  participants,
  canMerge,
  onClose,
  onSave,
  onMerge,
}: {
  row: SpeakerRow | null;
  participants: string[];
  canMerge: boolean;
  onClose: () => void;
  onSave: (name: string) => Promise<void>;
  onMerge: () => void;
}) {
  const [name, setName] = useState("");
  const [busy, setBusy] = useState(false);
  useEffect(() => setName(row?.name ?? ""), [row]);
  const submit = async (value: string) => {
    if (!value.trim()) return;
    setBusy(true);
    await onSave(value.trim());
    setBusy(false);
  };
  return (
    <Dialog
      open={row !== null}
      onOpenChange={(o) => !o && onClose()}
      title="Rename speaker"
      description="Applies to the whole meeting."
      footer={
        <>
          <Button onClick={onClose}>Cancel</Button>
          <Button variant="primary" loading={busy} onClick={() => void submit(name)}>
            Save
          </Button>
        </>
      }
    >
      <Input
        autoFocus
        value={name}
        onChange={(e) => setName(e.target.value)}
        onKeyDown={(e) => isEnter(e) && void submit(name)}
      />
      {participants.length ? (
        <div className="mt-3 flex flex-wrap gap-1.5">
          {participants.map((p) => (
            <button
              key={p}
              type="button"
              onClick={() => void submit(p)}
              className="rounded-full border border-border px-2.5 py-1 text-[12px] hover:bg-subtle"
            >
              {p}
            </button>
          ))}
        </div>
      ) : null}
      {canMerge ? (
        <button
          type="button"
          onClick={onMerge}
          className="mt-4 inline-flex items-center gap-1.5 text-[12px] text-fg-muted hover:text-fg"
        >
          <Merge className="h-3 w-3" />
          The same person as another speaker? Merge them
        </button>
      ) : null}
    </Dialog>
  );
}

/**
 * Makes one speaker the same person as another: a long recording is
 * transcribed in parts, and someone who said nothing where two parts meet
 * can come out as two speakers.
 */
function MergeSpeaker({
  row,
  speakers,
  onClose,
  onMerge,
}: {
  row: SpeakerRow | null;
  speakers: SpeakerRow[];
  onClose: () => void;
  onMerge: (into: SpeakerRow) => Promise<void>;
}) {
  const [into, setInto] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  // A new speaker to merge: nothing picked yet.
  useEffect(() => {
    if (row) setInto(null);
  }, [row]);
  const others = speakers.filter((s) => s.id !== row?.id && s.id !== NOBODY);
  const target = others.find((s) => s.id === into) ?? null;
  const merge = async () => {
    if (!target) return;
    setBusy(true);
    await onMerge(target);
    setBusy(false);
  };
  return (
    <Dialog
      open={row !== null}
      onOpenChange={(o) => !o && onClose()}
      title={`Merge ${row?.name ?? "speaker"}`}
      description={`Who is ${row?.name ?? "this"}? Their lines move to the speaker you pick, who keeps their name.`}
      footer={
        <>
          <Button onClick={onClose}>Cancel</Button>
          <Button variant="primary" disabled={!target} loading={busy} onClick={() => void merge()}>
            {target ? `Merge into ${target.name}` : "Merge"}
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-1.5">
        {others.map((s) => (
          <button
            key={s.id}
            type="button"
            onClick={() => setInto(s.id)}
            aria-pressed={into === s.id}
            className={clsx(
              "flex items-start gap-2.5 rounded-lg border px-3 py-2 text-left",
              into === s.id ? "border-fg bg-subtle" : "border-border hover:bg-subtle",
            )}
          >
            <span
              className="mt-1.5 h-2 w-2 shrink-0 rounded-full"
              style={{ background: s.color }}
            />
            <span className="min-w-0 flex-1">
              <span className="flex items-baseline gap-2 text-[13px]">
                <span className="truncate font-medium">{s.name}</span>
                <span className="tabular shrink-0 text-[12px] text-fg-muted">
                  {formatDuration(s.talkMs)}
                </span>
              </span>
              {s.segments[0] ? (
                <span className="block truncate text-[12px] text-fg-muted">
                  “{s.segments[0].text}”
                </span>
              ) : null}
            </span>
          </button>
        ))}
      </div>
      <p className="mt-3 text-[12px] text-fg-subtle">You can separate them again later.</p>
    </Dialog>
  );
}

// ---------- notes ----------

/** Why notes can't be written just now, or that they come by themselves. */
function notesWaitFor({ work, transcript, summary_markdown }: MeetingDetail): string | null {
  switch (work?.kind) {
    case "transcribing":
      return "Notes are written from the transcript, and the meeting is being transcribed.";
    case "reading_names":
      if (!work.notes_follow)
        return "The speakers' names are being read from the video. You can write notes after that.";
      return `${summary_markdown ? "New notes" : "Notes"} come next, once the speakers' names are read from the video.`;
    case "keeping_audio":
      // Without a transcript the panel says what has to come first.
      if (!transcript) return null;
      return "The video is being replaced by its audio. You can write notes after that.";
    default:
      return null;
  }
}

function NotesPanel({
  detail,
  info,
  onSeek,
}: {
  detail: MeetingDetail;
  info: AppInfo;
  onSeek: Seek;
}) {
  const { meeting } = detail;
  const stage = meeting.stages.summarize;
  const [template, setTemplate] = useState(
    meeting.summary?.template ?? info.config.summary.template,
  );
  const [error, setError] = useState<string | null>(null);
  const running = stage.status === "running" || detail.work?.kind === "writing_notes";
  const hasTranscript = !!detail.transcript;
  const waits = running ? null : notesWaitFor(detail);
  const follow = detail.work?.kind === "reading_names" && detail.work.notes_follow;
  // The notes still use the automatic names ("Speaker 2").
  const namesNewer =
    !!detail.summary_markdown &&
    !!meeting.naming &&
    !!meeting.summary &&
    Date.parse(meeting.naming.at) > Date.parse(meeting.summary.at) &&
    (Object.values(meeting.speakers ?? {}).some((s) => s.named_by === "video") ||
      (meeting.merges ?? []).some((m) => m.by === "video"));

  const write = async () => {
    setError(null);
    try {
      await api.summarize(meeting.id, template);
    } catch (e) {
      setError(errorText(e));
    }
  };

  const controls = (
    <div className="flex items-center gap-2">
      <Select
        ariaLabel="Template"
        value={template}
        onChange={setTemplate}
        options={info.templates.map((t) => ({ value: t.id, label: t.name, hint: t.description }))}
        className="w-48"
      />
      <Button
        variant={detail.summary_markdown ? "secondary" : "primary"}
        onClick={() => void write()}
        loading={running}
        disabled={!hasTranscript || !!info.llm_error || !!detail.work}
      >
        {!running ? <Sparkles className="h-3.5 w-3.5" /> : null}
        {detail.summary_markdown ? "Regenerate" : "Write notes"}
      </Button>
    </div>
  );

  // Make "[12:05]" timestamps in notes clickable. Links open in the browser:
  // a plain one would take the app's own window to the website.
  const components = useMemo(
    () => ({
      a: ({ href, children }: { href?: string; children?: React.ReactNode }) => (
        <a href={href} target="_blank" rel="noreferrer">
          {children}
        </a>
      ),
      // Never loaded: the notes are written from what others said, and the
      // address of a picture could carry some of it to a website.
      img: ({ alt }: { alt?: string }) => (alt ? <em>{alt}</em> : null),
      p: ({ children }: { children?: React.ReactNode }) => <p>{linkTimes(children, onSeek)}</p>,
      li: ({ children }: { children?: React.ReactNode }) => <li>{linkTimes(children, onSeek)}</li>,
    }),
    [onSeek],
  );

  return (
    <div className="flex flex-col gap-4">
      {controls}
      {error ? <Notice tone="danger">{error}</Notice> : null}
      {!hasTranscript && detail.work?.kind !== "transcribing" ? (
        <Notice>Notes are written from the transcript. Transcribe the meeting first.</Notice>
      ) : null}
      {info.llm_error && hasTranscript ? <Notice tone="danger">{info.llm_error}</Notice> : null}
      {stage.status === "failed" && stage.error && !follow ? (
        <Notice tone="danger">
          <AlertCircle className="mr-1.5 inline h-3.5 w-3.5" />
          {stage.error}
        </Notice>
      ) : null}
      {running ? (
        <div className="flex items-center gap-2 text-[13px] text-fg-muted">
          <Spinner /> Writing notes…
        </div>
      ) : null}
      {waits && !info.llm_error ? <p className="text-[13px] text-fg-muted">{waits}</p> : null}
      {namesNewer && !running && !detail.work ? (
        <Notice>
          Speaker names were read from the video after these notes were written.{" "}
          <button type="button" onClick={() => void write()} className="font-medium underline">
            Write them again
          </button>
        </Notice>
      ) : null}
      {detail.summary_markdown ? (
        <>
          <article className="prose-notes selectable text-[14px]">
            <ReactMarkdown remarkPlugins={[remarkGfm]} components={components}>
              {detail.summary_markdown}
            </ReactMarkdown>
          </article>
          <ProducedBy info={info} p={meeting.summary} what="Written" />
        </>
      ) : null}
    </div>
  );
}

/** Replaces `[mm:ss]` in text children with buttons that seek. */
function linkTimes(children: React.ReactNode, onSeek: Seek): React.ReactNode {
  const walk = (node: React.ReactNode): React.ReactNode => {
    if (typeof node !== "string") return node;
    const parts = node.split(/(\[\d{1,2}:\d{2}(?::\d{2})?\])/g);
    if (parts.length === 1) return node;
    return parts.map((p, i) => {
      const ms = /^\[\d/.test(p) ? parseTimestamp(p) : null;
      return ms == null ? (
        p
      ) : (
        <button
          // biome-ignore lint/suspicious/noArrayIndexKey: split of one string
          key={i}
          type="button"
          onClick={() => onSeek(ms)}
          className="tabular rounded px-1 text-[12px] text-fg-muted ring-1 ring-border hover:text-fg"
        >
          {p.slice(1, -1)}
        </button>
      );
    });
  };
  return Array.isArray(children) ? children.map(walk) : walk(children);
}

// ---------- transcript ----------

interface Block {
  speaker: string;
  segments: Segment[];
}

/** Marks the column that scrolls the transcript on its own in a wide window. */
const SCROLL_COLUMN = "data-scroll-column";
const SCROLL_KEYS = new Set(["ArrowUp", "ArrowDown", "PageUp", "PageDown", "Home", "End"]);

/** The transcript's scrolling ancestor: its own column, or the page in a narrow window. */
function scrollBox(el: HTMLElement | null): HTMLElement | null {
  for (let p = el?.parentElement ?? null; p; p = p.parentElement) {
    const overflow = getComputedStyle(p).overflowY;
    if (overflow === "auto" || overflow === "scroll") return p;
  }
  return null;
}

/** Keys in a text field move the caret, not the transcript. */
function isEditing(target: EventTarget | null): boolean {
  return (
    target instanceof HTMLElement &&
    (target.isContentEditable || ["INPUT", "TEXTAREA", "SELECT"].includes(target.tagName))
  );
}

function TranscriptPanel({
  detail,
  info,
  speakers,
  currentMs,
  mediaRef,
  onSeek,
}: {
  detail: MeetingDetail;
  info: AppInfo;
  speakers: SpeakerRow[];
  currentMs: number;
  mediaRef: React.RefObject<HTMLMediaElement | null>;
  onSeek: Seek;
}) {
  const { meeting, transcript } = detail;
  const stage = meeting.stages.transcribe;
  const [filter, setFilter] = useState("");
  // Whether the view follows playback. Scrolling the line being played out of
  // view stops it; scrolling back to it, playback reaching the lines on
  // screen, or a seek starts it again.
  const [follow, setFollow] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const activeRef = useRef<HTMLSpanElement | null>(null);
  const listRef = useRef<HTMLDivElement | null>(null);
  const barRef = useRef<HTMLDivElement | null>(null);
  // When the user last scrolled by hand (wheel, touch, keys, scroll bar), to
  // tell their scrolling from ours and never pull the view while they scroll.
  const userAt = useRef(0);
  const dragging = useRef(false);
  // The match at the top of the screen when the search is cleared, and how far
  // below the search bar it was, so the full transcript opens around it.
  const anchor = useRef<{ start: number; offset: number } | null>(null);
  const lastActive = useRef<number | null>(null);
  const filtering = filter.trim() !== "";

  const blocks = useMemo(() => {
    const out: Block[] = [];
    const q = filter.trim().toLowerCase();
    for (const s of transcript?.segments ?? []) {
      if (q && !s.text.toLowerCase().includes(q)) continue;
      const speaker = s.speaker ?? NOBODY;
      const last = out[out.length - 1];
      // Lines of nobody in particular stay apart, each with its time.
      if (last && last.speaker === speaker && speaker !== NOBODY && !q) last.segments.push(s);
      else out.push({ speaker, segments: [s] });
    }
    return out;
  }, [transcript, filter]);

  const activeStart = useMemo(() => {
    if (currentMs <= 0) return null;
    const segs = transcript?.segments ?? [];
    let found: number | null = null;
    for (const s of segs) {
      if (s.start_ms <= currentMs) found = s.start_ms;
      else break;
    }
    return found;
  }, [transcript, currentMs]);

  /** The scroller and its visible part, below the sticky search bar. */
  const viewport = useCallback(() => {
    const box = scrollBox(listRef.current);
    if (!box) return null;
    const b = box.getBoundingClientRect();
    const bar = barRef.current?.getBoundingClientRect();
    return { box, view: { top: Math.max(b.top, bar?.bottom ?? b.top), bottom: b.bottom } };
  }, []);

  /** The viewport and the line being played. */
  const measure = useCallback(() => {
    const v = viewport();
    const line = activeRef.current;
    if (!v || !line) return null;
    const r = line.getBoundingClientRect();
    return { ...v, line: { top: r.top, bottom: r.bottom } };
  }, [viewport]);

  const changeFilter = (value: string) => {
    if (filtering && !value.trim()) {
      const v = viewport();
      const lines = listRef.current?.querySelectorAll<HTMLElement>("[data-start]") ?? [];
      const top = v && [...lines].find((l) => l.getBoundingClientRect().bottom > v.view.top);
      anchor.current =
        v && top
          ? {
              start: Number(top.dataset.start),
              offset: top.getBoundingClientRect().top - v.view.top,
            }
          : null;
    }
    setFilter(value);
  };

  const reveal = useCallback(() => {
    const m = measure();
    if (!m) return;
    const mode = m.box.hasAttribute(SCROLL_COLUMN) ? "column" : "page";
    const delta = followDelta(m.view, m.line, mode);
    if (!delta) return;
    // Glide to nearby lines; jump when the line is a screen or more away.
    const smooth = Math.abs(delta) < m.view.bottom - m.view.top;
    m.box.scrollBy({ top: delta, behavior: smooth ? "smooth" : "auto" });
  }, [measure]);

  const userScrolling = useCallback(
    () => dragging.current || performance.now() - userAt.current < 1000,
    [],
  );

  // A layout effect, so the transcript never shows a frame at the wrong place.
  useLayoutEffect(() => {
    const moved = activeStart !== lastActive.current;
    lastActive.current = activeStart;
    if (filtering) return;
    const found = anchor.current;
    anchor.current = null;
    if (found) {
      // Back from a search: keep the match on screen. Unless it is the line
      // being played, the view stops following until the user comes back.
      const v = viewport();
      const line = listRef.current?.querySelector(`[data-start="${found.start}"]`);
      if (v && line) {
        v.box.scrollTop += line.getBoundingClientRect().top - v.view.top - found.offset;
        if (found.start !== activeStart) {
          setFollow(false);
          return;
        }
      }
    }
    if (activeStart == null || userScrolling()) return;
    if (!follow) {
      // Only playback moving onto the lines on screen brings following back.
      if (!moved) return;
      const m = measure();
      if (!m || !isVisible(m.view, m.line)) return;
      setFollow(true);
    }
    reveal();
  }, [activeStart, follow, filtering, measure, reveal, userScrolling, viewport]);

  useEffect(() => {
    const box = () => scrollBox(listRef.current);
    const mark = (e: Event) => {
      const b = box();
      if (b && e.target instanceof Node && b.contains(e.target)) userAt.current = performance.now();
    };
    // A press on the scroller itself (not on its content) is its scroll bar.
    const press = (e: PointerEvent) => {
      if (e.target === box()) {
        dragging.current = true;
        userAt.current = performance.now();
      }
    };
    const release = () => {
      dragging.current = false;
    };
    const key = (e: KeyboardEvent) => {
      if (SCROLL_KEYS.has(e.key) && !isEditing(e.target)) userAt.current = performance.now();
    };
    const scrolled = (e: Event) => {
      if (e.target !== box() || !userScrolling()) return;
      const m = measure();
      if (m) setFollow(isVisible(m.view, m.line));
    };
    window.addEventListener("wheel", mark, { passive: true });
    window.addEventListener("touchmove", mark, { passive: true });
    window.addEventListener("pointerdown", press);
    window.addEventListener("pointerup", release);
    window.addEventListener("keydown", key);
    // Scroll events don't bubble; capture sees the column's and the page's.
    document.addEventListener("scroll", scrolled, true);
    return () => {
      window.removeEventListener("wheel", mark);
      window.removeEventListener("touchmove", mark);
      window.removeEventListener("pointerdown", press);
      window.removeEventListener("pointerup", release);
      window.removeEventListener("keydown", key);
      document.removeEventListener("scroll", scrolled, true);
    };
  }, [measure, userScrolling]);

  // A seek (the player, the speaker timeline, a timestamp) moves playback
  // somewhere new: show it.
  // biome-ignore lint/correctness/useExhaustiveDependencies: media_path changes when the element mounts
  useEffect(() => {
    const el = mediaRef.current;
    if (!el) return;
    const seeking = () => setFollow(true);
    el.addEventListener("seeking", seeking);
    return () => el.removeEventListener("seeking", seeking);
  }, [mediaRef, detail.media_path]);

  const transcribe = async () => {
    setError(null);
    try {
      await api.transcribe(meeting.id);
    } catch (e) {
      setError(errorText(e));
    }
  };

  const skip = async () => {
    setError(null);
    try {
      await api.skipTranscription(meeting.id);
    } catch (e) {
      setError(errorText(e));
    }
  };

  const running = stage.status === "running" || detail.work?.kind === "transcribing";

  if (!transcript) {
    return (
      <div className="flex flex-col gap-3">
        {stage.status === "skipped" && !running ? (
          <p className="text-[13px] text-fg-muted">You chose not to transcribe this meeting.</p>
        ) : null}
        {stage.status === "failed" && stage.error ? (
          <Notice tone="danger">
            <AlertCircle className="mr-1.5 inline h-3.5 w-3.5" />
            {stage.error}
          </Notice>
        ) : null}
        {error ? <Notice tone="danger">{error}</Notice> : null}
        {info.stt_error ? <Notice tone="danger">{info.stt_error}</Notice> : null}
        {running ? (
          <div className="flex items-center gap-2 text-[13px] text-fg-muted">
            <Spinner /> Transcribing with {detail.stt_provider ?? "your provider"}… Long meetings
            can take a few minutes.
          </div>
        ) : (
          <div className="flex items-center gap-3">
            <Button
              variant="primary"
              onClick={() => void transcribe()}
              disabled={!!detail.work || !!info.stt_error}
            >
              {stage.status === "failed" ? "Try again" : "Transcribe"}
            </Button>
            {detail.stt_provider ? (
              <span className="text-[12px] text-fg-muted">
                with {detail.stt_provider}
                {detail.estimated_cost_usd != null
                  ? ` · about $${detail.estimated_cost_usd < 0.01 ? "0.01" : detail.estimated_cost_usd.toFixed(2)}`
                  : ""}
              </span>
            ) : null}
            {stage.status === "failed" || stage.status === "pending" ? (
              <Button className="ml-auto" onClick={() => void skip()} disabled={!!detail.work}>
                Don't transcribe
              </Button>
            ) : null}
          </div>
        )}
      </div>
    );
  }

  const speakerOf = (id: string) => speakers.find((s) => s.id === id);

  return (
    <div className="flex flex-col">
      <div ref={barRef} className="sticky top-0 z-10 flex items-center gap-2 bg-bg pb-3">
        <div className="relative flex-1">
          <Search className="pointer-events-none absolute top-1/2 left-2.5 h-3.5 w-3.5 -translate-y-1/2 text-fg-subtle" />
          <Input
            value={filter}
            onChange={(e) => changeFilter(e.target.value)}
            placeholder="Find in transcript"
            className="pl-8"
          />
        </div>
        {!follow && activeStart != null && !filtering ? (
          <Button
            onClick={() => {
              setFollow(true);
              reveal();
            }}
            title="Show the line being played and follow playback again"
          >
            <LocateFixed className="h-3.5 w-3.5" />
            Back to current
          </Button>
        ) : null}
      </div>
      <div ref={listRef} className="selectable flex flex-col gap-5">
        {blocks.map((b) => {
          const sp = speakerOf(b.speaker);
          const first = b.segments[0] as Segment;
          const time = (
            <button
              type="button"
              onClick={() => onSeek(first.start_ms)}
              className="tabular text-[12px] text-fg-subtle hover:text-fg"
            >
              {formatTimestamp(first.start_ms)}
            </button>
          );
          const text = (
            <p className="text-[14px] leading-relaxed">
              {b.segments.map((s) => {
                const active = s.start_ms === activeStart;
                return (
                  // biome-ignore lint/a11y/noStaticElementInteractions: double-click to seek is a shortcut; the timestamp button is the accessible control
                  <span
                    key={s.start_ms}
                    ref={active ? activeRef : undefined}
                    data-start={s.start_ms}
                    onDoubleClick={() => onSeek(s.start_ms)}
                    className={clsx("rounded-sm transition-colors", active ? "bg-muted" : "")}
                  >
                    {s.text}{" "}
                  </span>
                );
              })}
            </p>
          );
          // The transcript doesn't say who spoke: the time and the words.
          if (isNobody(sp)) {
            return (
              <div key={`${b.speaker}-${first.start_ms}`} className="flex gap-3">
                <div className="w-12 shrink-0 text-right leading-[23px]">{time}</div>
                <div className="min-w-0 flex-1">{text}</div>
              </div>
            );
          }
          return (
            <div key={`${b.speaker}-${first.start_ms}`} className="flex gap-3">
              <div
                className="mt-0.5 flex h-7 w-7 shrink-0 items-center justify-center rounded-full text-[11px] font-semibold text-white"
                style={{ background: sp?.color ?? "#888" }}
              >
                {initials(sp?.name ?? "?")}
              </div>
              <div className="min-w-0 flex-1">
                <div className="mb-0.5 flex items-center gap-2 text-[13px]">
                  <span className="font-medium">{sp?.name ?? b.speaker}</span>
                  {time}
                </div>
                {text}
              </div>
            </div>
          );
        })}
        {!blocks.length ? (
          <div className="text-[13px] text-fg-muted">No lines match “{filter}”.</div>
        ) : null}
      </div>
      <div className="mt-3">
        <ProducedBy info={info} p={meeting.transcription} what="Transcribed" />
      </div>
    </div>
  );
}

/** How much space the meeting takes, with the video's part in the tooltip. */
function DiskSize({ size }: { size: MeetingDetail["size"] }) {
  const { total_bytes: total, video_bytes: video } = size;
  if (!total) return null;
  const other = Math.max(0, total - video);
  const parts = `video ${formatBytes(video)} · other files ${formatBytes(other)}`;
  return (
    <span className="tabular" title={video ? `On disk: ${parts}` : "On disk"}>
      {formatBytes(total)}
    </span>
  );
}

/** What processing this meeting cost so far. */
function CostBadge({ usage }: { usage?: UsageRecord[] }) {
  if (!usage?.length) return null;
  const sum = (kind: UsageRecord["kind"]) =>
    usage.filter((u) => u.kind === kind).reduce((a, u) => a + (u.cost_usd ?? 0), 0);
  const stt = sum("transcription");
  const notes = sum("notes");
  const names = sum("speaker_names");
  return (
    <span
      className="tabular"
      title={`Transcription ${formatUsd(stt)} · Notes ${formatUsd(notes)}${
        names ? ` · Names from the video ${formatUsd(names)}` : ""
      } (estimate)`}
    >
      {formatUsd(stt + notes + names)} spent
    </span>
  );
}

// ---------- page ----------

export function MeetingView({
  id,
  at,
  review,
  router,
  info,
}: {
  id: string;
  at?: number;
  /** Open the review of names read from the video (see `Route`). */
  review?: number;
  router: Router;
  info: AppInfo;
}) {
  const { data: detail, error } = useMeeting(id);
  const [reviewing, setReviewing] = useState(false);
  // Opened from the sidebar's Names to review: once per request.
  const reviewOpened = useRef<number | undefined>(undefined);
  const hasReview = !!detail?.meeting.names_review;
  useEffect(() => {
    if (review && hasReview && reviewOpened.current !== review) {
      reviewOpened.current = review;
      setReviewing(true);
    }
  }, [review, hasReview]);
  // Every tag in the library, for the tag picker.
  const { data: cards } = useMeetings();
  const libraryTags = useMemo(() => tagCounts(cards ?? []), [cards]);
  const mediaRef = useRef<HTMLMediaElement | null>(null);
  const [currentMs, setCurrentMs] = useState(0);
  const [tab, setTab] = useState<"notes" | "transcript">(at != null ? "transcript" : "notes");
  const [renaming, setRenaming] = useState<SpeakerRow | null>(null);
  const [merging, setMerging] = useState<SpeakerRow | null>(null);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [confirmAudioOnly, setConfirmAudioOnly] = useState(false);
  const [actionError, setActionError] = useState<string | null>(null);
  const [actionInfo, setActionInfo] = useState<string | null>(null);
  const speakers = useSpeakers(
    detail ?? ({ transcript: null, meeting: { speakers: {} } } as unknown as MeetingDetail),
  );
  const named = speakers.some((s) => !isNobody(s));
  const spans = useSpans(speakers);

  const seek = useCallback<Seek>((ms) => {
    const el = mediaRef.current;
    if (!el) return;
    el.currentTime = ms / 1000;
    void el.play().catch(() => {});
  }, []);

  // Jump to a search hit once the media is ready (re-run when the media loads).
  // biome-ignore lint/correctness/useExhaustiveDependencies: media_path changes when the element mounts
  useEffect(() => {
    if (at == null) return;
    // The transcript goes there also when the media is gone or doesn't play.
    setCurrentMs(at);
    const el = mediaRef.current;
    if (!el) return;
    const go = () => {
      el.currentTime = at / 1000;
    };
    if (el.readyState >= 1) go();
    else el.addEventListener("loadedmetadata", go, { once: true });
  }, [at, detail?.media_path]);

  if (error) {
    return (
      <div className="p-8">
        <Button variant="ghost" onClick={router.back}>
          <ArrowLeft className="h-4 w-4" /> Back
        </Button>
        <Notice tone="danger" className="mt-4">
          {errorText(error)}
        </Notice>
      </div>
    );
  }
  if (!detail) {
    return (
      <div className="flex h-full items-center justify-center">
        <Spinner />
      </div>
    );
  }
  const { meeting } = detail;
  const participants = (meeting.participants ?? []).map((p) => p.name);

  const exportAs = async (format: string, ext: string) => {
    const path = await save({
      defaultPath: `${meeting.title}.${ext}`,
      filters: [{ name: format.toUpperCase(), extensions: [ext] }],
    });
    if (!path) return;
    try {
      await api.exportTranscript(meeting.id, format, path);
    } catch (e) {
      setActionError(errorText(e));
    }
  };

  return (
    <div className="flex h-full flex-col">
      <header className="drag-region flex h-12 shrink-0 items-center gap-2 border-b border-border px-4">
        <Button variant="ghost" size="icon" onClick={router.back} aria-label="Back">
          <ArrowLeft className="h-4 w-4" />
        </Button>
        <div className="flex-1" />
        <Menu.Root>
          <Menu.Trigger asChild>
            <Button disabled={!detail.transcript}>
              <Download className="h-3.5 w-3.5" />
              Export
            </Button>
          </Menu.Trigger>
          <Menu.Content>
            <Menu.Item onSelect={() => void exportAs("md", "md")}>Markdown</Menu.Item>
            <Menu.Item onSelect={() => void exportAs("txt", "txt")}>Plain text</Menu.Item>
            <Menu.Item onSelect={() => void exportAs("srt", "srt")}>Subtitles (SRT)</Menu.Item>
            <Menu.Item onSelect={() => void exportAs("vtt", "vtt")}>Subtitles (WebVTT)</Menu.Item>
          </Menu.Content>
        </Menu.Root>
        <Button onClick={() => void api.revealMeeting(meeting.id)} title="Show in Finder">
          <FolderOpen className="h-3.5 w-3.5" />
          Show files
        </Button>
        <Menu.Root>
          <Menu.Trigger asChild>
            <Button size="icon" aria-label="More">
              <MoreHorizontal className="h-4 w-4" />
            </Button>
          </Menu.Trigger>
          <Menu.Content>
            <Menu.Item
              onSelect={() =>
                void api.transcribe(meeting.id).catch((e) => setActionError(errorText(e)))
              }
              disabled={!!detail.work || !!info.stt_error}
            >
              <RefreshCw className="h-3.5 w-3.5" />
              Transcribe again
            </Menu.Item>
            {meeting.media?.kind === "video" ? (
              <Menu.Item onSelect={() => setConfirmAudioOnly(true)} disabled={!!detail.work}>
                <AudioLines className="h-3.5 w-3.5" />
                Keep audio only…
              </Menu.Item>
            ) : null}
            <Menu.Separator />
            <Menu.Item danger onSelect={() => setConfirmDelete(true)}>
              <Trash2 className="h-3.5 w-3.5" />
              Move to Trash
            </Menu.Item>
          </Menu.Content>
        </Menu.Root>
      </header>

      {/* A wide window keeps the player in place: each column scrolls on its own.
          A narrow one stacks them and scrolls the page. */}
      <div className="min-h-0 flex-1 overflow-y-auto lg:overflow-hidden">
        <div className="mx-auto max-w-[1400px] px-6 py-6 lg:flex lg:h-full lg:flex-col lg:pb-0">
          <div className="mb-5 shrink-0">
            <MeetingTitle
              key={meeting.id}
              meetingId={meeting.id}
              title={meeting.title}
              onError={setActionError}
            />
            <div className="mt-1.5 flex flex-wrap items-center gap-1.5">
              {/* One line with the tags, twice as far apart. */}
              <div className="contents text-[13px] text-fg-muted *:mr-1.5">
                <MeetingDate meeting={meeting} />
                {meeting.duration_ms ? <span>{formatDuration(meeting.duration_ms)}</span> : null}
                <DiskSize size={detail.size} />
                {participants.length ? (
                  <span className="inline-flex items-center gap-1" title={participants.join(", ")}>
                    <Users className="h-3.5 w-3.5" />
                    {participants.length}
                  </span>
                ) : null}
                <Badge>{sourceLabel(meeting.source, meeting.platform ?? null)}</Badge>
                {meeting.recording?.interrupted ? <Badge>Interrupted</Badge> : null}
                {meeting.video_removed ? (
                  <Badge>
                    <span title={`Video removed ${formatDate(meeting.video_removed.at)}`}>
                      Audio only
                    </span>
                  </Badge>
                ) : null}
                <CostBadge usage={meeting.usage} />
                {meeting.recording && meeting.recording.mic_captured === false ? (
                  <Badge>Without your microphone</Badge>
                ) : null}
              </div>
              <MeetingTags
                meetingId={meeting.id}
                tags={meeting.tags ?? []}
                library={libraryTags}
                onOpenTag={(tag) => router.go({ view: "library", filter: { tag } })}
                onError={setActionError}
              />
            </div>
          </div>

          {actionError ? (
            <Notice tone="danger" className="mb-4 shrink-0">
              {actionError}
            </Notice>
          ) : null}
          {actionInfo ? <Notice className="mb-4 shrink-0">{actionInfo}</Notice> : null}

          <div className="grid gap-8 lg:min-h-0 lg:flex-1 lg:grid-cols-[minmax(0,1fr)_minmax(0,1.05fr)] lg:grid-rows-[minmax(0,1fr)]">
            <PlayerColumn
              player={
                <MediaPlayer
                  detail={detail}
                  mediaRef={mediaRef}
                  onTime={setCurrentMs}
                  spans={spans}
                />
              }
            >
              {named || (speakers.length && detail.labels_speakers === false) ? (
                <section>
                  <div className="mb-3 flex items-center justify-between gap-3">
                    <h3 className="text-[13px] font-semibold text-fg-muted">Speakers</h3>
                    {named ? (
                      <NameFromVideo detail={detail} info={info} onError={setActionError} />
                    ) : null}
                  </div>
                  {/* Without the video there is nothing to try again. */}
                  {meeting.stages.speakers?.status === "failed" &&
                  meeting.media?.kind === "video" ? (
                    <Notice tone="danger" className="mb-3">
                      Could not read names from the video: {meeting.stages.speakers.error}
                    </Notice>
                  ) : null}
                  {meeting.names_review ? (
                    <NamesReviewBanner
                      review={meeting.names_review}
                      onReview={() => setReviewing(true)}
                    />
                  ) : null}
                  {named ? (
                    <SpeakerTimeline
                      speakers={speakers}
                      durationMs={meeting.duration_ms ?? 0}
                      onSeek={seek}
                      onRename={setRenaming}
                      onMerge={setMerging}
                      onSeparate={(from) =>
                        void api
                          .separateSpeakers(meeting.id, from)
                          .catch((e) => setActionError(errorText(e)))
                      }
                    />
                  ) : null}
                  <MixedVoices
                    detail={detail}
                    info={info}
                    speakers={speakers}
                    onSettings={(section) => router.go({ view: "settings", section })}
                  />
                  {meeting.naming ? (
                    <div className="mt-3">
                      <ProducedBy info={info} p={meeting.naming} what="Names read from the video" />
                    </div>
                  ) : null}
                </section>
              ) : null}
            </PlayerColumn>
            <div className="flex min-w-0 flex-col">
              <div className="mb-4 shrink-0">
                <PillTabs
                  value={tab}
                  onChange={setTab}
                  tabs={[
                    { value: "notes", label: "Notes" },
                    { value: "transcript", label: "Transcript" },
                  ]}
                />
              </div>
              <div data-scroll-column className="lg:min-h-0 lg:flex-1 lg:overflow-y-auto lg:pb-6">
                {tab === "notes" ? (
                  <NotesPanel detail={detail} info={info} onSeek={seek} />
                ) : (
                  <TranscriptPanel
                    detail={detail}
                    info={info}
                    speakers={speakers}
                    currentMs={currentMs}
                    mediaRef={mediaRef}
                    onSeek={seek}
                  />
                )}
              </div>
            </div>
          </div>
        </div>
      </div>

      <NamesReviewDialog
        detail={detail}
        info={info}
        rows={speakers}
        open={reviewing && hasReview}
        onClose={() => setReviewing(false)}
      />
      <RenameSpeaker
        row={renaming}
        participants={participants}
        canMerge={speakers.length > 1}
        onClose={() => setRenaming(null)}
        onSave={async (name) => {
          if (renaming) {
            await api
              .renameSpeaker(meeting.id, renaming.id, name)
              .catch((e) => setActionError(errorText(e)));
          }
          setRenaming(null);
        }}
        onMerge={() => {
          setMerging(renaming);
          setRenaming(null);
        }}
      />
      <MergeSpeaker
        row={merging}
        speakers={speakers}
        onClose={() => setMerging(null)}
        onMerge={async (into) => {
          if (merging) {
            await api
              .mergeSpeakers(meeting.id, merging.id, into.id)
              .catch((e) => setActionError(errorText(e)));
          }
          setMerging(null);
        }}
      />
      <KeepAudioOnlyDialog
        meetingId={meeting.id}
        open={confirmAudioOnly}
        onOpenChange={setConfirmAudioOnly}
        onDone={(kept) => {
          setActionError(null);
          setActionInfo(
            kept.in_trash
              ? `Kept the audio (${formatBytes(kept.audio_bytes)}). The video went to the Trash; empty it to free ${formatBytes(kept.video_bytes)}.`
              : (kept.note ?? "Kept the audio."),
          );
        }}
      />
      <Dialog
        open={confirmDelete}
        onOpenChange={setConfirmDelete}
        title="Move this meeting to the Trash?"
        description="The whole meeting folder (recording, transcript and notes) goes to the Trash. You can restore it from there."
        footer={
          <>
            <Button onClick={() => setConfirmDelete(false)}>Cancel</Button>
            <Button
              variant="danger"
              onClick={async () => {
                setConfirmDelete(false);
                try {
                  await api.deleteMeeting(meeting.id);
                  router.back();
                } catch (e) {
                  setActionError(errorText(e));
                }
              }}
            >
              Move to Trash
            </Button>
          </>
        }
      />
    </div>
  );
}
