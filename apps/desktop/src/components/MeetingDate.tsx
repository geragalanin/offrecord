import { Pencil } from "lucide-react";
import { useId, useState } from "react";
import { api, errorText, type Meeting } from "../lib/api";
import { formatDateTime, fromLocalInput, toLocalInput } from "../lib/format";
import { Button, Input, Popover } from "./ui";

/**
 * When a meeting was recorded. An imported one tells on hover when it was
 * added too, and its date can be changed: until then it is the file's, which
 * for a download is the day it was downloaded.
 */
export function MeetingDate({ meeting }: { meeting: Meeting }) {
  const [open, setOpen] = useState(false);
  const [value, setValue] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const inputId = useId();
  const shown = formatDateTime(meeting.started_at);
  if (meeting.source !== "imported") return <span>{shown}</span>;

  const added = meeting.import?.imported_at;
  const tooltip = [
    `Recorded ${shown}${meeting.started_at_is_custom ? "" : ", judging by the file"}`,
    added ? `Added ${formatDateTime(added)}` : null,
  ]
    .filter(Boolean)
    .join("\n");
  const at = fromLocalInput(value);
  // It had ended when its file was added (as `Meeting::latest_start`).
  const latest = (added ? Date.parse(added) : Date.now()) - (meeting.duration_ms ?? 0);
  const tooLate = at != null && Date.parse(at) > latest;

  const save = async () => {
    if (!at || tooLate) return;
    // Saving what was there would only drop the seconds and mark it as set.
    if (value === toLocalInput(meeting.started_at)) {
      setOpen(false);
      return;
    }
    setSaving(true);
    try {
      await api.setMeetingDate(meeting.id, at);
      setOpen(false);
    } catch (e) {
      setError(errorText(e));
    } finally {
      setSaving(false);
    }
  };

  return (
    <Popover.Root
      open={open}
      onOpenChange={(v) => {
        setOpen(v);
        if (v) {
          setValue(toLocalInput(meeting.started_at));
          setError(null);
        }
      }}
    >
      <Popover.Trigger asChild>
        <button
          type="button"
          title={tooltip}
          className="group inline-flex items-center gap-1 transition-colors hover:text-fg"
        >
          {shown}
          <Pencil className="h-3 w-3 opacity-0 transition-opacity group-hover:opacity-50" />
        </button>
      </Popover.Trigger>
      <Popover.Content className="w-64 p-3">
        {/* Our own message for a date too late, not the browser's bubble. */}
        <form
          noValidate
          onSubmit={(e) => {
            e.preventDefault();
            void save();
          }}
        >
          <label htmlFor={inputId} className="text-[13px] font-medium">
            Recorded
          </label>
          <Input
            id={inputId}
            type="datetime-local"
            autoFocus
            required
            value={value}
            max={toLocalInput(new Date(latest).toISOString())}
            onChange={(e) => {
              setValue(e.target.value);
              setError(null);
            }}
            className="mt-1.5"
          />
          {added ? (
            <p className="mt-1.5 text-[12px] text-fg-muted">Added {formatDateTime(added)}</p>
          ) : null}
          {tooLate || error ? (
            <p className="mt-1.5 text-[12px] text-danger">
              {tooLate ? "It would end after it was added." : error}
            </p>
          ) : null}
          <div className="mt-3 flex justify-end gap-2">
            <Button size="sm" variant="ghost" onClick={() => setOpen(false)}>
              Cancel
            </Button>
            <Button
              size="sm"
              variant="primary"
              type="submit"
              disabled={!at || tooLate}
              loading={saving}
            >
              Save
            </Button>
          </div>
        </form>
      </Popover.Content>
    </Popover.Root>
  );
}
