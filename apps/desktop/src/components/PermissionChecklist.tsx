import { AlertCircle, Check, ExternalLink, KeyRound, Minus, RotateCw } from "lucide-react";
import { useCallback, useEffect, useState } from "react";
import { errorText } from "../lib/api";
import { type CallsStatus, callsApi, type Permission, type PermissionKind } from "../lib/calls";
import { Button, clsx } from "./ui";

interface Item {
  kind: PermissionKind;
  /** What it gives the user, in plain words. */
  title: string;
  /** The macOS name, so it can be found in System Settings. */
  name: string;
  why: string;
}

const ITEMS: Item[] = [
  {
    kind: "system_audio",
    title: "Hear the call",
    name: "System Audio Recording",
    why: "the other participants' voices",
  },
  {
    kind: "microphone",
    title: "Your voice",
    name: "Microphone",
    why: "so you are in the transcript too",
  },
  {
    kind: "screen_recording",
    title: "Video of the call window",
    name: "Screen Recording",
    why: "only that window, never your screen",
  },
];

/** Granted, or nothing macOS lets us check (it asks when first needed). */
function ok(p: Permission): boolean {
  return p === "granted" || p === "unknown" || p === "unsupported";
}

/** Permissions a recording cannot do without, given the settings. */
export function requiredKinds(status: CallsStatus): PermissionKind[] {
  return status.record_mic ? ["system_audio", "microphone"] : ["system_audio"];
}

export function requiredGranted(status: CallsStatus): boolean {
  return requiredKinds(status).every((k) => ok(status.permissions[k]));
}

/** Calls status, refreshed every second while shown (permissions change in System Settings). */
export function useCallsStatus(intervalMs = 1_000) {
  const [status, setStatus] = useState<CallsStatus | null>(null);
  const refresh = useCallback(() => {
    void callsApi
      .status()
      .then(setStatus)
      .catch(() => undefined);
  }, []);
  useEffect(() => {
    refresh();
    const t = setInterval(refresh, intervalMs);
    return () => clearInterval(t);
  }, [refresh, intervalMs]);
  return { status, refresh };
}

function Mark({ state }: { state: "done" | "todo" | "declined" | "skipped" }) {
  if (state === "done") {
    return (
      <span className="flex h-5 w-5 shrink-0 items-center justify-center rounded-full bg-success text-white">
        <Check className="h-3 w-3" strokeWidth={3} />
      </span>
    );
  }
  if (state === "declined") {
    return (
      <span className="flex h-5 w-5 shrink-0 items-center justify-center rounded-full border-[1.5px] border-danger text-danger">
        <AlertCircle className="h-3 w-3" strokeWidth={2.5} />
      </span>
    );
  }
  if (state === "skipped") {
    return (
      <span className="flex h-5 w-5 shrink-0 items-center justify-center rounded-full border-[1.5px] border-border-strong text-fg-subtle">
        <Minus className="h-3 w-3" strokeWidth={2.5} />
      </span>
    );
  }
  return (
    <span className="block h-5 w-5 shrink-0 rounded-full border-[1.5px] border-border-strong" />
  );
}

/**
 * Optional: an API key so recordings get transcripts. The call window can't
 * take typing, so "Add key" opens Offrecord at Settings → API keys.
 */
function KeyRow({ provider, compact }: { provider: string | null; compact: boolean }) {
  const [skipped, setSkipped] = useState(false);
  const done = provider !== null;
  return (
    <li className={clsx("flex items-start gap-3", compact ? "py-2" : "py-3")}>
      <span className="flex shrink-0 pt-0.5">
        <Mark state={done ? "done" : skipped ? "skipped" : "todo"} />
      </span>
      <div className="min-w-0 flex-1">
        <div className="flex items-baseline gap-1.5 text-[13px] font-medium leading-5">
          <span className="truncate">Transcripts</span>
          <span className="shrink-0 text-[11px] font-normal text-fg-subtle">optional</span>
        </div>
        <div className="text-[12px] leading-4 text-fg-muted">
          {done
            ? `Recordings are transcribed with ${provider}.`
            : skipped
              ? "Skipped. Add a key anytime in Settings → API keys."
              : "For transcription: an xAI or OpenAI API key. You can add it later."}
        </div>
      </div>
      {done ? null : (
        <div className="flex shrink-0 items-center gap-1">
          {skipped ? null : (
            <Button size="sm" variant="ghost" onClick={() => setSkipped(true)}>
              Later
            </Button>
          )}
          <Button size="sm" onClick={() => void callsApi.openApp("keys")}>
            <KeyRound className="h-3 w-3" /> Add key
          </Button>
        </div>
      )}
    </li>
  );
}

function Row({
  item,
  status,
  required,
  restartable,
  compact,
  onChanged,
}: {
  item: Item;
  status: Permission;
  required: boolean;
  restartable: boolean;
  compact: boolean;
  onChanged: () => void;
}) {
  const [busy, setBusy] = useState(false);
  // macOS shows its dialog only once. After the first try (or a "no"), only
  // System Settings can change it, so the button goes there instead.
  const [tried, setTried] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const done = ok(status);
  const declined = status === "denied";
  const screen = item.kind === "screen_recording";
  // macOS applies Screen Recording only after the app restarts.
  const offerRestart = screen && tried && !done && restartable;

  const allow = async () => {
    setError(null);
    if (status === "not_determined" && !tried) {
      setBusy(true);
      setTried(true);
      await callsApi.requestPermission(item.kind).catch(() => undefined);
      setBusy(false);
    } else {
      setTried(true);
      await callsApi.openSettings(item.kind).catch((e) => setError(errorText(e)));
    }
    onChanged();
  };

  const action = done ? null : offerRestart ? (
    <div className="flex items-center gap-1">
      <Button
        size="sm"
        variant="ghost"
        onClick={() => void allow()}
        title={`Open Privacy & Security → ${item.name}`}
        aria-label={`Open Privacy & Security → ${item.name}`}
      >
        <ExternalLink className="h-3.5 w-3.5" />
      </Button>
      <Button
        size="sm"
        onClick={() => callsApi.restart().catch((e) => setError(errorText(e)))}
        title="macOS applies Screen Recording after Offrecord restarts"
      >
        <RotateCw className="h-3 w-3" /> Restart
      </Button>
    </div>
  ) : status === "not_determined" && !tried ? (
    <Button size="sm" variant="primary" loading={busy} onClick={() => void allow()}>
      Allow
    </Button>
  ) : (
    <Button size="sm" onClick={() => void allow()} title={`Privacy & Security → ${item.name}`}>
      Open Settings <ExternalLink className="h-3 w-3" />
    </Button>
  );

  return (
    <li className={clsx("flex items-start gap-3", compact ? "py-2" : "py-3")}>
      <span className="flex shrink-0 pt-0.5">
        <Mark state={done ? "done" : declined ? "declined" : "todo"} />
      </span>
      <div className="min-w-0 flex-1">
        <div className="flex items-baseline gap-1.5 text-[13px] font-medium leading-5">
          <span className="truncate">{item.title}</span>
          {!required ? (
            <span className="shrink-0 text-[11px] font-normal text-fg-subtle">optional</span>
          ) : null}
        </div>
        <div className="text-[12px] leading-4 text-fg-muted">
          {declined
            ? `Turn on Offrecord under ${item.name}.`
            : offerRestart
              ? "Turned it on? Restart Offrecord to finish."
              : `${item.name}: ${item.why}.`}
        </div>
        {error ? <div className="mt-1 text-[12px] text-danger">{error}</div> : null}
      </div>
      {action ? <div className="shrink-0">{action}</div> : null}
    </li>
  );
}

/**
 * What Offrecord needs to record calls from desktop apps, with one action
 * per permission: the macOS dialog, the right page of System Settings, or a
 * restart for Screen Recording.
 */
export function PermissionChecklist({
  status,
  refresh,
  restartable = true,
  compact = false,
  showKey = false,
}: {
  status: CallsStatus;
  refresh: () => void;
  restartable?: boolean;
  compact?: boolean;
  /** Also suggest an API key for transcripts (optional). */
  showKey?: boolean;
}) {
  const required = requiredKinds(status);
  const items = ITEMS.filter(
    (i) =>
      (i.kind !== "microphone" || status.record_mic) &&
      (i.kind !== "screen_recording" || status.record_video),
  );
  return (
    <ul
      className={clsx(
        "divide-y divide-border",
        compact ? "" : "rounded-xl border border-border px-4",
      )}
    >
      {items.map((item) => (
        <Row
          key={item.kind}
          item={item}
          status={status.permissions[item.kind]}
          required={required.includes(item.kind)}
          restartable={restartable}
          compact={compact}
          onChanged={refresh}
        />
      ))}
      {showKey ? <KeyRow provider={status.transcription} compact={compact} /> : null}
    </ul>
  );
}
