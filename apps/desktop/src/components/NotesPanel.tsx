import { useQueryClient } from "@tanstack/react-query";
import {
  AlertCircle,
  ChevronLeft,
  ChevronRight,
  LayoutTemplate,
  Pencil,
  Sparkles,
  Trash2,
} from "lucide-react";
import { type ReactNode, useEffect, useMemo, useRef, useState } from "react";
import ReactMarkdown from "react-markdown";
import remarkGfm from "remark-gfm";
import {
  type AppInfo,
  api,
  errorText,
  type MeetingDetail,
  type NotesFrom,
  type NotesVersion,
} from "../lib/api";
import { keys } from "../lib/data";
import { formatDateTime, parseTimestamp } from "../lib/format";
import { isEnter } from "../lib/keys";
import {
  CUSTOM_NOTES,
  failedFrom,
  isWriting,
  type Kind,
  kindFrom,
  NO_TEMPLATE,
  type NotesKind,
  notesView,
  outdated,
  type Picked,
  usualKind,
} from "../lib/notes";
import { isComing, notesStatus, whyNotNow } from "../lib/notesStatus";
import { showStart } from "../lib/scroll";
import { markTimes } from "../lib/times";
import { ProducedBy } from "./ProducedBy";
import { Button, Dialog, Input, Notice, Select, Spinner, Textarea } from "./ui";

type Seek = (ms: number) => void;

/** In the list of kinds: asks for own instructions. Kinds have a prefix, so no id is the same. */
const NEW = "new";
const optionOf = (kind: Kind) => (kind === null ? "custom" : `template:${kind}`);

/** What there is of a kind, at the end of its line in the list. */
function stateOf({ kind, versions }: NotesKind, failed: NotesFrom | null): string | undefined {
  if (failed && kindFrom(failed) === kind) return "Failed";
  if (versions.length > 1) return `${versions.length} versions`;
  return versions.length ? "Written" : undefined;
}

/**
 * A meeting's notes: one kind at a time, picked from the templates, in its
 * newest version or an earlier one.
 */
export function NotesPanel({
  detail,
  info,
  picked,
  onPick,
  found,
  since,
  onSeek,
}: {
  detail: MeetingDetail;
  info: AppInfo;
  picked: Picked | null;
  onPick: (picked: Picked) => void;
  /** Text that a search found in the notes. */
  found?: string;
  /** When the page was opened. */
  since: number;
  onSeek: Seek;
}) {
  const { meeting } = detail;
  const client = useQueryClient();
  const { kinds, shown, version, index, attempt } = notesView(detail, info, picked, found);
  const [error, setError] = useState<string | null>(null);
  /** Between a click and the page knowing about it: a second one would ask twice. */
  const [sending, setSending] = useState(false);
  /** Own instructions being typed; `null` while nobody does. */
  const [asking, setAsking] = useState<string | null>(null);
  const opensDialog = useRef(false);
  const [saving, setSaving] = useState<string | null>(null);
  const [deleting, setDeleting] = useState<Deleting | null>(null);
  const panelRef = useRef<HTMLDivElement | null>(null);

  /** The words on the screen: of this version, or of notes that aren't there yet. */
  const words = shown.kind === null ? (version ? version.instructions : attempt) : undefined;
  /** What to write this kind from; nothing without its template. */
  const from: NotesFrom | null =
    words != null
      ? { instructions: words }
      : shown.template
        ? { template: shown.template.id }
        : null;

  const nameOf = (kind: Kind) =>
    kinds.find((k) => k.kind === kind)?.name ?? (kind === null ? CUSTOM_NOTES : kind);
  const usual = usualKind(detail, info);
  const status = { kind: shown.kind, written: !!version, usual, nameOf };
  const writing = isWriting(detail);
  const coming = isComing(detail, status);
  const blocked = whyNotNow(detail, info.llm_error);
  const canWrite = !blocked && !sending;
  const isNewest = index === shown.versions.length - 1 && attempt === undefined;
  const old = version && isNewest && canWrite ? outdated(version, meeting) : null;
  const failed = failedFrom(detail);
  const isFailed = !!failed && kindFrom(failed) === shown.kind;
  const failedAt = Date.parse(meeting.stages.summarize.updated_at ?? "");
  /** Others that failed while the page was open: nothing on the screen tells. */
  const missed = failed && !isFailed && failedAt > since ? kindFrom(failed) : undefined;

  // Notes that come from elsewhere (the command line tool, another computer)
  // don't take the place of the ones the user is reading.
  const isReading = !picked && !!version;
  useEffect(() => {
    if (isReading) onPick({ kind: shown.kind });
  }, [isReading, shown.kind, onPick]);

  const pick = (next: Picked) => {
    setError(null);
    onPick(next);
  };
  const write = async (from: NotesFrom) => {
    setError(null);
    setSending(true);
    try {
      await api.summarize(meeting.id, from);
      // The page knows what is being written before it goes there.
      await client.invalidateQueries({ queryKey: keys.meeting(meeting.id) });
      onPick({ kind: kindFrom(from) });
    } finally {
      setSending(false);
    }
  };
  const writeAgain = () => {
    if (from) void write(from).catch((e) => setError(errorText(e)));
  };

  const components = useMemo(
    () => ({
      // Links open in the browser: a plain one would take the app's own window
      // to the website.
      a: ({ href, children }: { href?: string; children?: ReactNode }) => (
        <a href={href} target="_blank" rel="noreferrer">
          {children}
        </a>
      ),
      // Never loaded: the notes are written from what others said, and the
      // address of a picture could carry some of it to a website.
      img: ({ alt }: { alt?: string }) => (alt ? <em>{alt}</em> : null),
      // `[12:05]` in the notes plays that moment.
      time: ({ children }: { children?: ReactNode }) => {
        const ms = parseTimestamp(String(children));
        if (ms === null) return <>{children}</>;
        return (
          <button
            type="button"
            onClick={() => onSeek(ms)}
            className="tabular rounded px-1 text-[12px] font-normal text-fg-muted ring-1 ring-border hover:text-fg"
          >
            {children}
          </button>
        );
      },
    }),
    [onSeek],
  );

  return (
    <div ref={panelRef} className="flex flex-col gap-4">
      <div className="flex flex-wrap items-center gap-2">
        <Select
          ariaLabel="Kind of notes"
          value={optionOf(shown.kind)}
          onChange={(value) => {
            opensDialog.current = value === NEW;
            const kind = kinds.find((k) => optionOf(k.kind) === value);
            if (kind) pick({ kind: kind.kind });
          }}
          options={[
            ...kinds.map((k) => ({
              value: optionOf(k.kind),
              label: k.name,
              hint: k.about,
              state: stateOf(k, failed),
            })),
            {
              value: NEW,
              label: kinds.some((k) => k.kind === null) ? "New custom notes…" : "Custom notes…",
              hint: "Say in your own words what to write",
              divided: true,
            },
          ]}
          onCloseAutoFocus={() => {
            // Only now: the list gives the focus back to its button, and would
            // take it from the dialog.
            if (opensDialog.current) setAsking("");
            opensDialog.current = false;
          }}
          className="w-48"
        />
        {version && from ? (
          <Button
            onClick={writeAgain}
            loading={writing && coming}
            disabled={!canWrite}
            title="Writes them again. This version stays."
          >
            {writing && coming ? null : <Sparkles className="h-3.5 w-3.5" />}
            Regenerate
          </Button>
        ) : null}
        {version && !from ? <span className="text-[12px] text-fg-muted">{NO_TEMPLATE}</span> : null}
        <Versions
          versions={shown.versions}
          index={index}
          hasAttempt={attempt !== undefined}
          onPick={(at) => pick({ kind: shown.kind, at })}
        />
      </div>
      {error ? <Notice tone="danger">{error}</Notice> : null}
      {missed !== undefined ? (
        <Notice tone="danger">
          “{nameOf(missed)}” couldn't be written.{" "}
          <button
            type="button"
            onClick={() => pick({ kind: missed })}
            className="font-medium underline"
          >
            Show why
          </button>
        </Notice>
      ) : null}
      {notesStatus(detail, info.llm_error, status).map(({ kind, text }) =>
        kind === "error" ? (
          <Notice key={text} tone="danger">
            <AlertCircle className="mr-1.5 inline h-3.5 w-3.5" />
            {text}
          </Notice>
        ) : kind === "todo" ? (
          <Notice key={text}>{text}</Notice>
        ) : (
          <div key={text} className="flex items-center gap-2 text-[13px] text-fg-muted">
            {kind === "working" ? <Spinner /> : null}
            {text}
          </div>
        ),
      )}
      {old ? (
        <Notice>
          {old}
          {from ? (
            <>
              {" "}
              <button type="button" onClick={writeAgain} className="font-medium underline">
                Write them again
              </button>
            </>
          ) : null}
        </Notice>
      ) : null}
      {words != null ? (
        <Instructions
          text={words}
          onChange={() => setAsking(words)}
          onSave={writing ? undefined : () => setSaving(words)}
        />
      ) : null}
      {version ? (
        <>
          <article className="prose-notes selectable text-[14px]">
            <ReactMarkdown
              remarkPlugins={[remarkGfm]}
              rehypePlugins={[markTimes]}
              components={components}
            >
              {version.markdown}
            </ReactMarkdown>
          </article>
          <div className="flex flex-wrap items-center justify-between gap-x-4 gap-y-1">
            <ProducedBy info={info} p={version} what="Written" dated />
            <button
              type="button"
              onClick={() => setDeleting(toDelete(shown, version, index))}
              title={shown.versions.length > 1 ? "Delete this version" : "Delete these notes"}
              className="ml-auto inline-flex items-center gap-1 rounded-md px-1.5 py-0.5 text-[12px] text-fg-muted hover:bg-subtle hover:text-fg"
            >
              <Trash2 className="h-3 w-3" />
              Delete
            </button>
          </div>
        </>
      ) : detail.transcript && !coming && from ? (
        <NotWritten
          about={shown.template && shown.about}
          label={isFailed ? "Try again" : "Write notes"}
          disabled={!canWrite}
          onWrite={writeAgain}
        />
      ) : null}

      <CustomNotesDialog
        meetingId={meeting.id}
        text={asking}
        written={detail.notes}
        blocked={blocked}
        onClose={() => setAsking(null)}
        onWrite={write}
      />
      <SaveInstructionsDialog
        meetingId={meeting.id}
        instructions={saving}
        onClose={() => setSaving(null)}
        onSaved={(kind) => pick({ kind })}
      />
      <DeleteNotesDialog
        meetingId={meeting.id}
        notes={deleting}
        onClose={() => setDeleting(null)}
        onDeleted={() => {
          pick({ kind: shown.kind });
          // The button is at the end of the notes. There, what comes up in
          // their place would look as if nothing had happened.
          showStart(panelRef.current);
        }}
      />
    </div>
  );
}

/**
 * Goes through the versions of one kind, the newest last. After them come own
 * instructions that have no notes yet, if there are any. Nothing for a single one.
 */
function Versions({
  versions,
  index,
  hasAttempt,
  onPick,
}: {
  versions: NotesVersion[];
  index: number;
  hasAttempt: boolean;
  /** When the version was written; nothing for the one that isn't yet. */
  onPick: (at: string | undefined) => void;
}) {
  const count = versions.length + (hasAttempt ? 1 : 0);
  // A kind without notes, or with one version of them.
  if (count < 2 || index < 0) return null;
  const step = (to: number, label: string, icon: ReactNode) => {
    const at = versions[to]?.at;
    return (
      <button
        type="button"
        aria-label={label}
        title={at ? `${label}, ${formatDateTime(at)}` : label}
        disabled={to < 0 || to >= count}
        onClick={() => onPick(at)}
        className="flex h-7 w-7 items-center justify-center rounded-md hover:bg-subtle hover:text-fg disabled:pointer-events-none disabled:opacity-40"
      >
        {icon}
      </button>
    );
  };
  return (
    <div className="ml-auto flex items-center text-[12px] text-fg-muted">
      {step(index - 1, "Earlier version", <ChevronLeft className="h-3.5 w-3.5" />)}
      <span className="tabular" aria-live="polite">
        {index < versions.length ? `Version ${index + 1} of ${versions.length}` : "Not written yet"}
      </span>
      {step(index + 1, "Later version", <ChevronRight className="h-3.5 w-3.5" />)}
    </div>
  );
}

/** What the user asked for, above the notes it gave. */
function Instructions({
  text,
  onChange,
  onSave,
}: {
  text: string;
  onChange: () => void;
  onSave?: () => void;
}) {
  const action =
    "inline-flex items-center gap-1 rounded-md px-1.5 py-0.5 text-[12px] text-fg-muted hover:bg-muted hover:text-fg";
  return (
    <div className="rounded-lg border border-border bg-subtle px-3 py-2 text-[13px]">
      <p className="selectable max-h-24 overflow-y-auto whitespace-pre-wrap wrap-anywhere text-fg-muted">
        {text}
      </p>
      <div className="mt-1 -ml-1.5 flex flex-wrap gap-1">
        <button type="button" onClick={onChange} className={action}>
          <Pencil className="h-3 w-3" />
          Change
        </button>
        {onSave ? (
          <button type="button" onClick={onSave} className={action}>
            <LayoutTemplate className="h-3 w-3" />
            Save as a template
          </button>
        ) : null}
      </div>
    </div>
  );
}

/** In place of notes of a kind that the meeting doesn't have yet. */
function NotWritten({
  about,
  label,
  disabled,
  onWrite,
}: {
  about?: string;
  label: string;
  disabled: boolean;
  onWrite: () => void;
}) {
  return (
    <div className="flex flex-col items-center rounded-lg border border-dashed border-border-strong px-6 py-10 text-center">
      <p className="text-[14px] font-medium">Not written for this meeting yet</p>
      {about ? <p className="mt-1 max-w-sm text-[13px] text-fg-muted">{about}</p> : null}
      <Button variant="primary" className="mt-4" disabled={disabled} onClick={onWrite}>
        <Sparkles className="h-3.5 w-3.5" />
        {label}
      </Button>
    </div>
  );
}

/**
 * What was typed into the dialog and has no notes yet, per meeting: `text` in
 * place of `base`, the words it started with. It stays when the dialog is closed
 * by accident, for a look at the transcript, and when writing fails.
 */
const drafts = new Map<string, { base: string; text: string }>();

/** For a field that opens with text in it: typing goes on after that. */
const caretAtEnd = (field: HTMLTextAreaElement | null) =>
  field?.setSelectionRange(field.value.length, field.value.length);

/**
 * Asks for notes in the user's own words: for this meeting only, or as a new
 * template. `text` is what to change, empty for new ones, `null` while it is
 * closed.
 */
function CustomNotesDialog({
  meetingId,
  text,
  written,
  blocked,
  onClose,
  onWrite,
}: {
  meetingId: string;
  text: string | null;
  /** The notes there are: their instructions are no drafts any more. */
  written: NotesVersion[];
  /** Why nothing can be written now. */
  blocked: string | null;
  onClose: () => void;
  onWrite: (from: NotesFrom) => Promise<void>;
}) {
  const client = useQueryClient();
  const [words, setWords] = useState("");
  const [keep, setKeep] = useState(false);
  const [name, setName] = useState("");
  /** The template it was saved as, when writing failed after that. */
  const [saved, setSaved] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [wasText, setWasText] = useState<string | null>(null);
  if (text !== wasText) {
    setWasText(text);
    if (text !== null) {
      const draft = drafts.get(meetingId);
      const isDone = written.some((v) => v.instructions === draft?.text.trim());
      setWords(draft && draft.base === text && !isDone ? draft.text : text);
      setKeep(false);
      setName("");
      setSaved("");
      setError(null);
    }
  }

  const instructions = words.trim();
  const isReady = !blocked && !!instructions && (!keep || !!name.trim());
  const submit = async () => {
    if (busy || !isReady) return;
    setBusy(true);
    setError(null);
    try {
      if (keep) {
        const template = await api.saveTemplate({
          id: saved,
          name,
          description: "",
          prompt: instructions,
        });
        // Another try changes it, and doesn't make a second one.
        setSaved(template);
        drafts.delete(meetingId);
        await client.invalidateQueries({ queryKey: keys.app });
        await onWrite({ template });
      } else await onWrite({ instructions });
      onClose();
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Dialog
      open={text !== null}
      onOpenChange={(open) => {
        if (!open && !busy) onClose();
      }}
      title={CUSTOM_NOTES}
      description="Say what to write from this meeting, in any form."
      width="max-w-xl"
      footer={
        <>
          <Button
            onClick={() => {
              drafts.delete(meetingId);
              onClose();
            }}
            disabled={busy}
          >
            Cancel
          </Button>
          <Button
            variant="primary"
            loading={busy}
            disabled={!isReady}
            onClick={() => void submit()}
          >
            Write notes
          </Button>
        </>
      }
    >
      <Textarea
        ref={caretAtEnd}
        autoFocus
        rows={6}
        value={words}
        onChange={(e) => {
          setWords(e.target.value);
          drafts.set(meetingId, { base: text ?? "", text: e.target.value });
        }}
        aria-label="What to write"
        placeholder="A short follow-up email to the client: what we agreed on, who does what, and when we talk next."
      />
      <label className="mt-3 flex items-start gap-2.5 text-[13px]">
        <input
          type="checkbox"
          checked={keep}
          onChange={(e) => setKeep(e.target.checked)}
          className="mt-0.5 h-4 w-4 shrink-0 accent-[var(--fg)]"
        />
        <span>
          Save as a template
          <span className="block text-[12px] text-fg-muted">
            To use it for other meetings too. Otherwise it stays with this one.
          </span>
        </span>
      </label>
      {keep ? (
        <Input
          autoFocus
          value={name}
          onChange={(e) => setName(e.target.value)}
          onKeyDown={(e) => {
            if (isEnter(e)) void submit();
          }}
          aria-label="Template name"
          placeholder="Template name"
          className="mt-3"
        />
      ) : null}
      {blocked && !busy ? <Notice className="mt-3">{blocked}</Notice> : null}
      {error ? (
        <Notice tone="danger" className="mt-3">
          {error}
        </Notice>
      ) : null}
    </Dialog>
  );
}

/** Makes a template of instructions that turned out well. */
function SaveInstructionsDialog({
  meetingId,
  instructions,
  onClose,
  onSaved,
}: {
  meetingId: string;
  /** `null` while it is closed. */
  instructions: string | null;
  onClose: () => void;
  onSaved: (template: string) => void;
}) {
  const client = useQueryClient();
  const [name, setName] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    if (instructions === null) return;
    setName("");
    setError(null);
  }, [instructions]);

  const save = async () => {
    if (busy || instructions === null || !name.trim()) return;
    setBusy(true);
    setError(null);
    try {
      const template = await api.saveInstructions(meetingId, instructions, name);
      // Both know about the new kind before it is shown.
      await Promise.all(
        [keys.app, keys.meeting(meetingId)].map((queryKey) =>
          client.invalidateQueries({ queryKey }),
        ),
      );
      onSaved(template);
      onClose();
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Dialog
      open={instructions !== null}
      onOpenChange={(open) => {
        if (!open && !busy) onClose();
      }}
      title="Save as a template"
      description="You can then pick it in any meeting, and change it in Settings → Templates."
      footer={
        <>
          <Button onClick={onClose} disabled={busy}>
            Cancel
          </Button>
          <Button
            variant="primary"
            loading={busy}
            disabled={!name.trim()}
            onClick={() => void save()}
          >
            Save
          </Button>
        </>
      }
    >
      <Input
        autoFocus
        value={name}
        onChange={(e) => setName(e.target.value)}
        onKeyDown={(e) => {
          if (isEnter(e)) void save();
        }}
        aria-label="Template name"
        placeholder="Template name"
      />
      {error ? (
        <Notice tone="danger" className="mt-3">
          {error}
        </Notice>
      ) : null}
    </Dialog>
  );
}

/** The version to delete, and how the question names it. */
interface Deleting {
  at: string;
  title: string;
  text: string;
}

function toDelete(k: NotesKind, { at }: NotesVersion, index: number): Deleting {
  return k.versions.length > 1
    ? {
        at,
        title: `Delete version ${index + 1} of “${k.name}”?`,
        text: `Written on ${formatDateTime(at)}. It will be deleted for good; the other ${
          k.versions.length > 2 ? "versions stay" : "version stays"
        }.`,
      }
    : {
        at,
        title: `Delete “${k.name}”?`,
        text: "These notes will be deleted for good. The recording and the transcript stay.",
      };
}

function DeleteNotesDialog({
  meetingId,
  notes,
  onClose,
  onDeleted,
}: {
  meetingId: string;
  /** `null` while it is closed. */
  notes: Deleting | null;
  onClose: () => void;
  onDeleted: () => void;
}) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    if (notes) setError(null);
  }, [notes]);

  const run = async () => {
    if (!notes) return;
    setBusy(true);
    setError(null);
    try {
      await api.deleteNotes(meetingId, notes.at);
      onDeleted();
      onClose();
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Dialog
      open={notes !== null}
      onOpenChange={(open) => {
        if (!open && !busy) onClose();
      }}
      title={notes?.title ?? ""}
      description={notes?.text}
      footer={
        <>
          <Button onClick={onClose} disabled={busy}>
            Cancel
          </Button>
          <Button variant="danger" loading={busy} onClick={() => void run()}>
            Delete
          </Button>
        </>
      }
    >
      {error ? <Notice tone="danger">{error}</Notice> : null}
    </Dialog>
  );
}
