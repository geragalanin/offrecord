import { type KeyboardEvent, useEffect, useLayoutEffect, useRef, useState } from "react";
import { api, errorText } from "../lib/api";
import { oneLine } from "../lib/format";
import { clsx } from "./ui";

/** Both states set the text alike, so it wraps at the same words. */
const text =
  "col-start-1 row-start-1 min-w-0 whitespace-pre-wrap break-words text-xl font-semibold tracking-tight";

/** How the field closes: a key in it, focus moving elsewhere, or the page going away. */
type Close = "key" | "blur" | "leave";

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
  if (saving && saving.from !== title) setSaving(null);
  const shown = saving?.from === title ? saving.to : title;
  const editing = draft !== null;

  const field = useRef<HTMLTextAreaElement>(null);
  const button = useRef<HTMLButtonElement>(null);
  // While the field is open: the title it opened with, what is typed, and
  // whether the keyboard opened it. A ref, so the field closes once, whichever
  // of Enter, Escape, blur or leaving the page comes first, with the latest text.
  const open = useRef<{ from: string; typed: string; keyboard: boolean } | null>(null);
  const refocus = useRef(false);

  useLayoutEffect(() => {
    if (editing) {
      field.current?.focus();
      field.current?.select();
    } else if (refocus.current) {
      // Keyboard users keep their place; a mouse user gets no ring around the title.
      refocus.current = false;
      button.current?.focus();
    }
  }, [editing]);

  const finish = (keep: boolean, how: Close) => {
    const was = open.current;
    if (!was) return;
    open.current = null;
    if (how !== "leave") {
      setDraft(null);
      refocus.current = how === "key" && was.keyboard;
    }
    // Only a change the user made is saved: an untouched field leaves alone a
    // title that changed meanwhile (notes name the meeting while it is open).
    const typed = was.typed.trim();
    if (!keep || !typed || typed === was.from) return;
    if (how !== "leave") setSaving({ from: title, to: typed });
    api.renameMeeting(meetingId, typed).catch((e) => {
      setSaving(null);
      onError(errorText(e));
    });
  };

  // Leaving the page from elsewhere (the menu bar, a shortcut) brings no blur:
  // save what was typed then too.
  const finishRef = useRef(finish);
  useLayoutEffect(() => {
    finishRef.current = finish;
  });
  useEffect(() => () => finishRef.current(true, "leave"), []);

  const onKeyDown = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    // Safari sends the Enter that ends a composition (Japanese, Chinese)
    // after it ends, with keyCode 229: that Enter picks the text, not the title.
    if (e.nativeEvent.isComposing || e.keyCode === 229) return;
    if (e.key === "Enter") {
      e.preventDefault();
      finish(true, "key");
    } else if (e.key === "Escape") {
      e.preventDefault();
      finish(false, "key");
    }
  };

  if (!editing) {
    return (
      <button
        ref={button}
        type="button"
        onClick={(e) => {
          // A click from Enter or Space has no mouse clicks to count.
          open.current = { from: shown, typed: shown, keyboard: e.detail === 0 };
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
        onChange={(e) => {
          const el = e.target;
          const typed = oneLine(el.value);
          if (typed !== el.value) {
            // Pasted line breaks became spaces: keep the caret after the paste
            // (React leaves a field alone that already holds its value).
            const at = Math.min(typed.length, oneLine(el.value.slice(0, el.selectionEnd)).length);
            el.value = typed;
            el.setSelectionRange(at, at);
          }
          if (open.current) open.current.typed = typed;
          setDraft(typed);
        }}
        // Switching to another app keeps the field open, to paste from there.
        onBlur={() => document.hasFocus() && finish(true, "blur")}
        onKeyDown={onKeyDown}
        className={clsx(
          text,
          "selectable h-full w-full resize-none overflow-hidden bg-transparent outline-none placeholder:text-fg-subtle",
        )}
      />
    </div>
  );
}
