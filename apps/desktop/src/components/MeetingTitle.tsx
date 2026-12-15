import { useLayoutEffect, useRef, useState } from "react";
import { api, errorText } from "../lib/api";
import { oneLine } from "../lib/format";
import { clsx } from "./ui";

/** Both states set the text alike, so it wraps at the same words. */
const text =
  "col-start-1 row-start-1 min-w-0 whitespace-pre-wrap break-words text-xl font-semibold tracking-tight";

/**
 * A meeting's title, renamed in place: a click turns the same text into the
 * field, selected, so nothing around it moves. Enter or a click elsewhere
 * saves, Escape keeps the old title. No pencil: the text cursor and the
 * tooltip say it can be edited, as titles do in most apps.
 */
export function MeetingTitle({
  meetingId,
  title,
  onError,
}: {
  meetingId: string;
  title: string;
  onError: (message: string) => void;
}) {
  const [draft, setDraft] = useState<string | null>(null);
  // The new title shows until the meeting reloads with it, not the old one.
  const [saving, setSaving] = useState<{ from: string; to: string } | null>(null);
  const field = useRef<HTMLTextAreaElement>(null);
  // Set while the field is open: it closes once, whichever of Enter, Escape
  // or blur comes first (a field that goes away may still report a blur).
  const open = useRef(false);
  const shown = saving?.from === title ? saving.to : title;
  const editing = draft !== null;

  useLayoutEffect(() => {
    if (!editing) return;
    field.current?.focus();
    field.current?.select();
  }, [editing]);

  const finish = (keep: boolean) => {
    if (!open.current) return;
    open.current = false;
    const typed = draft?.trim() ?? "";
    setDraft(null);
    if (!keep || !typed || typed === shown) return;
    setSaving({ from: title, to: typed });
    api.renameMeeting(meetingId, typed).catch((e) => {
      setSaving(null);
      onError(errorText(e));
    });
  };

  if (!editing) {
    return (
      <button
        type="button"
        onClick={() => {
          open.current = true;
          setDraft(shown);
        }}
        className={clsx(text, "block max-w-full cursor-text text-left")}
        title="Rename"
      >
        {shown}
      </button>
    );
  }
  return (
    <div className="grid">
      {/* An invisible copy of the text gives the field the title's height.
          Emptied, the field shows the title it keeps, faded. */}
      <span aria-hidden className={clsx(text, "invisible")}>
        {`${draft || shown} `}
      </span>
      <textarea
        ref={field}
        aria-label="Title"
        rows={1}
        cols={1}
        spellCheck={false}
        placeholder={shown}
        value={draft}
        onChange={(e) => setDraft(oneLine(e.target.value))}
        // Switching to another app keeps the field open, to paste from there.
        onBlur={() => document.hasFocus() && finish(true)}
        onKeyDown={(e) => {
          if (e.nativeEvent.isComposing) return;
          if (e.key === "Enter") {
            e.preventDefault();
            finish(true);
          } else if (e.key === "Escape") {
            e.preventDefault();
            finish(false);
          }
        }}
        className={clsx(
          text,
          "selectable h-full w-full resize-none overflow-hidden bg-transparent outline-none placeholder:text-fg-subtle",
        )}
      />
    </div>
  );
}
