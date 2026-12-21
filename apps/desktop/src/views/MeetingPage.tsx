import { ArrowLeft } from "lucide-react";
import { type ReactNode, useState } from "react";
import { MeetingFrame, type MeetingTab } from "../components/MeetingFrame";
import { Live, NoFfmpeg, Working } from "../components/Status";
import { Badge, Button, clsx, Notice } from "../components/ui";
import { type AppInfo, api, type MeetingCard, type PendingRecording } from "../lib/api";
import { useMeeting, useNow } from "../lib/data";
import { formatClock, formatDateTime, formatDuration, sourceLabel } from "../lib/format";
import type { Router } from "../lib/route";
import { MeetingView } from "./Meeting";

/** What follows by itself once the recording is saved, as `jobs.rs` decides. */
function whatFollows(info: AppInfo): string | null {
  const { auto_transcribe, auto_summarize } = info.config;
  if (!auto_transcribe || info.over_budget || info.stt_error) return null;
  return auto_summarize && !info.llm_error ? "The transcript and notes" : "The transcript";
}

/**
 * The page of a recording that isn't in the library yet: what is known about
 * it, and what comes next. There is no file to play before it is saved.
 */
function PendingMeeting({
  p,
  info,
  onBack,
  tab,
  onTab,
}: {
  p: PendingRecording;
  info: AppInfo;
  onBack: () => void;
  tab: MeetingTab;
  onTab: (tab: MeetingTab) => void;
}) {
  const live = p.state === "recording";
  const now = useNow(live);
  const follows = whatFollows(info);
  return (
    <MeetingFrame
      onBack={onBack}
      title={<h1 className="text-xl font-semibold tracking-tight wrap-anywhere">{p.title}</h1>}
      facts={
        <>
          <span>{formatDateTime(p.started_at)}</span>
          {live ? (
            <span className="tabular">{formatClock(now - Date.parse(p.started_at))}</span>
          ) : p.duration_ms ? (
            <span>{formatDuration(p.duration_ms)}</span>
          ) : null}
          <Badge>{sourceLabel("recorded", p.platform)}</Badge>
        </>
      }
      notices={info.ffmpeg_ok ? null : <NoFfmpeg className="mb-4 shrink-0" />}
      player={
        <div
          className={clsx(
            "relative overflow-hidden rounded-xl border border-border bg-subtle",
            // As high as the player that comes here.
            p.media_kind === "audio" ? "h-26" : "aspect-video",
          )}
        >
          {live ? <Live /> : <Working label="Processing…" />}
        </div>
      }
      tab={tab}
      onTab={onTab}
    >
      <p className="text-[13px] text-fg-muted">
        {live
          ? follows
            ? `${follows} will be here after the call.`
            : "You can transcribe it after the call."
          : follows
            ? `Saving the recording. ${follows} will follow.`
            : "Saving the recording. Then you can transcribe it."}
      </p>
    </MeetingFrame>
  );
}

/** Nothing came of the recording, or not yet: only a notice. */
function NotSaved({
  title,
  onBack,
  children,
}: {
  title?: string;
  onBack: () => void;
  children: ReactNode;
}) {
  return (
    <div className="p-8">
      <Button variant="ghost" onClick={onBack}>
        <ArrowLeft className="h-4 w-4" /> Back
      </Button>
      {title ? <h1 className="mt-4 text-xl font-semibold tracking-tight">{title}</h1> : null}
      <div className="mt-4">{children}</div>
    </div>
  );
}

/**
 * A recording's page, from the start of the recording on (the meeting keeps
 * the id of its recording). It shows what there is so far, and the rest as it
 * gets done: every step sends `library-changed`, which loads the page's data
 * again.
 */
export function MeetingPage({
  id,
  at,
  found,
  review,
  router,
  info,
  meetings,
}: {
  id: string;
  at?: number;
  found?: string;
  review?: number;
  router: Router;
  info: AppInfo;
  meetings: MeetingCard[];
}) {
  // Kept here: the choice holds while the page goes from one state to another.
  const [tab, setTab] = useState<MeetingTab>(at != null ? "transcript" : "notes");
  // The two lists are loaded one after the other: the library's one wins.
  const isSaved = meetings.some((m) => m.id === id);
  const pending = isSaved ? undefined : info.pending_recordings.find((p) => p.id === id);
  const isFailed = !isSaved && info.failed_recordings.includes(id);
  // What was shown last stays until the meeting is loaded.
  const [last, setLast] = useState(pending);
  if (pending && pending !== last) setLast(pending);
  const { data, error } = useMeeting(id, !pending && !isFailed);
  // It was on its way and is nowhere now: `finalize_session` drops a recording
  // that got no sound or picture, as when the tab is closed while it starts.
  // Kept, because the error goes away each time the meeting is asked for again.
  const [isGone, setIsGone] = useState(false);
  const isNowhere = !!last && !pending && !isFailed && !isSaved && !data;
  if (isNowhere ? !!error && !isGone : isGone) setIsGone(isNowhere);

  if (isFailed) {
    // It waits in staging for another try.
    return (
      <NotSaved title={last?.title} onBack={router.back}>
        <Notice tone="danger" className="flex items-center justify-between gap-4">
          This recording could not be saved to the library.
          <Button size="sm" onClick={() => void api.retryFailedRecordings()}>
            Try again
          </Button>
        </Notice>
      </NotSaved>
    );
  }
  if (last && isGone) {
    return (
      <NotSaved title={last.title} onBack={router.back}>
        <Notice>Nothing was recorded.</Notice>
      </NotSaved>
    );
  }
  const waiting = pending ?? (data || error ? undefined : last);
  if (waiting) {
    return <PendingMeeting p={waiting} info={info} onBack={router.back} tab={tab} onTab={setTab} />;
  }
  return (
    <MeetingView
      id={id}
      at={at}
      found={found}
      review={review}
      router={router}
      info={info}
      tab={tab}
      onTab={setTab}
    />
  );
}
