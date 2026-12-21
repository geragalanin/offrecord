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
  type NotesKind,
  notesView,
  outdated,
  type Picked,
  usualKind,
  writtenFrom,
} from "../lib/notes";
import { isComing, notesStatus } from "../lib/notesStatus";
import { ProducedBy } from "./ProducedBy";
import { Button, Dialog, Input, Notice, Select, Spinner, Textarea } from "./ui";

type Seek = (ms: number) => void;

/** In the list of kinds: asks for own instructions. Kinds have a prefix, so no id is the same. */
const NEW = "new";
const optionOf = (kind: Kind) => (kind === null ? "custom" : `template:${kind}`);

/** What there is of a kind, at the end of its line in the list. */
function stateOf({ kind, versions }: NotesKind, failed: NotesFrom | null): string | undefined {
  if (versions.length > 1) return `${versions.length} versions`;
  if (versions.length) return "Written";
  return failed && kindFrom(failed) === kind ? "Failed" : undefined;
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
  onSeek,
}: {
  detail: MeetingDetail;
  info: AppInfo;
  picked: Picked | null;
  onPick: (picked: Picked) => void;
  /** Text that a search found in the notes. */
  found?: string;
  onSeek: Seek;
}) {
  const { meeting } = detail;
  const { kinds, shown, version, index } = notesView(detail, info, picked, found);
  const [error, setError] = useState<string | null>(null);
  /** Own instructions being typed; `null` while nobody does. */
  const [asking, setAsking] = useState<string | null>(null);
  const opensDialog = useRef(false);
  const [saving, setSaving] = useState<string | null>(null);
  const [deleting, setDeleting] = useState<Deleting | null>(null);

  const failed = failedFrom(detail);
  const run = writtenFrom(detail) ?? failed;
  /** The words on the screen: of this version, or of notes that aren't there yet. */
  const words =
    shown.kind !== null
      ? undefined
      : (version?.instructions ?? (run && "instructions" in run ? run.instructions : undefined));
  /** What to write this kind from; nothing for a template that was deleted. */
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
  const said = notesStatus(detail, info.llm_error, status);
  const writing = isWriting(detail);
  const coming = isComing(detail, status);
  const canWrite = !!detail.transcript && !info.llm_error && !detail.work && !writing;
  const isNewest = index === shown.versions.length - 1;
  const old = version && isNewest && canWrite ? outdated(version, meeting) : null;

  const pick = (next: Picked) => {
    setError(null);
    onPick(next);
  };
  const write = async (from: NotesFrom) => {
    setError(null);
    await api.summarize(meeting.id, from);
    onPick({ kind: kindFrom(from) });
  };
  const writeAgain = () => {
    if (from) void write(from).catch((e) => setError(errorText(e)));
  };

  // Make "[12:05]" timestamps in notes clickable. Links open in the browser:
  // a plain one would take the app's own window to the website.
  const components = useMemo(
    () => ({
      a: ({ href, children }: { href?: string; children?: ReactNode }) => (
        <a href={href} target="_blank" rel="noreferrer">
          {children}
        </a>
      ),
      // Never loaded: the notes are written from what others said, and the
      // address of a picture could carry some of it to a website.
      img: ({ alt }: { alt?: string }) => (alt ? <em>{alt}</em> : null),
      p: ({ children }: { children?: ReactNode }) => <p>{linkTimes(children, onSeek)}</p>,
      li: ({ children }: { children?: ReactNode }) => <li>{linkTimes(children, onSeek)}</li>,
    }),
    [onSeek],
  );

  return (
    <div className="flex flex-col gap-4">
      <div className="flex flex-wrap items-center gap-2">
        <Select
          ariaLabel="Kind of notes"
          value={optionOf(shown.kind)}
          onChange={(value) => {
            if (value === NEW) {
              opensDialog.current = true;
              setAsking("");
              return;
            }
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
          onCloseAutoFocus={(e) => {
            // The list would take the focus from the field of the dialog.
            if (opensDialog.current) e.preventDefault();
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
        {version && shown.versions.length > 1 ? (
          <Versions
            versions={shown.versions}
            index={index}
            onPick={(v) => pick({ kind: shown.kind, at: v.at })}
          />
        ) : null}
      </div>
      {error ? <Notice tone="danger">{error}</Notice> : null}
      {said.map(({ kind, text }) =>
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
            <ReactMarkdown remarkPlugins={[remarkGfm]} components={components}>
              {version.markdown}
            </ReactMarkdown>
          </article>
          <div className="flex flex-wrap items-center justify-between gap-x-4 gap-y-1">
            <ProducedBy info={info} p={version} what="Written" dated />
            <button
              type="button"
              onClick={() => setDeleting(toDelete(shown, version, index))}
              title={shown.versions.length > 1 ? "Delete this version" : "Delete these notes"}
              className="ml-auto inline-flex items-center gap-1 rounded-md px-1.5 py-0.5 text-[12px] text-fg-subtle hover:bg-subtle hover:text-fg"
            >
              <Trash2 className="h-3 w-3" />
              Delete
            </button>
          </div>
        </>
      ) : detail.transcript && !coming && from ? (
        <NotWritten
          about={shown.template && shown.about}
          label={failed && kindFrom(failed) === shown.kind ? "Try again" : "Write notes"}
          disabled={!canWrite}
          onWrite={writeAgain}
        />
      ) : null}

      <CustomNotesDialog
        text={asking}
        blocked={canWrite ? null : (said[0]?.text ?? "Wait until processing finishes.")}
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
        onDeleted={() => pick({ kind: shown.kind })}
      />
    </div>
  );
}

/** Goes through the versions of one kind, the newest last. */
function Versions({
  versions,
  index,
  onPick,
}: {
  versions: NotesVersion[];
  index: number;
  onPick: (version: NotesVersion) => void;
}) {
  const step = (to: number, label: string, icon: ReactNode) => {
    const version = versions[to];
    return (
      <button
        type="button"
        aria-label={label}
        title={version ? `${label}, ${formatDateTime(version.at)}` : undefined}
        disabled={!version}
        onClick={() => version && onPick(version)}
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
        Version {index + 1} of {versions.length}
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
 * Asks for notes in the user's own words: for this meeting only, or as a new
 * template. `text` is what to change, empty for new ones, `null` while it is
 * closed.
 */
function CustomNotesDialog({
  text,
  blocked,
  onClose,
  onWrite,
}: {
  text: string | null;
  /** Why nothing can be written now. */
  blocked: string | null;
  onClose: () => void;
  onWrite: (from: NotesFrom) => Promise<void>;
}) {
  const client = useQueryClient();
  const [words, setWords] = useState("");
  const [keep, setKeep] = useState(false);
  const [name, setName] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  /** New ones that were typed and not sent: a click next to the dialog closes it. */
  const draft = useRef("");
  useEffect(() => {
    if (text === null) return;
    setWords(text || draft.current);
    setKeep(false);
    setName("");
    setError(null);
  }, [text]);

  const submit = async () => {
    const instructions = words.trim();
    if (busy || blocked || !instructions || (keep && !name.trim())) return;
    setBusy(true);
    setError(null);
    try {
      if (keep) {
        const template = await api.saveTemplate({
          id: "",
          name,
          description: "",
          prompt: instructions,
        });
        // It is saved, also when writing fails: not once more at the next try.
        setKeep(false);
        await client.invalidateQueries({ queryKey: keys.app });
        await onWrite({ template });
      } else await onWrite({ instructions });
      draft.current = "";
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
          <Button onClick={onClose} disabled={busy}>
            Cancel
          </Button>
          <Button
            variant="primary"
            loading={busy}
            disabled={!!blocked || !words.trim() || (keep && !name.trim())}
            onClick={() => void submit()}
          >
            Write notes
          </Button>
        </>
      }
    >
      <Textarea
        autoFocus
        rows={6}
        value={words}
        onChange={(e) => {
          setWords(e.target.value);
          if (!text) draft.current = e.target.value;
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
      {blocked ? <Notice className="mt-3">{blocked}</Notice> : null}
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
        text: `Written on ${formatDateTime(at)}. It will be deleted for good; the other versions stay.`,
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

/** Replaces `[mm:ss]` in text children with buttons that seek. */
function linkTimes(children: ReactNode, onSeek: Seek): ReactNode {
  const walk = (node: ReactNode): ReactNode => {
    if (typeof node !== "string") return node;
    const parts = node.split(/(\[\d{1,2}:\d{2}(?::\d{2})?\])/g);
    if (parts.length === 1) return node;
    return parts.map((p, i) => {
      const ms = /^\[\d/.test(p) ? parseTimestamp(p) : null;
      return ms == null ? (
        p
      ) : (
        <button
          // biome-ignore lint/suspicious/noArrayIndexKey: split of one string
          key={i}
          type="button"
          onClick={() => onSeek(ms)}
          className="tabular rounded px-1 text-[12px] text-fg-muted ring-1 ring-border hover:text-fg"
        >
          {p.slice(1, -1)}
        </button>
      );
    });
  };
  return Array.isArray(children) ? children.map(walk) : walk(children);
}
