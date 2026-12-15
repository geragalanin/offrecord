import { Check, Plus, X } from "lucide-react";
import { type KeyboardEvent, useEffect, useMemo, useState } from "react";
import { api, errorText } from "../lib/api";
import { normalizeTag, sameTag, type TagCount, tagKey, uniqueTags } from "../lib/tags";
import { Button, clsx, Dialog, Input, Notice, Popover } from "./ui";

/** Tags under a card's date: the first few, then how many more. */
export function CardTags({ tags, max = 3 }: { tags: string[]; max?: number }) {
  if (!tags.length) return null;
  const rest = tags.length - max;
  return (
    <div className="mt-1.5 flex min-w-0 items-center gap-1 overflow-hidden">
      {tags.slice(0, max).map((t) => (
        <span
          key={t}
          className="max-w-[8rem] shrink-0 truncate rounded-full border border-border px-1.5 text-[11px] leading-[18px] text-fg-muted"
        >
          {t}
        </span>
      ))}
      {rest > 0 ? (
        <span className="shrink-0 text-[11px] text-fg-subtle" title={tags.slice(max).join(", ")}>
          +{rest}
        </span>
      ) : null}
    </div>
  );
}

/** A meeting's tag: the name opens the tag's recordings, × takes it off. */
function TagChip({
  tag,
  onOpen,
  onRemove,
}: {
  tag: string;
  onOpen: () => void;
  onRemove: () => void;
}) {
  return (
    <span className="inline-flex h-6 max-w-[16rem] items-center rounded-full border border-border text-[12px] text-fg-muted">
      <button
        type="button"
        onClick={onOpen}
        className="truncate pr-1 pl-2.5 hover:text-fg"
        title={`Show recordings tagged ${tag}`}
      >
        {tag}
      </button>
      <button
        type="button"
        onClick={onRemove}
        aria-label={`Remove the tag ${tag}`}
        title="Remove tag"
        className="mr-1 flex h-4 w-4 shrink-0 items-center justify-center rounded-full text-fg-subtle hover:bg-muted hover:text-fg"
      >
        <X className="h-3 w-3" />
      </button>
    </span>
  );
}

type PickerRow =
  | { kind: "tag"; name: string; count: number; on: boolean }
  | { kind: "new"; name: string };

/**
 * Finds a tag of the library or creates one. Choosing a tag the meeting has
 * takes it off again; the list stays open for the next one.
 */
function TagPicker({
  library,
  current,
  onAdd,
  onRemove,
  compact,
}: {
  library: TagCount[];
  current: string[];
  onAdd: (tag: string) => Promise<void>;
  onRemove: (tag: string) => Promise<void>;
  /** Only a + (the meeting has tags already). */
  compact: boolean;
}) {
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const [active, setActive] = useState(0);

  const rows = useMemo<PickerRow[]>(() => {
    const typed = normalizeTag(query);
    const key = tagKey(query);
    const matches: PickerRow[] = library
      .filter((t) => !key || tagKey(t.name).includes(key))
      .map((t) => ({
        kind: "tag",
        name: t.name,
        count: t.count,
        on: current.some((c) => sameTag(c, t.name)),
      }));
    const exists = library.some((t) => tagKey(t.name) === key);
    return typed && !exists ? [...matches, { kind: "new", name: typed }] : matches;
  }, [library, current, query]);

  const choose = (row: PickerRow | undefined) => {
    if (!row) return;
    setQuery("");
    setActive(0);
    void (row.kind === "tag" && row.on ? onRemove(row.name) : onAdd(row.name));
  };

  const onKeyDown = (e: KeyboardEvent<HTMLInputElement>) => {
    // Keys that pick text while composing (Japanese, Chinese) are not for the
    // list; Safari sends the last Enter after the composition, with keyCode 229.
    if (e.nativeEvent.isComposing || e.keyCode === 229) return;
    if (e.key === "ArrowDown") {
      e.preventDefault();
      setActive((i) => Math.min(i + 1, rows.length - 1));
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      setActive((i) => Math.max(i - 1, 0));
    } else if (e.key === "Enter") {
      e.preventDefault();
      choose(rows[active]);
    }
  };

  return (
    <Popover.Root
      open={open}
      onOpenChange={(v) => {
        setOpen(v);
        if (!v) setQuery("");
      }}
    >
      <Popover.Trigger asChild>
        <button
          type="button"
          aria-label="Add tag"
          title="Add tag"
          className={clsx(
            "inline-flex h-6 items-center justify-center gap-1 rounded-full border border-dashed border-border-strong text-[12px] text-fg-muted transition-colors hover:bg-subtle hover:text-fg",
            compact ? "w-6" : "pr-2.5 pl-2",
          )}
        >
          <Plus className="h-3 w-3" />
          {compact ? null : "Add tag"}
        </button>
      </Popover.Trigger>
      <Popover.Content className="w-64">
        <div className="border-b border-border p-1.5">
          <Input
            autoFocus
            value={query}
            onChange={(e) => {
              setQuery(e.target.value);
              setActive(0);
            }}
            onKeyDown={onKeyDown}
            placeholder={library.length ? "Find or create a tag" : "New tag"}
            aria-label="Tag"
            bare
            className="h-7 px-1.5"
          />
        </div>
        <div className="max-h-64 overflow-y-auto p-1" role="listbox" aria-label="Tags">
          {rows.length ? (
            rows.map((row, i) => (
              <button
                key={row.kind === "new" ? "\u0000new" : row.name}
                type="button"
                role="option"
                aria-selected={row.kind === "tag" && row.on}
                onMouseEnter={() => setActive(i)}
                onClick={() => choose(row)}
                className={clsx(
                  "flex h-7 w-full items-center gap-2 rounded-md px-2 text-left text-[13px]",
                  i === active && "bg-subtle",
                )}
              >
                {row.kind === "new" ? (
                  <>
                    <Plus className="h-3.5 w-3.5 shrink-0 text-fg-muted" />
                    <span className="min-w-0 flex-1 truncate">
                      Create <span className="font-medium">“{row.name}”</span>
                    </span>
                  </>
                ) : (
                  <>
                    <span className="flex h-3.5 w-3.5 shrink-0 items-center justify-center">
                      {row.on ? <Check className="h-3.5 w-3.5" /> : null}
                    </span>
                    <span className="min-w-0 flex-1 truncate">{row.name}</span>
                    <span className="tabular text-[12px] text-fg-subtle">{row.count}</span>
                  </>
                )}
              </button>
            ))
          ) : (
            <div className="px-2 py-1.5 text-[12px] text-fg-subtle">
              {library.length ? "No such tag." : "Type a name to create the first tag."}
            </div>
          )}
        </div>
      </Popover.Content>
    </Popover.Root>
  );
}

/**
 * A meeting's tags with a way to add and remove them. The parent lays them out,
 * so they follow what is before them and wrap one by one.
 */
export function MeetingTags({
  meetingId,
  tags,
  library,
  onOpenTag,
  onError,
}: {
  meetingId: string;
  tags: string[];
  library: TagCount[];
  onOpenTag: (tag: string) => void;
  onError: (message: string) => void;
}) {
  const add = async (tag: string) => {
    await api.addMeetingTag(meetingId, tag).catch((e) => onError(errorText(e)));
  };
  const remove = async (tag: string) => {
    await api.removeMeetingTag(meetingId, tag).catch((e) => onError(errorText(e)));
  };
  const shown = uniqueTags(tags);
  return (
    <>
      {shown.map((t) => (
        <TagChip key={t} tag={t} onOpen={() => onOpenTag(t)} onRemove={() => void remove(t)} />
      ))}
      <TagPicker
        library={library}
        current={shown}
        onAdd={add}
        onRemove={remove}
        compact={shown.length > 0}
      />
    </>
  );
}

export function RenameTagDialog({
  tag,
  library,
  open,
  onOpenChange,
  onRenamed,
}: {
  tag: string;
  library: TagCount[];
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onRenamed: (name: string) => void;
}) {
  const [name, setName] = useState(tag);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (open) {
      setName(tag);
      setError(null);
    }
  }, [open, tag]);

  const typed = normalizeTag(name);
  const merges = !sameTag(typed, tag) && library.some((t) => sameTag(t.name, typed));
  // Saving the same name still makes hand-edited spellings of it one.
  const spellings = library.find((t) => sameTag(t.name, tag))?.spellings ?? 1;
  const unchanged = typed === tag && spellings <= 1;

  const save = async () => {
    if (!typed || unchanged || saving) return;
    setSaving(true);
    setError(null);
    try {
      const saved = await api.renameTag(tag, typed);
      onOpenChange(false);
      onRenamed(saved);
    } catch (e) {
      setError(errorText(e));
    } finally {
      setSaving(false);
    }
  };

  return (
    <Dialog
      open={open}
      onOpenChange={(v) => {
        if (!saving) onOpenChange(v);
      }}
      title="Rename tag"
      footer={
        <>
          <Button onClick={() => onOpenChange(false)} disabled={saving}>
            Cancel
          </Button>
          <Button
            variant="primary"
            disabled={!typed || unchanged}
            loading={saving}
            onClick={() => void save()}
          >
            {merges ? "Merge" : "Rename"}
          </Button>
        </>
      }
    >
      <Input
        autoFocus
        value={name}
        onChange={(e) => setName(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Enter") void save();
        }}
        aria-label="Tag name"
      />
      {merges ? (
        <p className="mt-2 text-[12px] text-fg-muted">
          “{typed}” is already a tag. Its recordings and these will share it.
        </p>
      ) : null}
      {error ? (
        <Notice tone="danger" className="mt-3">
          {error}
        </Notice>
      ) : null}
    </Dialog>
  );
}

export function DeleteTagDialog({
  tag,
  count,
  open,
  onOpenChange,
  onDeleted,
}: {
  tag: string;
  count: number;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onDeleted: () => void;
}) {
  const [deleting, setDeleting] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (open) setError(null);
  }, [open]);

  const run = async () => {
    setDeleting(true);
    setError(null);
    try {
      await api.deleteTag(tag);
      onOpenChange(false);
      onDeleted();
    } catch (e) {
      setError(errorText(e));
    } finally {
      setDeleting(false);
    }
  };

  return (
    <Dialog
      open={open}
      onOpenChange={(v) => {
        if (!deleting) onOpenChange(v);
      }}
      title={`Delete the tag “${tag}”?`}
      description={`It comes off ${count === 1 ? "1 recording" : `${count} recordings`}. The recordings stay in the library.`}
      footer={
        <>
          <Button onClick={() => onOpenChange(false)} disabled={deleting}>
            Cancel
          </Button>
          <Button variant="danger" loading={deleting} onClick={() => void run()}>
            Delete tag
          </Button>
        </>
      }
    >
      {error ? <Notice tone="danger">{error}</Notice> : null}
    </Dialog>
  );
}
