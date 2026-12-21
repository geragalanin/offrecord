import type { MeetingDetail, NotesFrom, NotesVersion, Template } from "./api";

/** A kind of notes: a template's id, or `null` for the user's own instructions. */
export type Kind = string | null;

/** What the user chose to look at: a kind, and one version of it. */
export interface Picked {
  kind: Kind;
  /** When that version was written. Without it, the newest there is. */
  at?: string;
}

/** Notes by the user's own instructions, as the app and the files call them. */
export const CUSTOM_NOTES = "Custom notes";

const DEFAULT_TEMPLATE = "general-notes";

export interface NotesKind {
  kind: Kind;
  name: string;
  /** What these notes are, in a line. */
  about: string;
  /** Not there for own instructions, and for a template that was deleted or
   * belongs to another computer with the same library. */
  template?: Template;
  /** The oldest first. */
  versions: NotesVersion[];
}

export const kindOf = (v: NotesVersion): Kind =>
  // Without both it is a file that Offrecord didn't write.
  v.template ?? (v.instructions == null ? DEFAULT_TEMPLATE : null);

export const kindFrom = (from: NotesFrom): Kind => ("template" in from ? from.template : null);

type Stages = MeetingDetail["meeting"]["stages"];
/** What tells about notes that are being written, or were to be. */
type Run = Pick<MeetingDetail, "work"> & {
  meeting: { stages: Pick<Stages, "summarize" | "summarize_from"> };
};
type Facts = Pick<MeetingDetail, "notes" | "work" | "usual_notes"> & {
  meeting: { stages: Pick<Stages, "summarize" | "summarize_from" | "unwritten"> };
};

/** Whether notes are being written, or are next in the queue. */
export const isWriting = ({ work, meeting }: Run) =>
  meeting.stages.summarize.status === "running" || work?.kind === "writing_notes";

/** What notes are being written from; `null` when that isn't known (yet). */
export function writtenFrom({ work, meeting }: Run): NotesFrom | null {
  if (work?.kind === "writing_notes" && work.from) return work.from;
  const { summarize, summarize_from } = meeting.stages;
  return summarize.status === "running" ? (summarize_from ?? null) : null;
}

/** What the last notes were to be written from, when that failed. */
export function failedFrom(detail: Run): NotesFrom | null {
  const { summarize, summarize_from } = detail.meeting.stages;
  return summarize.status === "failed" && !isWriting(detail) ? (summarize_from ?? null) : null;
}

/** The kind that is being written: the usual one as long as nobody said which. */
export function writtenKind(detail: Run, usual: Kind): Kind | undefined {
  if (!isWriting(detail)) return undefined;
  const from = writtenFrom(detail);
  return from ? kindFrom(from) : usual;
}

/** The first words of a text, for a line of a menu. */
export function firstWords(text: string, max = 64): string {
  const line = text.replace(/\s+/g, " ").trim();
  if (line.length <= max) return line;
  const cut = line.slice(0, max);
  const space = cut.lastIndexOf(" ");
  // In the middle of a word when that is a long one, or the script has no spaces.
  return `${space > max / 2 ? cut.slice(0, space) : cut.trimEnd()}…`;
}

/** Why notes of a kind can't be written again. */
export const NO_TEMPLATE = "Its template isn't on this computer";
/** The name of such a kind before it has notes, which know what it was called. */
const OTHER_TEMPLATE = "Another template";

/** What a template is for: one made of own instructions has no description. */
export const aboutTemplate = (t: Template) => t.description || firstWords(t.prompt);

/** Every kind the meeting has or can get: templates as in Settings, then the rest it has. */
export function notesKinds(detail: Facts, templates: Template[]): NotesKind[] {
  const of = (kind: Kind) => detail.notes.filter((v) => kindOf(v) === kind);
  const kinds: NotesKind[] = templates.map((t) => ({
    kind: t.id,
    name: t.name,
    about: aboutTemplate(t),
    template: t,
    versions: of(t.id),
  }));
  const add = (kind: Kind, name: string, about: string) => {
    if (kinds.some((k) => k.kind === kind)) return;
    kinds.push({ kind, name, about, versions: of(kind) });
  };
  for (const v of [...detail.notes].reverse()) {
    const kind = kindOf(v);
    if (kind !== null) add(kind, v.template_name ?? kind, NO_TEMPLATE);
  }
  // Also before the first ones are there: they are being written, or failed.
  const asked = writtenFrom(detail) ?? failedFrom(detail);
  if (asked && "template" in asked) add(asked.template, OTHER_TEMPLATE, NO_TEMPLATE);
  const words = detail.meeting.stages.unwritten ?? of(null).at(-1)?.instructions;
  if (words != null) add(null, CUSTOM_NOTES, firstWords(words));
  return kinds;
}

/**
 * What a search found in the notes, from the piece of them it shows: the line
 * with the match. The piece may go on in the next notes, but no line does.
 */
export function foundText(snippet: string): string | undefined {
  // The index marks matches with these (`MATCH_START` and `MATCH_END`).
  const match = snippet.indexOf("\ue000");
  // It is in the title.
  if (match < 0) return undefined;
  const start = snippet.lastIndexOf("\n", match) + 1;
  const end = snippet.indexOf("\n", match);
  const line = snippet.slice(start, end < 0 ? undefined : end);
  return line.replace(/[\ue000\ue001]|^…|…$/g, "").trim();
}

/** The kind whose newest version has this text. */
function kindWith(found: string | undefined, kinds: NotesKind[]): Kind | undefined {
  if (!found) return undefined;
  return kinds.find((k) => k.versions.at(-1)?.markdown.normalize("NFC").includes(found))?.kind;
}

export interface NotesView {
  kinds: NotesKind[];
  shown: NotesKind;
  /** Not there while these notes aren't written. */
  version?: NotesVersion;
  /** Which one it is among the versions of its kind, from 0. */
  index: number;
  /**
   * Own instructions that have no notes yet: they are being written, or that
   * failed. They come after the versions, as the one that isn't there.
   */
  attempt?: string;
}

/**
 * What the Notes tab shows. Until the user picks something: the notes that a
 * search found, or else what happened last. That is a run, or one that failed
 * (unless other notes would be hidden behind it), or the notes written last.
 */
export function notesView(
  detail: Facts,
  templates: Template[],
  picked: Picked | null,
  found?: string,
): NotesView {
  const kinds = notesKinds(detail, templates);
  const versionsOf = (kind: Kind) => kinds.find((k) => k.kind === kind)?.versions ?? [];
  const failed = failedFrom(detail);
  const last = detail.notes.at(-1);
  const usual = kindFrom(detail.usual_notes);
  const wanted: (Kind | undefined)[] = [
    picked?.kind,
    kindWith(found, kinds),
    writtenKind(detail, usual),
    failed && (!last || versionsOf(kindFrom(failed)).length) ? kindFrom(failed) : undefined,
    last && kindOf(last),
    usual,
  ];
  const shown = wanted
    .filter((kind) => kind !== undefined)
    .map((kind) => kinds.find((k) => k.kind === kind))
    .find((k) => k !== undefined);
  // Without any template there is nothing to write from.
  if (!shown)
    return { kinds, shown: { kind: "", name: "Notes", about: "", versions: [] }, index: -1 };

  const { versions } = shown;
  const words = detail.meeting.stages.unwritten;
  const isNew = shown.kind === null && words !== versions.at(-1)?.instructions;
  const attempt = isNew ? words : undefined;
  const at = shown.kind === picked?.kind ? versions.findIndex((v) => v.at === picked.at) : -1;
  const newest = attempt === undefined ? versions.length - 1 : versions.length;
  const index = at < 0 ? newest : at;
  return { kinds, shown, version: versions[index], index, attempt };
}

/**
 * Why notes no longer match their meeting. Said of the newest version only:
 * the others are earlier ones anyway.
 */
export function outdated(
  version: NotesVersion,
  meeting: Pick<MeetingDetail["meeting"], "transcription" | "naming" | "speakers" | "merges">,
): string | null {
  const isAfter = (at: string | undefined) => !!at && Date.parse(at) > Date.parse(version.at);
  if (isAfter(meeting.transcription?.at))
    return "The meeting was transcribed again after these notes were written.";
  const byVideo =
    Object.values(meeting.speakers ?? {}).some((s) => s.named_by === "video") ||
    (meeting.merges ?? []).some((m) => m.by === "video");
  // The notes still have the automatic names ("Speaker 2").
  if (byVideo && isAfter(meeting.naming?.at))
    return "Speaker names were read from the video after these notes were written.";
  return null;
}
