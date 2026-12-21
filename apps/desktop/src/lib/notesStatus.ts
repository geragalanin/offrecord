import type { MeetingDetail } from "./api";

/** What the Notes tab says above the notes, and how. */
export interface NotesStatus {
  /** `todo`: something the user has to do first. */
  kind: "working" | "info" | "todo" | "error";
  text: string;
}

type Facts = Pick<MeetingDetail, "work" | "transcript" | "summary_markdown"> & {
  meeting: { stages: Pick<MeetingDetail["meeting"]["stages"], "transcribe" | "summarize"> };
};

/** Whether notes are being written, or are next in the queue. */
export const writingNotes = ({ work, meeting }: Pick<Facts, "work" | "meeting">) =>
  meeting.stages.summarize.status === "running" || work?.kind === "writing_notes";

/**
 * While the app works on the meeting only that is said: an error of earlier
 * notes would read as the outcome of what is still going on. Notes can't be
 * written then, nor without a transcript or a provider, so each of these says
 * why.
 */
export function notesStatus(detail: Facts, llmError: string | null): NotesStatus[] {
  const { transcript, summary_markdown, meeting } = detail;
  // The command line tool, or another computer with the same library, may be
  // transcribing it.
  const elsewhere = !transcript && meeting.stages.transcribe.status === "running";
  const work = detail.work ?? (elsewhere ? { kind: "transcribing" as const } : null);
  if (writingNotes(detail)) return [{ kind: "working", text: "Writing notes…" }];
  const noProvider: NotesStatus[] =
    llmError && transcript ? [{ kind: "error", text: llmError }] : [];
  if (work) {
    if (noProvider.length) return noProvider;
    return [{ kind: "info", text: waitsFor(work, !!transcript, !!summary_markdown) }];
  }
  if (!transcript)
    return [
      {
        kind: "todo",
        text: "Notes are written from the transcript. Transcribe the meeting first.",
      },
    ];
  const { status, error } = meeting.stages.summarize;
  // Notes that failed for want of a provider say the same.
  if (status !== "failed" || !error || error === llmError) return noProvider;
  return [...noProvider, { kind: "error", text: error }];
}

function waitsFor(
  work: NonNullable<MeetingDetail["work"]>,
  transcribed: boolean,
  hasNotes: boolean,
): string {
  switch (work.kind) {
    case "transcribing":
      return "Notes are written from the transcript, and the meeting is being transcribed.";
    case "reading_names":
      return work.notes_follow
        ? `${hasNotes ? "New notes" : "Notes"} come next, once the speakers' names are read from the video.`
        : "The speakers' names are being read from the video. You can write notes after that.";
    case "keeping_audio":
      return transcribed
        ? "The video is being replaced by its audio. You can write notes after that."
        : "The video is being replaced by its audio. After that you can transcribe the meeting, and then write notes.";
    case "writing_notes":
      return "Writing notes…";
  }
}
