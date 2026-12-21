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
import { type ReactNode, type RefObject, useEffect, useMemo, useRef, useState } from "react";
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
import { type Draft, dropDraft, keepDraft, openDraft } from "../lib/drafts";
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
} from "../lib/notes";
import { isComing, notesStatus, whyNotNow } from "../lib/notesStatus";
import { showStart } from "../lib/scroll";
import { markTimes } from "../lib/times";
import { ProducedBy } from "./ProducedBy";
import { Button, clsx, Dialog, Input, Notice, Select, Spinner, Textarea } from "./ui";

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
  isFetching = false,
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
  /** `detail` is from before, and the present one is on its way. */
  isFetching?: boolean;
  onSeek: Seek;
}) {
  const { meeting } = detail;
  const client = useQueryClient();
  const view = notesView(detail, info.templates, picked, found);
  const { kinds, shown, version, index, attempt } = view;
  const [error, setError] = useState<string | null>(null);
  /** Between a click and the page knowing about it: a second one would ask twice. */
  const [sending, setSending] = useState(false);
  /** Own instructions being typed; `null` while nobody does. */
  const [asking, setAsking] = useState<string | null>(null);
  const [saving, setSaving] = useState<string | null>(null);
  const [deleting, setDeleting] = useState<Deleting | null>(null);
  const panelRef = useRef<HTMLDivElement | null>(null);
  const listRef = useRef<HTMLButtonElement | null>(null);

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
  const newest = index === shown.versions.length - (attempt === undefined ? 1 : 0);
  const usual = kindFrom(detail.usual_notes);
  const status = { kind: shown.kind, written: !!version, newest, usual, nameOf };
  const writing = isWriting(detail);
  const coming = isComing(detail, status);
  const blocked = whyNotNow(detail, info.llm_error);
  const canWrite = !blocked && !sending;
  const old = version && newest && canWrite ? outdated(version, meeting) : null;
  const failed = failedFrom(detail);
  const isFailed = !!failed && kindFrom(failed) === shown.kind;
  const failedAt = Date.parse(meeting.stages.summarize.updated_at ?? "");
  /** Others that failed while the page was open: nothing on the screen tells. */
  const isMissed = failed && !isFailed && failedAt > since && !detail.work;
  const missed = isMissed ? kindFrom(failed) : undefined;

  // Notes that come from elsewhere (the command line tool, another computer)
  // don't take the place of the ones the user is reading.
  const isReading = !picked && !!version && !isFetching;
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
          ref={listRef}
          ariaLabel="Kind of notes"
          value={optionOf(shown.kind)}
          onChange={(value) => {
            const kind = kinds.find((k) => optionOf(k.kind) === value);
            if (kind) pick({ kind: kind.kind });
            else setAsking("");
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
              action: true,
            },
          ]}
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
        {shown.kind && !shown.template ? (
          <span className="text-[12px] text-fg-muted">{NO_TEMPLATE}</span>
        ) : null}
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
            <DeleteButton
              title={shown.versions.length > 1 ? "Delete this version" : "Delete these notes"}
              onClick={() => setDeleting(versionToDelete(shown, version, index))}
            />
          </div>
        </>
      ) : detail.transcript && !coming && from ? (
        <>
          <NotWritten
            about={shown.template && shown.about}
            label={isFailed ? "Try again" : "Write notes"}
            disabled={!canWrite}
            onWrite={writeAgain}
          />
          {attempt !== undefined ? (
            <DeleteButton
              title="Delete these instructions"
              onClick={() => setDeleting(attemptToDelete(detail.notes.length > 0))}
            />
          ) : null}
        </>
      ) : null}

      <CustomNotesDialog
        meetingId={meeting.id}
        text={asking}
        blocked={blocked}
        onClose={() => setAsking(null)}
        onWrite={write}
      />
      <SaveInstructionsDialog
        meetingId={meeting.id}
        instructions={saving}
        returnTo={listRef}
        onClose={() => setSaving(null)}
        onSaved={(kind) => pick({ kind })}
      />
      <DeleteNotesDialog
        meetingId={meeting.id}
        what={deleting}
        returnTo={listRef}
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
  /** When the version was written; nothing for the last of them, whichever that is. */
  onPick: (at: string | undefined) => void;
}) {
  const last = versions.length - (hasAttempt ? 0 : 1);
  // A kind without notes, or with one version of them.
  if (last < 1 || index < 0) return null;
  const step = (to: number, label: string, icon: ReactNode) => {
    const at = versions[to]?.at;
    const isEnd = to < 0 || to > last;
    return (
      <button
        type="button"
        aria-label={label}
        title={at ? `${label}, ${formatDateTime(at)}` : label}
        // Not `disabled`, which takes the focus from the arrow that was pressed.
        aria-disabled={isEnd}
        onClick={() => {
          if (!isEnd) onPick(to === last ? undefined : at);
        }}
        className={clsx(
          "flex h-7 w-7 items-center justify-center rounded-md",
          isEnd ? "cursor-default opacity-40" : "hover:bg-subtle hover:text-fg",
        )}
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

/** At the end of what it deletes: that is rare, and shouldn't be in the way. */
function DeleteButton({ title, onClick }: { title: string; onClick: () => void }) {
  return (
    <button
      type="button"
      onClick={onClick}
      title={title}
      className="ml-auto inline-flex items-center gap-1 rounded-md px-1.5 py-0.5 text-[12px] text-fg-muted hover:bg-subtle hover:text-fg"
    >
      <Trash2 className="h-3 w-3" />
      Delete
    </button>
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
  blocked,
  onClose,
  onWrite,
}: {
  meetingId: string;
  text: string | null;
  /** Why nothing can be written now. */
  blocked: string | null;
  onClose: () => void;
  onWrite: (from: NotesFrom) => Promise<void>;
}) {
  const client = useQueryClient();
  const base = text ?? "";
  const [draft, setDraft] = useState<Draft>({ text: "", keep: false, name: "", saved: "" });
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [wasText, setWasText] = useState<string | null>(null);
  if (text !== wasText) {
    setWasText(text);
    if (text !== null) {
      setDraft(openDraft(meetingId, text));
      setError(null);
    }
  }
  const change = (part: Partial<Draft>) => {
    const next = { ...draft, ...part };
    setDraft(next);
    keepDraft(meetingId, base, next);
  };

  const { keep, name } = draft;
  const instructions = draft.text.trim();
  const isReady = !blocked && !!instructions && (!keep || !!name.trim());
  const submit = async () => {
    if (busy || !isReady) return;
    setBusy(true);
    setError(null);
    try {
      if (keep) {
        const template = await api.saveTemplate({
          id: draft.saved,
          name,
          description: "",
          prompt: instructions,
        });
        // Another try changes it, and doesn't make a second one.
        change({ saved: template });
        await client.invalidateQueries({ queryKey: keys.app });
        await onWrite({ template });
      } else await onWrite({ instructions });
      // The meeting has the words from now on, also when writing fails.
      dropDraft(meetingId, base);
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
              dropDraft(meetingId, base);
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
        value={draft.text}
        readOnly={busy}
        onChange={(e) => change({ text: e.target.value })}
        aria-label="What to write"
        placeholder="A short follow-up email to the client: what we agreed on, who does what, and when we talk next."
      />
      <label className="mt-3 flex items-start gap-2.5 text-[13px]">
        <input
          type="checkbox"
          checked={keep}
          disabled={busy}
          onChange={(e) => change({ keep: e.target.checked })}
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
          readOnly={busy}
          onChange={(e) => change({ name: e.target.value })}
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
  returnTo,
  onClose,
  onSaved,
}: {
  meetingId: string;
  /** `null` while it is closed. */
  instructions: string | null;
  returnTo: RefObject<HTMLElement | null>;
  onClose: () => void;
  onSaved: (template: string) => void;
}) {
  const client = useQueryClient();
  const [name, setName] = useState("");
  /** What was saved already, when the notes couldn't be moved to it. */
  const [saved, setSaved] = useState<{ words: string; template: string } | null>(null);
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
      const id = saved?.words === instructions ? saved.template : "";
      const words = { description: "", prompt: instructions };
      const template = await api.saveTemplate({ id, name, ...words });
      // Another try goes on with it, and doesn't make a second one.
      setSaved({ words: instructions, template });
      await api.notesToTemplate(meetingId, instructions, template);
      setSaved(null);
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
      returnTo={returnTo}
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

/** What to delete, and how the question names it. */
interface Deleting {
  /** When the version was written; nothing for instructions without notes. */
  at?: string;
  title: string;
  text: string;
}

const attemptToDelete = (hasNotes: boolean): Deleting => ({
  title: "Delete these instructions?",
  text: `Nothing was written from them.${hasNotes ? " Your notes stay." : ""}`,
});

function versionToDelete(k: NotesKind, { at }: NotesVersion, index: number): Deleting {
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
  what,
  returnTo,
  onClose,
  onDeleted,
}: {
  meetingId: string;
  /** `null` while it is closed. */
  what: Deleting | null;
  returnTo: RefObject<HTMLElement | null>;
  onClose: () => void;
  onDeleted: () => void;
}) {
  const client = useQueryClient();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    if (what) setError(null);
  }, [what]);

  const run = async () => {
    if (!what) return;
    setBusy(true);
    setError(null);
    try {
      if (what.at) await api.deleteNotes(meetingId, what.at);
      else await api.discardInstructions(meetingId);
      // What comes in their place is there when the dialog closes.
      await client.invalidateQueries({ queryKey: keys.meeting(meetingId) });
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
      open={what !== null}
      onOpenChange={(open) => {
        if (!open && !busy) onClose();
      }}
      returnTo={returnTo}
      title={what?.title ?? ""}
      description={what?.text}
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
