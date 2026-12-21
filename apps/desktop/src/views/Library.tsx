import { open } from "@tauri-apps/plugin-dialog";
import {
  AlertCircle,
  AudioLines,
  FileUp,
  MoreHorizontal,
  Pencil,
  Plus,
  Puzzle,
  Search,
  Trash2,
  Upload,
  Video,
  X,
} from "lucide-react";
import { type ReactNode, useEffect, useMemo, useState } from "react";
import { CardTags, DeleteTagDialog, RenameTagDialog } from "../components/Tags";
import { Badge, Button, clsx, Input, Menu, Notice, Spinner } from "../components/ui";
import {
  type AppInfo,
  api,
  errorText,
  fileUrl,
  type MeetingCard,
  type PendingRecording,
} from "../lib/api";
import { useSearch } from "../lib/data";
import { dateGroup, formatClock, formatDateTime } from "../lib/format";
import type { LibraryFilter, Router } from "../lib/route";
import { hasTag, sameTag, tagCounts } from "../lib/tags";

export const MEDIA_EXTENSIONS = [
  "mp4",
  "m4a",
  "m4v",
  "mov",
  "mp3",
  "wav",
  "aac",
  "ogg",
  "opus",
  "oga",
  "flac",
  "webm",
  "mkv",
  "avi",
  "wma",
  "amr",
  "3gp",
];

/** Imports files. `onError` gets `null` first: what failed before is settled. */
export async function importFiles(paths: string[], onError: (msg: string | null) => void) {
  onError(null);
  try {
    await api.importFiles(paths, false);
  } catch (e) {
    onError(errorText(e));
  }
}

export async function pickAndImport(onError: (msg: string | null) => void) {
  const picked = await open({
    multiple: true,
    title: "Import recordings",
    filters: [{ name: "Audio and video", extensions: MEDIA_EXTENSIONS }],
  });
  const paths = Array.isArray(picked) ? picked : picked ? [picked] : [];
  if (paths.length) await importFiles(paths, onError);
}

/** What Offrecord is doing with a meeting right now, shown over its picture. */
function working(m: MeetingCard): string | null {
  if (m.transcribe === "running") return "Transcribing…";
  if (m.speakers === "running") return "Naming speakers…";
  if (m.summarize === "running") return "Writing notes…";
  return null;
}

function status(m: MeetingCard): { label: string; failed: boolean } | null {
  if (m.transcribe === "failed") return { label: "Transcription failed", failed: true };
  if (m.summarize === "failed") return { label: "Notes failed", failed: true };
  if (m.speakers === "review") return { label: "Names to review", failed: false };
  if (m.transcribe === "pending") return { label: "Not transcribed", failed: false };
  return null;
}

/** A loader with a caption over a card's picture. */
function Working({ label, onImage }: { label: string; onImage: boolean }) {
  return (
    <div
      className={clsx(
        "absolute inset-0 flex flex-col items-center justify-center gap-2",
        onImage ? "bg-black/55 text-white" : "bg-subtle text-fg-muted",
      )}
    >
      <Spinner className="h-5 w-5" />
      <span className="text-[12px] font-medium">{label}</span>
    </div>
  );
}

/** The current time, every second while `live`. */
function useNow(live: boolean): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (!live) return;
    setNow(Date.now());
    const t = setInterval(() => setNow(Date.now()), 1_000);
    return () => clearInterval(t);
  }, [live]);
  return now;
}

function Duration({ ms }: { ms: number }) {
  return (
    <span className="tabular absolute right-2 bottom-2 rounded-md bg-black/70 px-1.5 py-0.5 text-[11px] font-medium text-white">
      {formatClock(ms)}
    </span>
  );
}

function CardCaption({
  title,
  startedAt,
  imported,
  tags = [],
}: {
  title: string;
  startedAt: string;
  imported: boolean;
  tags?: string[];
}) {
  return (
    <div className="mt-2 flex items-start gap-1.5 px-0.5">
      <div className="min-w-0 flex-1">
        <div className="truncate text-[13px] font-medium">{title}</div>
        <div className="mt-0.5 flex items-center gap-1.5 text-[12px] text-fg-muted">
          {imported ? (
            <FileUp className="h-3 w-3" aria-label="Imported" />
          ) : (
            <Video className="h-3 w-3" aria-label="Recorded" />
          )}
          {formatDateTime(startedAt)}
        </div>
        <CardTags tags={tags} />
      </div>
    </div>
  );
}

/**
 * A recording that is not in the library yet: still recording, or stopped
 * and being saved (a long call takes a minute or two). It becomes a normal
 * card when it is ready.
 */
function PendingCard({ p }: { p: PendingRecording }) {
  const live = p.state === "recording";
  const now = useNow(live);
  const duration = p.duration_ms ?? (live ? now - Date.parse(p.started_at) : null);
  return (
    <div
      className="flex min-w-0 flex-col"
      title={
        live
          ? "Recording now. It appears here when it is saved."
          : "Saving the recording. It opens when it is ready."
      }
    >
      <div className="relative aspect-video w-full overflow-hidden rounded-lg border border-border bg-subtle">
        {live ? (
          <div className="absolute inset-0 flex flex-col items-center justify-center gap-2 text-fg">
            <span className="relative flex h-2.5 w-2.5">
              <span className="absolute inline-flex h-full w-full animate-ping rounded-full bg-danger opacity-60" />
              <span className="relative inline-flex h-2.5 w-2.5 rounded-full bg-danger" />
            </span>
            <span className="text-[12px] font-medium">Recording</span>
          </div>
        ) : (
          <Working label="Processing…" onImage={false} />
        )}
        {duration != null ? <Duration ms={duration} /> : null}
      </div>
      <CardCaption title={p.title} startedAt={p.started_at} imported={false} />
    </div>
  );
}

function Card({ m, onOpen }: { m: MeetingCard; onOpen: () => void }) {
  const s = status(m);
  const busy = working(m);
  return (
    <button type="button" onClick={onOpen} className="group flex min-w-0 flex-col text-left">
      <div className="relative aspect-video w-full overflow-hidden rounded-lg border border-border bg-subtle">
        {m.thumbnail ? (
          <img
            src={fileUrl(m.thumbnail)}
            alt=""
            className="h-full w-full object-cover transition-opacity group-hover:opacity-90"
            draggable={false}
          />
        ) : (
          <div className="flex h-full w-full items-center justify-center text-fg-subtle">
            {m.media_kind === "audio" ? (
              <AudioLines className="h-7 w-7" />
            ) : (
              <Video className="h-7 w-7" />
            )}
          </div>
        )}
        {busy ? <Working label={busy} onImage={Boolean(m.thumbnail)} /> : null}
        {m.media_kind === "audio" && m.thumbnail && !busy ? (
          <span
            className="absolute bottom-2 left-2 inline-flex items-center gap-1 rounded-md bg-black/70 px-1.5 py-0.5 text-[11px] font-medium text-white"
            title="Only the audio is kept"
          >
            <AudioLines className="h-3 w-3" />
            Audio
          </span>
        ) : null}
        {m.duration_ms ? <Duration ms={m.duration_ms} /> : null}
        {s && !busy ? (
          <span
            className={clsx(
              "absolute top-2 left-2 inline-flex items-center gap-1 rounded-md bg-black/70 px-1.5 py-0.5 text-[11px] font-medium",
              s.failed ? "text-red-300" : "text-white",
            )}
          >
            {s.failed ? <AlertCircle className="h-3 w-3" /> : null}
            {s.label}
          </span>
        ) : null}
      </div>
      <CardCaption
        title={m.title}
        startedAt={m.started_at}
        imported={m.source === "imported"}
        tags={m.tags}
      />
    </button>
  );
}

function Highlight({ text }: { text: string }) {
  // The index marks matches with these (`MATCH_START` and `MATCH_END`).
  const parts = text.split(/(\ue000[^\ue001]*\ue001)/g);
  return (
    <>
      {parts.map((p, i) =>
        p.startsWith("\ue000") ? (
          // biome-ignore lint/suspicious/noArrayIndexKey: static split of one string
          <mark key={i} className="rounded-sm bg-muted px-0.5 text-fg">
            {p.slice(1, -1)}
          </mark>
        ) : (
          p
        ),
      )}
    </>
  );
}

function SearchResults({
  query,
  filter,
  router,
}: {
  query: string;
  filter: LibraryFilter;
  router: Router;
}) {
  const { data, isFetching } = useSearch(query, filter);
  if (!data?.length) {
    return (
      <div className="py-16 text-center text-[13px] text-fg-muted">
        {isFetching ? <Spinner className="mx-auto" /> : `Nothing found for “${query}”.`}
      </div>
    );
  }
  return (
    <div className="flex flex-col divide-y divide-border rounded-lg border border-border">
      {data.map((h, i) => (
        <button
          // biome-ignore lint/suspicious/noArrayIndexKey: hits have no stable id
          key={i}
          type="button"
          onClick={() =>
            router.go({ view: "meeting", id: h.meeting_id, at: h.start_ms ?? undefined })
          }
          className="flex flex-col gap-1 px-4 py-3 text-left hover:bg-subtle"
        >
          <div className="flex items-center gap-2 text-[12px] text-fg-muted">
            <span className="font-medium text-fg">{h.title}</span>
            <span>·</span>
            <span>{formatDateTime(new Date(h.started_at_ms).toISOString())}</span>
            {h.start_ms != null ? (
              <>
                <span>·</span>
                <span className="tabular">{formatClock(h.start_ms)}</span>
              </>
            ) : (
              <Badge>Notes</Badge>
            )}
          </div>
          <div className="text-[13px]">
            {h.speaker ? <span className="font-medium">{h.speaker}: </span> : null}
            <Highlight text={h.snippet} />
          </div>
        </button>
      ))}
    </div>
  );
}

function EmptyLibrary({ router, onImport }: { router: Router; onImport: () => void }) {
  return (
    <div className="mx-auto flex max-w-md flex-col items-center py-24 text-center">
      <div className="mb-4 flex h-11 w-11 items-center justify-center rounded-xl border border-border">
        <Video className="h-5 w-5 text-fg-muted" />
      </div>
      <h2 className="text-[15px] font-semibold">No recordings yet</h2>
      <p className="mt-1 text-[13px] text-fg-muted">
        Record a Google Meet or Microsoft Teams call with the Chrome extension or a call in the Zoom
        or Microsoft Teams app, or import audio and video files you already have.
      </p>
      <div className="mt-5 flex gap-2">
        <Button onClick={() => router.go({ view: "settings", section: "extension" })}>
          <Puzzle className="h-3.5 w-3.5" />
          Set up the extension
        </Button>
        <Button variant="primary" onClick={onImport}>
          <Upload className="h-3.5 w-3.5" />
          Import files
        </Button>
      </div>
    </div>
  );
}

export function LibraryView({
  router,
  meetings,
  info,
  filter,
  onImportError,
}: {
  router: Router;
  meetings: MeetingCard[];
  info: AppInfo;
  filter: LibraryFilter;
  onImportError: (msg: string | null) => void;
}) {
  const [query, setQuery] = useState("");
  const [renamingTag, setRenamingTag] = useState(false);
  const [deletingTag, setDeletingTag] = useState(false);
  const library = useMemo(() => tagCounts(meetings), [meetings]);
  const tagFilter = typeof filter === "object" ? filter.tag : null;
  // The library's spelling of the tag, and how many meetings have it.
  const tag = tagFilter
    ? (library.find((t) => sameTag(t.name, tagFilter)) ?? {
        name: tagFilter,
        count: 0,
        spellings: 0,
      })
    : null;
  const shown = useMemo(() => {
    if (filter === "all") return meetings;
    if (typeof filter === "object") return meetings.filter((m) => hasTag(m, filter.tag));
    return meetings.filter((m) => m.source === filter);
  }, [filter, meetings]);
  // Recordings on their way into the library; a meeting replaces its card.
  // They have no tags yet.
  const pending = useMemo(() => {
    if (filter !== "all" && filter !== "recorded") return [];
    const saved = new Set(meetings.map((m) => m.id));
    return info.pending_recordings.filter((p) => !saved.has(p.id));
  }, [filter, meetings, info.pending_recordings]);

  const groups = useMemo(() => {
    type Item = { at: number } & (
      | { kind: "meeting"; m: MeetingCard }
      | { kind: "pending"; p: PendingRecording }
    );
    const items: Item[] = [
      ...pending.map((p) => ({ kind: "pending" as const, p, at: Date.parse(p.started_at) })),
      ...shown.map((m) => ({ kind: "meeting" as const, m, at: Date.parse(m.started_at) })),
    ].sort((a, b) => b.at - a.at);
    const out: { label: string; items: Item[] }[] = [];
    for (const item of items) {
      const label = dateGroup(item.kind === "meeting" ? item.m.started_at : item.p.started_at);
      const last = out[out.length - 1];
      if (last && last.label === label) last.items.push(item);
      else out.push({ label, items: [item] });
    }
    return out;
  }, [pending, shown]);

  const title = tag
    ? tag.name
    : { all: "All recordings", recorded: "Recorded", imported: "Imported" }[
        filter as "all" | "recorded" | "imported"
      ];
  const onImport = () => void pickAndImport(onImportError);

  let body: ReactNode;
  if (query.trim()) body = <SearchResults query={query} filter={filter} router={router} />;
  else if (!meetings.length && !pending.length)
    body = <EmptyLibrary router={router} onImport={onImport} />;
  else if (!shown.length && !pending.length)
    body = (
      <div className="py-16 text-center text-[13px] text-fg-muted">
        {tag ? "No recordings have this tag." : "Nothing here yet."}
      </div>
    );
  else
    body = groups.map((g) => (
      <section key={g.label} className="mb-8">
        <h2 className="mb-3 text-[13px] font-semibold text-fg-muted">{g.label}</h2>
        <div className="grid grid-cols-[repeat(auto-fill,minmax(220px,1fr))] gap-x-4 gap-y-6">
          {g.items.map((item) =>
            item.kind === "pending" ? (
              <PendingCard key={item.p.id} p={item.p} />
            ) : (
              <Card
                key={item.m.id}
                m={item.m}
                onOpen={() => router.go({ view: "meeting", id: item.m.id })}
              />
            ),
          )}
        </div>
      </section>
    ));

  return (
    <div className="flex h-full flex-col">
      <header className="drag-region flex h-12 shrink-0 items-center gap-3 border-b border-border px-6">
        <div className="relative w-full max-w-md">
          <Search className="pointer-events-none absolute top-1/2 left-2.5 h-3.5 w-3.5 -translate-y-1/2 text-fg-subtle" />
          <Input
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder={
              tag ? `Search recordings tagged ${tag.name}` : "Search titles, notes and transcripts"
            }
            className="pl-8"
            aria-label="Search"
          />
          {query ? (
            <button
              type="button"
              onClick={() => setQuery("")}
              className="absolute top-1/2 right-2 -translate-y-1/2 text-fg-subtle hover:text-fg"
              aria-label="Clear search"
            >
              <X className="h-3.5 w-3.5" />
            </button>
          ) : null}
        </div>
        <div className="flex-1" />
        <Button onClick={onImport}>
          <Plus className="h-3.5 w-3.5" />
          Import
        </Button>
      </header>
      <div className="flex-1 overflow-y-auto px-6 py-6">
        <div className="mb-6 flex items-center gap-2">
          <h1 className="min-w-0 truncate text-xl font-semibold tracking-tight">
            {query.trim() ? (tag ? `Search in ${tag.name}` : "Search") : title}
          </h1>
          {tag && tag.count > 0 ? (
            <Menu.Root>
              <Menu.Trigger asChild>
                <Button variant="ghost" size="icon" aria-label="Tag actions">
                  <MoreHorizontal className="h-4 w-4" />
                </Button>
              </Menu.Trigger>
              <Menu.Content align="start">
                <Menu.Item onSelect={() => setRenamingTag(true)}>
                  <Pencil className="h-3.5 w-3.5" />
                  Rename tag…
                </Menu.Item>
                <Menu.Separator />
                <Menu.Item danger onSelect={() => setDeletingTag(true)}>
                  <Trash2 className="h-3.5 w-3.5" />
                  Delete tag…
                </Menu.Item>
              </Menu.Content>
            </Menu.Root>
          ) : null}
        </div>
        {info.failed_recordings.length ? (
          <Notice tone="danger" className="mb-4 flex items-center justify-between gap-4">
            <span>
              {info.failed_recordings.length === 1
                ? "A recording could not be saved to the library."
                : `${info.failed_recordings.length} recordings could not be saved to the library.`}
            </span>
            <Button size="sm" onClick={() => void api.retryFailedRecordings()}>
              Try again
            </Button>
          </Notice>
        ) : null}
        {!info.ffmpeg_ok ? (
          <Notice tone="danger" className="mb-4">
            ffmpeg was not found, so recordings can't be processed. Install Offrecord again (on
            Linux, install ffmpeg with your package manager), then restart Offrecord.
          </Notice>
        ) : null}
        {body}
      </div>
      {tag ? (
        <>
          <RenameTagDialog
            tag={tag.name}
            library={library}
            open={renamingTag}
            onOpenChange={setRenamingTag}
            onRenamed={(name) => router.replace({ view: "library", filter: { tag: name } })}
          />
          <DeleteTagDialog
            tag={tag.name}
            count={tag.count}
            open={deletingTag}
            onOpenChange={setDeletingTag}
            onDeleted={() => router.replace({ view: "library", filter: "all" })}
          />
        </>
      ) : null}
    </div>
  );
}
