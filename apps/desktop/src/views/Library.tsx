import { open } from "@tauri-apps/plugin-dialog";
import {
  AlertCircle,
  AudioLines,
  FileUp,
  Plus,
  Puzzle,
  Search,
  Upload,
  Video,
  X,
} from "lucide-react";
import { type ReactNode, useMemo, useState } from "react";
import { Badge, Button, clsx, Input, Notice, Spinner } from "../components/ui";
import { type AppInfo, api, errorText, fileUrl, type MeetingCard } from "../lib/api";
import { useSearch } from "../lib/data";
import { dateGroup, formatClock, formatDateTime } from "../lib/format";
import type { Router } from "../lib/route";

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

export async function pickAndImport(onError: (msg: string) => void) {
  const picked = await open({
    multiple: true,
    title: "Import recordings",
    filters: [{ name: "Audio and video", extensions: MEDIA_EXTENSIONS }],
  });
  const paths = Array.isArray(picked) ? picked : picked ? [picked] : [];
  if (!paths.length) return;
  try {
    await api.importFiles(paths, false);
  } catch (e) {
    onError(errorText(e));
  }
}

function status(m: MeetingCard): { label: string; busy: boolean; failed: boolean } | null {
  if (m.transcribe === "running") return { label: "Transcribing", busy: true, failed: false };
  if (m.summarize === "running") return { label: "Writing notes", busy: true, failed: false };
  if (m.transcribe === "failed")
    return { label: "Transcription failed", busy: false, failed: true };
  if (m.summarize === "failed") return { label: "Notes failed", busy: false, failed: true };
  if (m.transcribe === "pending") return { label: "Not transcribed", busy: false, failed: false };
  return null;
}

function Card({ m, onOpen }: { m: MeetingCard; onOpen: () => void }) {
  const s = status(m);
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
        {m.media_kind === "audio" && m.thumbnail ? (
          <span
            className="absolute bottom-2 left-2 inline-flex items-center gap-1 rounded-md bg-black/70 px-1.5 py-0.5 text-[11px] font-medium text-white"
            title="Only the audio is kept"
          >
            <AudioLines className="h-3 w-3" />
            Audio
          </span>
        ) : null}
        {m.duration_ms ? (
          <span className="tabular absolute right-2 bottom-2 rounded-md bg-black/70 px-1.5 py-0.5 text-[11px] font-medium text-white">
            {formatClock(m.duration_ms)}
          </span>
        ) : null}
        {s ? (
          <span
            className={clsx(
              "absolute top-2 left-2 inline-flex items-center gap-1 rounded-md bg-black/70 px-1.5 py-0.5 text-[11px] font-medium",
              s.failed ? "text-red-300" : "text-white",
            )}
          >
            {s.busy ? <Spinner className="h-3 w-3" /> : null}
            {s.failed ? <AlertCircle className="h-3 w-3" /> : null}
            {s.label}
          </span>
        ) : null}
      </div>
      <div className="mt-2 flex items-start gap-1.5 px-0.5">
        <div className="min-w-0 flex-1">
          <div className="truncate text-[13px] font-medium">{m.title}</div>
          <div className="mt-0.5 flex items-center gap-1.5 text-[12px] text-fg-muted">
            {m.source === "imported" ? (
              <FileUp className="h-3 w-3" aria-label="Imported" />
            ) : (
              <Video className="h-3 w-3" aria-label="Recorded" />
            )}
            {formatDateTime(m.started_at)}
          </div>
        </div>
      </div>
    </button>
  );
}

function Highlight({ text }: { text: string }) {
  // The index marks matches with «…».
  const parts = text.split(/(«[^»]*»)/g);
  return (
    <>
      {parts.map((p, i) =>
        p.startsWith("«") ? (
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

function SearchResults({ query, router }: { query: string; router: Router }) {
  const { data, isFetching } = useSearch(query);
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
        Record a Google Meet or Microsoft Teams call with the Chrome extension or a call in the
        Microsoft Teams app, or import audio and video files you already have.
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
}: {
  router: Router;
  meetings: MeetingCard[];
  info: AppInfo;
  filter: "all" | "recorded" | "imported";
}) {
  const [query, setQuery] = useState("");
  const [error, setError] = useState<string | null>(null);
  const shown = filter === "all" ? meetings : meetings.filter((m) => m.source === filter);

  const groups = useMemo(() => {
    const out: { label: string; items: MeetingCard[] }[] = [];
    for (const m of shown) {
      const label = dateGroup(m.started_at);
      const last = out[out.length - 1];
      if (last && last.label === label) last.items.push(m);
      else out.push({ label, items: [m] });
    }
    return out;
  }, [shown]);

  const title = { all: "All recordings", recorded: "Recorded", imported: "Imported" }[filter];
  const importFiles = () => void pickAndImport(setError);

  let body: ReactNode;
  if (query.trim()) body = <SearchResults query={query} router={router} />;
  else if (!meetings.length) body = <EmptyLibrary router={router} onImport={importFiles} />;
  else if (!shown.length)
    body = <div className="py-16 text-center text-[13px] text-fg-muted">Nothing here yet.</div>;
  else
    body = groups.map((g) => (
      <section key={g.label} className="mb-8">
        <h2 className="mb-3 text-[13px] font-semibold text-fg-muted">{g.label}</h2>
        <div className="grid grid-cols-[repeat(auto-fill,minmax(220px,1fr))] gap-x-4 gap-y-6">
          {g.items.map((m) => (
            <Card key={m.id} m={m} onOpen={() => router.go({ view: "meeting", id: m.id })} />
          ))}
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
            placeholder="Search titles, notes and transcripts"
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
        <Button onClick={importFiles}>
          <Plus className="h-3.5 w-3.5" />
          Import
        </Button>
      </header>
      <div className="flex-1 overflow-y-auto px-6 py-6">
        <h1 className="mb-6 text-xl font-semibold tracking-tight">
          {query.trim() ? "Search" : title}
        </h1>
        {error ? (
          <Notice tone="danger" className="mb-4 whitespace-pre-wrap">
            {error}
          </Notice>
        ) : null}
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
            ffmpeg was not found, so recordings can't be processed. Install ffmpeg (for example with
            Homebrew: brew install ffmpeg) and restart Offrecord.
          </Notice>
        ) : null}
        {body}
      </div>
    </div>
  );
}
