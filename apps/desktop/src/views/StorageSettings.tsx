import { useQuery, useQueryClient } from "@tanstack/react-query";
import { listen } from "@tauri-apps/api/event";
import { AudioLines, VideoOff } from "lucide-react";
import { useEffect, useState } from "react";
import { LeftVideosDialog } from "../components/TrashDialog";
import { Button, Dialog, Field, Notice, Select, Spinner, Switch } from "../components/ui";
import {
  type AudioOnlyDone,
  type AudioOnlyProgress,
  api,
  errorText,
  type LeftVideo,
  type StorageView,
} from "../lib/api";
import { keys, useAppInfo } from "../lib/data";
import { formatBytes } from "../lib/format";

const KEY = ["storage"] as const;
const DEFAULT_DAYS = 30;
const PERIODS = [7, 14, 30, 60, 90, 180, 365];

function periodLabel(days: number): string {
  if (days === 365) return "1 year";
  return `${days} days`;
}

function recordings(n: number): string {
  return n === 1 ? "1 recording" : `${n} recordings`;
}

function Tile({ label, value, hint }: { label: string; value: string; hint?: string }) {
  return (
    <div className="min-w-0 rounded-lg border border-border px-3 py-2.5">
      <div className="text-[12px] text-fg-muted">{label}</div>
      <div className="tabular mt-0.5 text-[17px] font-semibold tracking-tight">{value}</div>
      {hint ? <div className="mt-0.5 truncate text-[12px] text-fg-subtle">{hint}</div> : null}
    </div>
  );
}

function doneText(r: AudioOnlyDone): string {
  const parts: string[] = [];
  if (r.converted) {
    parts.push(`Kept only the audio of ${recordings(r.converted)}.`);
  }
  if (r.trashed_bytes) {
    parts.push(
      `${formatBytes(r.trashed_bytes)} of video went to the Trash; empty it to free the space.`,
    );
  }
  if (r.not_trashed) {
    parts.push(
      r.not_trashed === 1
        ? "One video could not be moved to the Trash and stayed in its meeting's folder. To delete it, use Leftover videos above."
        : `${r.not_trashed} videos could not be moved to the Trash and stayed in the meeting folders. To delete them, use Leftover videos above.`,
    );
  }
  if (r.failed) {
    parts.push(
      `${recordings(r.failed)} could not be converted and kept their video (details in the log).`,
    );
  }
  return parts.join(" ") || "Nothing to convert.";
}

export function StorageSettings() {
  const client = useQueryClient();
  const [days, setDays] = useState<number | null>(null);
  const [confirm, setConfirm] = useState<"now" | "auto" | null>(null);
  /** Another period was chosen, and the rule doesn't know yet. */
  const [changed, setChanged] = useState(false);
  /** Leftover videos the user is asked about. */
  const [removing, setRemoving] = useState<LeftVideo[] | null>(null);
  const [progress, setProgress] = useState<AudioOnlyProgress | null>(null);
  const [result, setResult] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const { data: info } = useAppInfo();
  const period = days ?? info?.config.auto_audio_only_days ?? DEFAULT_DAYS;
  const { data: view, isPlaceholderData: counting } = useQuery<StorageView>({
    queryKey: [...KEY, period],
    queryFn: () => api.storageSummary(period),
    enabled: info != null,
    placeholderData: (prev) => prev,
    // A video may have been deleted on its meeting's page meanwhile.
    refetchOnMount: "always",
  });
  const refresh = () => {
    void client.invalidateQueries({ queryKey: KEY });
    void client.invalidateQueries({ queryKey: keys.app });
  };

  useEffect(() => {
    const progressing = listen<AudioOnlyProgress>("audio-only-progress", (e) =>
      setProgress(e.payload),
    );
    const done = listen<AudioOnlyDone>("audio-only-done", (e) => {
      setProgress(null);
      setResult(doneText(e.payload));
      void client.invalidateQueries({ queryKey: KEY });
      void client.invalidateQueries({ queryKey: keys.app });
    });
    return () => {
      void progressing.then((f) => f());
      void done.then((f) => f());
    };
  }, [client]);

  // With the rule on, another period applies to it too, but not before the
  // user has seen how many videos that sends to the Trash.
  const ruleOn = view?.auto_days != null;
  const older = view?.older_count ?? 0;
  // biome-ignore lint/correctness/useExhaustiveDependencies: `refresh` is new on every render
  useEffect(() => {
    if (!changed || counting) return;
    setChanged(false);
    if (!ruleOn) return;
    if (older > 0) {
      setConfirm("auto");
      return;
    }
    api
      .setAutoAudioOnly(period, false)
      .catch((e) => setError(errorText(e)))
      .finally(refresh);
  }, [changed, counting, ruleOn, older, period]);

  if (!view) {
    return (
      <div className="flex max-w-2xl justify-center py-10">
        <Spinner />
      </div>
    );
  }

  const usage = view.usage;
  const left = usage?.left_videos ?? [];
  const leftBytes = left.reduce((sum, v) => sum + v.bytes, 0);
  const running = view.running || progress != null;
  const auto = view.auto_days != null;

  const start = async (kind: "now" | "auto") => {
    setConfirm(null);
    setError(null);
    setResult(null);
    try {
      const count =
        kind === "now"
          ? await api.keepAudioOnlyOlderThan(period)
          : await api.setAutoAudioOnly(period, true);
      if (count > 0) setProgress({ done: 0, total: count });
      else if (kind === "now") setResult("Nothing to convert.");
    } catch (e) {
      setError(errorText(e));
    }
    refresh();
  };

  const cancel = () => {
    setConfirm(null);
    // The rule goes on with its own period.
    if (auto) setDays(null);
  };

  const toggleAuto = async (on: boolean) => {
    setError(null);
    if (on && view.older_count > 0) {
      setConfirm("auto");
      return;
    }
    try {
      await api.setAutoAudioOnly(on ? period : null, false);
    } catch (e) {
      setError(errorText(e));
    }
    refresh();
  };

  const videos = `videos (${formatBytes(view.older_bytes)})`;

  return (
    <div className="max-w-2xl">
      <h1 className="text-xl font-semibold tracking-tight">Storage</h1>
      <p className="mt-1 text-[13px] text-fg-muted">
        Videos take most of the space. Keeping only the audio keeps the recording, transcript and
        notes, and moves the video to the Trash.
      </p>

      <div className="mt-6">
        {usage ? (
          <div className="grid grid-cols-3 gap-3">
            <Tile
              label="Library"
              value={formatBytes(usage.total_bytes)}
              hint={recordings(usage.meetings)}
            />
            <Tile
              label="Video"
              value={formatBytes(usage.video_bytes)}
              hint={`in ${recordings(usage.video_meetings)}`}
            />
            <Tile
              label="Audio and text"
              value={formatBytes(Math.max(0, usage.total_bytes - usage.video_bytes))}
            />
          </div>
        ) : (
          <Notice>Choose a library folder first (Settings → General).</Notice>
        )}

        <div className="mt-6">
          <Field
            label="Keep only the audio"
            hint={
              counting
                ? "Looking for recordings…"
                : view.older_count
                  ? `${recordings(view.older_count)} older than ${periodLabel(period)}; their ${videos} would go to the Trash.`
                  : `No recordings older than ${periodLabel(period)} still have their video.`
            }
          >
            <Select
              value={String(period)}
              onChange={(v) => {
                setDays(Number(v));
                setChanged(true);
              }}
              ariaLabel="Age of recordings"
              options={PERIODS.map((d) => ({
                value: String(d),
                label: `Older than ${periodLabel(d)}`,
              }))}
              className="w-48"
            />
            <Button
              disabled={!view.older_count || running || counting}
              onClick={() => setConfirm("now")}
            >
              <AudioLines className="h-3.5 w-3.5" />
              Keep audio only…
            </Button>
          </Field>
          <Field
            label="Do this automatically"
            hint={`A few times a day, videos older than ${periodLabel(period)} go to the Trash.`}
          >
            <Switch
              checked={auto}
              onChange={(on) => void toggleAuto(on)}
              // Until the recordings of a new period are counted, nothing would
              // ask before their videos go to the Trash.
              disabled={running || counting || !usage}
              label="Keep audio only automatically"
            />
          </Field>
          {left.length ? (
            <Field
              label="Leftover videos"
              hint={
                left.length === 1
                  ? `1 video (${formatBytes(leftBytes)}) is still in its meeting's folder, although only the audio is used.`
                  : `${left.length} videos (${formatBytes(leftBytes)}) are still in their meetings' folders, although only the audio is used.`
              }
            >
              <Button disabled={running} onClick={() => setRemoving(left)}>
                <VideoOff className="h-3.5 w-3.5" />
                {left.length === 1 ? "Delete video…" : "Delete videos…"}
              </Button>
            </Field>
          ) : null}
        </div>

        {running ? (
          <Notice className="mt-4">
            <span className="inline-flex items-center gap-2">
              <Spinner />
              {progress?.total
                ? `Keeping audio only: ${progress.done} of ${progress.total}…`
                : "Keeping audio only…"}
            </span>
          </Notice>
        ) : null}
        {result && !running ? <Notice className="mt-4">{result}</Notice> : null}
        {error ? (
          <Notice tone="danger" className="mt-4">
            {error}
          </Notice>
        ) : null}
      </div>

      <Dialog
        open={confirm != null}
        onOpenChange={(open) => {
          if (!open) cancel();
        }}
        title={
          confirm === "auto"
            ? "Keep only the audio automatically?"
            : `Keep only the audio of ${recordings(view.older_count)}?`
        }
        description={
          confirm === "auto"
            ? `The ${videos} of ${recordings(view.older_count)} older than ${periodLabel(period)} go to the Trash now, and newer ones once they reach that age.`
            : `Their videos (${formatBytes(view.older_bytes)}) go to the Trash. The audio, transcripts and notes stay.`
        }
        footer={
          <>
            <Button onClick={cancel}>Cancel</Button>
            <Button variant="primary" onClick={() => void start(confirm ?? "now")}>
              {confirm === "now" ? "Keep audio only" : auto ? "Change" : "Turn on"}
            </Button>
          </>
        }
      >
        <p className="text-[13px] text-fg-muted">The space is freed once you empty the Trash.</p>
      </Dialog>
      <LeftVideosDialog
        videos={removing}
        onClose={() => {
          setRemoving(null);
          refresh();
        }}
        onDone={(text) => {
          setError(null);
          setResult(text);
        }}
      />
    </div>
  );
}
