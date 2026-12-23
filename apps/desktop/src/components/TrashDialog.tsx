import { type ReactNode, useEffect, useRef, useState } from "react";
import { api, errorText, type LeftVideo, type Refused, type RemovedVideos } from "../lib/api";
import { formatBytes } from "../lib/format";
import { Button, Dialog, Notice } from "./ui";

/** How long **Delete permanently** can't be clicked after it takes the place of
 * another button: a double click there must not reach it. */
const ARM_MS = 1_000;

/** Moves something to the Trash. When the Trash can't take it, the dialog goes
 * on to ask whether to delete it permanently. */
export function TrashDialog<R>({
  open,
  onOpenChange,
  title,
  description,
  children,
  action,
  run,
  refusal,
  deletePermanently,
  onKept,
  onDone,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  title: string;
  description: string;
  /** Shown with the first question. */
  children?: ReactNode;
  action: { label: string; running?: string; variant?: "primary" | "danger"; disabled?: boolean };
  /** Answers with what the Trash can't take, or `null` when it is done. */
  run: () => Promise<R | null>;
  /** The second question. `keep`: what its Cancel says. */
  refusal: (refused: R) => { title: string; description: string; keep?: string };
  /** Gets what the second question was about. */
  deletePermanently: (refused: R) => Promise<void>;
  /** The user said no to the second question. */
  onKept?: (refused: R) => void;
  onDone?: () => void;
}) {
  // Boxed, so that another refusal with the same reason counts as a new one.
  const [refused, setRefused] = useState<{ what: R } | null>(null);
  const [armed, setArmed] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [running, setRunning] = useState(false);
  const cancel = useRef<HTMLButtonElement | null>(null);

  // On closing, so that the next time never starts with the second question.
  useEffect(() => {
    if (open) return;
    setRefused(null);
    setError(null);
  }, [open]);
  useEffect(() => {
    setArmed(false);
    if (!refused) return;
    // The button that had the focus is gone.
    cancel.current?.focus();
    const timer = setTimeout(() => setArmed(true), ARM_MS);
    return () => clearTimeout(timer);
  }, [refused]);

  const attempt = async (remove: () => Promise<R | null>) => {
    setRunning(true);
    setError(null);
    try {
      const what = await remove();
      if (what === null) {
        onOpenChange(false);
        onDone?.();
      } else {
        setRefused({ what });
      }
    } catch (e) {
      setError(errorText(e));
    } finally {
      setRunning(false);
    }
  };

  const close = () => {
    if (refused) onKept?.(refused.what);
    onOpenChange(false);
  };

  const second = refused && refusal(refused.what);
  return (
    <Dialog
      open={open}
      onOpenChange={() => {
        if (!running) close();
      }}
      title={second?.title ?? title}
      description={second?.description ?? description}
      footer={
        <>
          <Button ref={cancel} onClick={close} disabled={running}>
            {second?.keep ?? "Cancel"}
          </Button>
          {refused ? (
            <Button
              key="permanently"
              variant="danger"
              disabled={!armed}
              loading={running}
              onClick={() =>
                void attempt(async () => {
                  await deletePermanently(refused.what);
                  return null;
                })
              }
            >
              {running ? "Deleting…" : "Delete permanently"}
            </Button>
          ) : (
            <Button
              key="trash"
              variant={action.variant ?? "danger"}
              disabled={action.disabled}
              loading={running}
              onClick={() => void attempt(run)}
            >
              {running ? (action.running ?? action.label) : action.label}
            </Button>
          )}
        </>
      }
    >
      {refused ? null : children}
      {error ? (
        <Notice tone="danger" className={children && !refused ? "mt-3" : undefined}>
          {error}
        </Notice>
      ) : null}
    </Dialog>
  );
}

// ---------- videos ----------

const videosCount = (n: number) => (n === 1 ? "1 video" : `${n} videos`);
const theVideos = (videos: LeftVideo[]) => (videos.length === 1 ? "the video" : "the videos");
const sizeOf = (videos: LeftVideo[]) => formatBytes(videos.reduce((sum, v) => sum + v.bytes, 0));

/** Why the Trash can't take these videos, and what deleting them means. */
export function videosRefusal(videos: LeftVideo[], why: Refused[]): string {
  const one = videos.length === 1;
  const all = (reason: Refused) => why.every((w) => w === reason);
  const reason = all("no_trash")
    ? `The disk with ${one ? "this meeting" : "these meetings"} has no Trash.`
    : all("does_not_fit")
      ? `${one ? "This video doesn't" : "These videos don't"} fit in the Trash.`
      : "The Trash can't take these videos.";
  return `${reason} ${one ? "The video" : "The videos"} (${sizeOf(videos)}) will be deleted right away, and you can't restore ${one ? "it" : "them"}.`;
}

/** An error in the middle of a sentence. */
export const inBrackets = (error: string | null) =>
  `(${(error ?? "no reason").replace(/\.$/, "")})`;

const sentences = (...parts: string[]) => parts.filter(Boolean).join(" ");

/** What came of the videos that were not removed; empty when all were. */
function theRest({ gone, failed, error }: RemovedVideos, couldNot: string): string {
  const where =
    failed === 1 ? "is still in its meeting's folder" : "are still in their meetings' folders";
  return sentences(
    gone ? `${videosCount(gone)} ${gone === 1 ? "was" : "were"} already gone.` : "",
    failed
      ? `${videosCount(failed)} could not be ${couldNot} ${inBrackets(error)} and ${where}.`
      : "",
  );
}

/** Deletes videos that the user agreed to lose. Says what came of it, or throws
 * when all of them are still there. */
export async function deleteVideosPermanently(videos: LeftVideo[]): Promise<string> {
  const result = await api.deleteLeftVideosPermanently(videos.map((v) => v.id));
  if (!result.removed && !result.gone)
    throw `Could not delete ${theVideos(videos)}: ${result.error}`;
  return sentences(
    result.removed
      ? `Deleted ${videosCount(result.removed)} (${formatBytes(result.removed_bytes)}).`
      : "",
    theRest(result, "deleted"),
  );
}

/** Removes videos that keeping audio only could not move to the Trash: tries
 * the Trash again, and then offers to delete them permanently. Open while there
 * are `videos`. */
export function LeftVideosDialog({
  videos,
  onClose,
  onDone,
}: {
  videos: LeftVideo[] | null;
  onClose: () => void;
  /** What to tell the user. */
  onDone: (text: string) => void;
}) {
  const asked = videos ?? [];
  const one = asked.length === 1;

  const run = async () => {
    const result = await api.trashLeftVideos(asked.map((v) => v.id));
    const refused = asked.filter((v) => result.refused.some((r) => r.id === v.id));
    const text = sentences(
      result.removed
        ? `${videosCount(result.removed)} went to the Trash; empty it to free ${formatBytes(result.removed_bytes)}.`
        : "",
      theRest(result, "moved to the Trash"),
    );
    if (refused.length) return { videos: refused, why: result.refused.map((r) => r.why), text };
    if (!result.removed && !result.gone)
      throw `Could not move ${theVideos(asked)} to the Trash: ${result.error}`;
    onDone(text);
    return null;
  };

  return (
    <TrashDialog
      open={videos != null}
      onOpenChange={(open) => {
        if (!open) onClose();
      }}
      title={one ? "Move this video to the Trash?" : `Move ${asked.length} videos to the Trash?`}
      description={
        one
          ? `The meeting no longer uses this video (${sizeOf(asked)}). Its audio, transcript and notes stay.`
          : `The meetings no longer use these videos (${sizeOf(asked)}). Their audio, transcripts and notes stay.`
      }
      action={{ label: "Move to Trash" }}
      run={run}
      refusal={(refused) => ({
        title:
          refused.videos.length === 1
            ? "Delete this video permanently?"
            : `Delete ${refused.videos.length} videos permanently?`,
        description: sentences(refused.text, videosRefusal(refused.videos, refused.why)),
      })}
      deletePermanently={async (refused) => {
        onDone(sentences(refused.text, await deleteVideosPermanently(refused.videos)));
      }}
      onKept={(refused) => {
        if (refused.text) onDone(refused.text);
      }}
    >
      <p className="text-[13px] text-fg-muted">The space is freed once you empty the Trash.</p>
    </TrashDialog>
  );
}
