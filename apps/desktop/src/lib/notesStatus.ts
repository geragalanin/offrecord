import type { MeetingDetail } from "./api";
import { failedFrom, isWriting, type Kind, kindFrom, writtenKind } from "./notes";

/** What the Notes tab says above the notes, and how. */
export interface NotesStatus {
  /** `todo`: something the user has to do first. */
  kind: "working" | "info" | "todo" | "error";
  text: string;
}

type Stages = MeetingDetail["meeting"]["stages"];
type Facts = Pick<MeetingDetail, "work" | "transcript"> & {
  meeting: { stages: Pick<Stages, "transcribe" | "summarize" | "summarize_from"> };
};

/** The kind of notes on the screen, among the others. */
export interface Shown {
  kind: Kind;
  /** It has notes already. */
  written: boolean;
  /** Nothing comes after it: not an earlier version, nor one with an attempt behind it. */
  newest: boolean;
  /** The kind that comes by itself. */
  usual: Kind;
  nameOf: (kind: Kind) => string;
}

/** Whether notes of the kind on the screen are being written, or come next by themselves. */
export function isComing(detail: Facts, { kind, usual }: Pick<Shown, "kind" | "usual">): boolean {
  if (isWriting(detail)) return writtenKind(detail, usual) === kind;
  const { work } = detail;
  return work?.kind === "reading_names" && work.notes_follow && kind === usual;
}

/**
 * While the app works on the meeting only that is said: an error of earlier
 * notes would read as the outcome of what is still going on. Notes can't be
 * written then, nor without a transcript or a provider, so each of these says
 * why. The error of notes is said where they would be.
 */
export function notesStatus(detail: Facts, llmError: string | null, shown: Shown): NotesStatus[] {
  const { transcript, meeting } = detail;
  // The command line tool, or another computer with the same library, may be
  // transcribing it.
  const elsewhere = !transcript && meeting.stages.transcribe.status === "running";
  const work = detail.work ?? (elsewhere ? { kind: "transcribing" as const } : null);
  const written = writtenKind(detail, shown.usual);
  if (written !== undefined) {
    const what = written === shown.kind ? "notes" : `“${shown.nameOf(written)}”`;
    return [{ kind: "working", text: `Writing ${what}…` }];
  }
  const noProvider: NotesStatus[] =
    llmError && transcript ? [{ kind: "error", text: llmError }] : [];
  if (work) {
    if (noProvider.length) return noProvider;
    return [{ kind: "info", text: waitsFor(work, !!transcript, shown) }];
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
  const from = failedFrom(detail);
  if (!shown.newest || (from && kindFrom(from) !== shown.kind)) return noProvider;
  return [...noProvider, { kind: "error", text: error }];
}

/**
 * Why notes that the user is about to ask for can't be written now. What is
 * being written, or comes next, is not theirs.
 */
export function whyNotNow(detail: Facts, llmError: string | null): string | null {
  if (isWriting(detail)) return "Other notes are being written. You can write these after that.";
  const { work } = detail;
  const asked = work?.kind === "reading_names" ? { ...work, notes_follow: false } : work;
  const other: Shown = { kind: "", written: false, newest: true, usual: "", nameOf: () => "" };
  const [first] = notesStatus({ ...detail, work: asked }, llmError, other);
  const isInTheWay = !!work || !!llmError || !detail.transcript;
  return isInTheWay ? (first?.text ?? null) : null;
}

function waitsFor(
  work: NonNullable<MeetingDetail["work"]>,
  transcribed: boolean,
  shown: Shown,
): string {
  switch (work.kind) {
    case "transcribing":
      return "Notes are written from the transcript, and the meeting is being transcribed.";
    case "reading_names": {
      if (!work.notes_follow)
        return "The speakers' names are being read from the video. You can write notes after that.";
      const next =
        shown.kind !== shown.usual
          ? `“${shown.nameOf(shown.usual)}” comes next`
          : `${shown.written ? "New notes" : "Notes"} come next`;
      return `${next}, once the speakers' names are read from the video.`;
    }
    case "keeping_audio":
      return transcribed
        ? "The video is being replaced by its audio. You can write notes after that."
        : "The video is being replaced by its audio. After that you can transcribe the meeting, and then write notes.";
    case "deleting":
      return "The meeting is being deleted.";
    case "writing_notes":
      return "Writing notes…";
  }
}
