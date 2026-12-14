import {
  Bot,
  ChartColumn,
  CircleArrowUp,
  Download,
  FileUp,
  Library,
  ScanFace,
  Settings,
  Tag,
  Video,
} from "lucide-react";
import { type ReactNode, useMemo, useState } from "react";
import { type AppInfo, errorText, type MeetingCard } from "../lib/api";
import { useImportProgress } from "../lib/data";
import { sourceLabel } from "../lib/format";
import type { Router } from "../lib/route";
import { sameTag, tagCounts } from "../lib/tags";
import { updatesApi, useUpdateStatus } from "../lib/updates";
import { Button, clsx, Spinner } from "./ui";

/** What goes on in the background is shown in boxes above the bottom links. */
const box = "mx-3 mb-3 rounded-lg border border-border px-3 py-2 text-[12px]";

function Item({
  icon,
  label,
  count,
  active,
  onClick,
}: {
  icon: ReactNode;
  label: string;
  count?: number;
  active: boolean;
  onClick: () => void;
}) {
  return (
    <button
      type="button"
      onClick={onClick}
      className={clsx(
        "flex h-8 w-full items-center gap-2.5 rounded-md px-2.5 text-[13px] transition-colors",
        active ? "bg-muted font-medium text-fg" : "text-fg-muted hover:bg-subtle hover:text-fg",
      )}
    >
      <span className="flex h-4 w-4 items-center justify-center">{icon}</span>
      <span className="flex-1 truncate text-left">{label}</span>
      {count != null ? <span className="tabular text-[12px] text-fg-subtle">{count}</span> : null}
    </button>
  );
}

/** "Recording Teams…" while something records, else null. */
export function recordingLabel(info: AppInfo): string | null {
  if (!info.recording) return null;
  const live = info.pending_recordings.find((p) => p.state === "recording");
  const name = live ? sourceLabel("recorded", live.platform) : null;
  return name && name !== "Recorded" && live?.platform !== "browser-tab"
    ? `Recording ${name.replace(/^Microsoft /, "")}…`
    : "Recording a call…";
}

/**
 * An update on its way: its download, then Restart to update, as in
 * Settings → About and the app menu. Checks stay out of sight: they run
 * daily and mostly find nothing.
 */
function UpdateCard({ recording }: { recording: boolean }) {
  const status = useUpdateStatus();
  const [error, setError] = useState<string | null>(null);
  if (!status?.enabled) return null;

  if (status.state === "downloading") {
    return (
      <div className={box}>
        <div className="flex items-center gap-2">
          <Download className="h-3.5 w-3.5 shrink-0 text-fg-muted" />
          <span className="min-w-0 flex-1 truncate">Downloading update</span>
        </div>
        <div className="mt-1.5 flex items-center gap-2">
          <div className="h-1 flex-1 overflow-hidden rounded-full bg-muted">
            <div
              className={clsx(
                "h-full rounded-full bg-fg-muted transition-[width]",
                status.percent == null && "animate-pulse",
              )}
              style={{ width: `${status.percent ?? 100}%` }}
            />
          </div>
          {status.percent != null ? (
            <span className="tabular text-fg-subtle">{status.percent}%</span>
          ) : null}
        </div>
      </div>
    );
  }

  if (status.state !== "ready" && status.state !== "installing") return null;
  const install = () => {
    setError(null);
    updatesApi.install().catch((e) => setError(errorText(e)));
  };
  return (
    <div className={box}>
      <div className="flex items-center gap-2">
        <CircleArrowUp className="h-3.5 w-3.5 shrink-0 text-fg-muted" />
        <span className="min-w-0 flex-1 truncate">Update ready</span>
        <span className="tabular truncate text-fg-subtle">v{status.version}</span>
      </div>
      <Button
        size="sm"
        variant="primary"
        className="mt-2 w-full justify-center"
        loading={status.state === "installing"}
        disabled={recording}
        onClick={install}
      >
        Restart to update
      </Button>
      {error ? (
        <p className="mt-1.5 text-danger">{error}</p>
      ) : recording ? (
        <p className="mt-1.5 text-fg-subtle">After the recording ends.</p>
      ) : null}
    </div>
  );
}

/**
 * Names read from the video in the background wait for the user: this card
 * says so from any page and opens the newest meeting's review.
 */
function NamesToReview({ meetings, router }: { meetings: MeetingCard[]; router: Router }) {
  const waiting = meetings.filter((m) => m.speakers === "review");
  const first = waiting[0];
  if (!first) return null;
  return (
    <button
      type="button"
      onClick={() => router.go({ view: "meeting", id: first.id, review: Date.now() })}
      className={clsx(box, "text-left hover:bg-subtle")}
    >
      <span className="flex items-center gap-2">
        <ScanFace className="h-3.5 w-3.5 shrink-0 text-fg-muted" />
        <span className="min-w-0 flex-1 truncate font-medium">Names to review</span>
        {waiting.length > 1 ? (
          <span className="tabular text-fg-subtle">{waiting.length}</span>
        ) : null}
      </span>
      <span className="mt-0.5 block truncate text-fg-muted">{first.title}</span>
    </button>
  );
}

/** The file being imported: most take seconds, converting a video minutes. */
function ImportCard() {
  const now = useImportProgress();
  if (!now) return null;
  return (
    <div className={box}>
      <div className="flex items-center gap-2">
        <Spinner className="shrink-0 text-fg-muted" />
        <span className="min-w-0 flex-1 truncate">
          {now.converting ? "Converting…" : "Importing…"}
        </span>
        {now.total > 1 ? (
          <span className="tabular shrink-0 text-fg-subtle">
            {now.number} of {now.total}
          </span>
        ) : null}
      </div>
      <div className="mt-1 truncate text-fg-subtle" title={now.file}>
        {now.file}
      </div>
    </div>
  );
}

export function Sidebar({
  router,
  meetings,
  recording,
}: {
  router: Router;
  meetings: MeetingCard[];
  /** What is being recorded (`recordingLabel`), if anything. */
  recording: string | null;
}) {
  const { route, go } = router;
  const filter = route.view === "library" ? route.filter : null;
  const activeTag = typeof filter === "object" && filter ? filter.tag : null;
  const recorded = meetings.filter((m) => m.source === "recorded").length;
  const imported = meetings.length - recorded;
  const tags = useMemo(() => tagCounts(meetings), [meetings]);
  const iconClass = "h-4 w-4";

  return (
    <aside className="flex w-56 shrink-0 flex-col border-r border-border bg-surface">
      <div className="drag-region h-12 shrink-0" />
      <div className="flex items-center gap-2 px-4 pb-4">
        <span className="h-2.5 w-2.5 rounded-full bg-record" aria-hidden />
        <span className="text-[15px] font-semibold tracking-tight">Offrecord</span>
      </div>
      <nav className="flex flex-col gap-0.5 px-2">
        <Item
          icon={<Library className={iconClass} />}
          label="All recordings"
          count={meetings.length}
          active={filter === "all"}
          onClick={() => go({ view: "library", filter: "all" })}
        />
        <Item
          icon={<Video className={iconClass} />}
          label="Recorded"
          count={recorded}
          active={filter === "recorded"}
          onClick={() => go({ view: "library", filter: "recorded" })}
        />
        <Item
          icon={<FileUp className={iconClass} />}
          label="Imported"
          count={imported}
          active={filter === "imported"}
          onClick={() => go({ view: "library", filter: "imported" })}
        />
      </nav>

      {/* Tags scroll on their own, so a long list never pushes Settings away. */}
      <div className="mt-4 min-h-0 flex-1 overflow-y-auto px-2 pb-3">
        {tags.length ? (
          <nav className="flex flex-col gap-0.5" aria-label="Tags">
            <div className="px-2.5 pb-1 text-[12px] font-medium text-fg-subtle">Tags</div>
            {tags.map((t) => (
              <Item
                key={t.name}
                icon={<Tag className="h-3.5 w-3.5" />}
                label={t.name}
                count={t.count}
                active={activeTag != null && sameTag(activeTag, t.name)}
                onClick={() => go({ view: "library", filter: { tag: t.name } })}
              />
            ))}
          </nav>
        ) : null}
      </div>

      <NamesToReview meetings={meetings} router={router} />

      <UpdateCard recording={recording != null} />
      <ImportCard />

      {recording ? (
        <div className={clsx(box, "flex items-center gap-2")}>
          <span className="h-2 w-2 shrink-0 animate-pulse rounded-full bg-record" />
          <span className="min-w-0 truncate">{recording}</span>
        </div>
      ) : null}

      <nav className="flex flex-col gap-0.5 px-2 pb-3">
        <Item
          icon={<ChartColumn className={iconClass} />}
          label="Usage and costs"
          active={route.view === "usage"}
          onClick={() => go({ view: "usage" })}
        />
        <Item
          icon={<Bot className={iconClass} />}
          label="Agents (MCP)"
          active={route.view === "settings" && route.section === "agents"}
          onClick={() => go({ view: "settings", section: "agents" })}
        />
        <Item
          icon={<Settings className={iconClass} />}
          label="Settings"
          active={route.view === "settings" && route.section !== "agents"}
          onClick={() => go({ view: "settings", section: "general" })}
        />
      </nav>
    </aside>
  );
}
