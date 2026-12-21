import { Check, ChevronDown, ExternalLink, Minus } from "lucide-react";
import { type ReactNode, useState } from "react";
import { errorText } from "../lib/api";
import { type CallsStatus, callsApi, type Permission, type PermissionKind } from "../lib/calls";
import { Button, clsx } from "./ui";

type StepId = PermissionKind | "key";

interface StepInfo {
  id: StepId;
  title: string;
  /** Why it is needed, in one sentence. */
  detail: string;
  /** The macOS name, to find it in System Settings. */
  name?: string;
  optional?: boolean;
}

const STEPS: StepInfo[] = [
  {
    id: "system_audio",
    title: "Hear the other participants",
    detail:
      "Lets Offrecord record the sound of your call app, so everyone else is in the recording.",
    name: "System Audio Recording",
  },
  {
    id: "microphone",
    title: "Record your voice",
    detail: "Your microphone goes on its own track, so the transcript knows what you said.",
    name: "Microphone",
  },
  {
    id: "screen_recording",
    title: "Record the call window",
    detail: "For video. Only the call window is recorded, never the rest of your screen.",
    name: "Screen Recording",
    optional: true,
  },
  {
    id: "key",
    title: "Get transcripts",
    detail:
      "An xAI, OpenAI or OpenRouter API key turns recordings into transcripts and notes. You can add it any time.",
    optional: true,
  },
];

type State = "done" | "declined" | "skipped" | "pending";

function granted(p: Permission): boolean {
  return p === "granted" || p === "unknown" || p === "unsupported";
}

function Badge({ state, n, current }: { state: State; n: number; current: boolean }) {
  const base = "flex h-6 w-6 shrink-0 items-center justify-center rounded-full text-[12px]";
  if (state === "done") {
    return (
      <span className={clsx(base, "bg-success text-white")}>
        <Check className="h-3.5 w-3.5" strokeWidth={3} />
      </span>
    );
  }
  if (state === "skipped") {
    return (
      <span className={clsx(base, "border border-border-strong text-fg-subtle")}>
        <Minus className="h-3.5 w-3.5" />
      </span>
    );
  }
  if (state === "declined") {
    return (
      <span className={clsx(base, "border-[1.5px] border-danger font-semibold text-danger")}>
        !
      </span>
    );
  }
  return (
    <span
      className={clsx(
        base,
        "tabular font-medium",
        current ? "bg-primary text-primary-fg" : "border border-border-strong text-fg-muted",
      )}
    >
      {n}
    </span>
  );
}

function StepBody({
  step,
  status,
  state,
  restartable,
  onSkip,
  refresh,
}: {
  step: StepInfo;
  status: CallsStatus;
  state: State;
  restartable: boolean;
  onSkip: () => void;
  refresh: () => void;
}) {
  const [busy, setBusy] = useState(false);
  // macOS shows its own dialog only once; afterwards (or after a "no") only
  // System Settings can change it.
  const [tried, setTried] = useState(false);
  const [error, setError] = useState<string | null>(null);

  if (step.id === "key") {
    return (
      <div className="flex flex-wrap items-center gap-2">
        <Button
          variant="primary"
          size="sm"
          onClick={() => void callsApi.openApp({ view: "settings", section: "keys" })}
        >
          Add a key
        </Button>
        <Button variant="ghost" size="sm" onClick={onSkip}>
          Later
        </Button>
      </div>
    );
  }

  const kind = step.id;
  const permission = status.permissions[kind];
  const screen = kind === "screen_recording";
  const ask = async () => {
    setError(null);
    setBusy(true);
    setTried(true);
    await callsApi.requestPermission(kind).catch(() => undefined);
    setBusy(false);
    refresh();
  };
  const openSettings = () => {
    setTried(true);
    callsApi.openSettings(kind).catch((e) => setError(errorText(e)));
  };

  let hint: string | null = null;
  let actions: ReactNode;
  if (screen && tried && state !== "done") {
    hint = restartable
      ? "Turned on Offrecord in System Settings? macOS applies it after a restart."
      : "Turned on Offrecord in System Settings? It starts working the next time Offrecord opens.";
    actions = (
      <>
        {restartable ? (
          <Button
            variant="primary"
            size="sm"
            onClick={() => callsApi.restart().catch((e) => setError(errorText(e)))}
          >
            Restart Offrecord
          </Button>
        ) : null}
        <Button size="sm" onClick={openSettings}>
          Open System Settings <ExternalLink className="h-3 w-3" />
        </Button>
      </>
    );
  } else if (state === "declined" || (tried && permission !== "not_determined")) {
    hint = `Turn on Offrecord in System Settings → Privacy & Security → ${step.name}.`;
    actions = (
      <Button variant="primary" size="sm" onClick={openSettings}>
        Open System Settings <ExternalLink className="h-3 w-3" />
      </Button>
    );
  } else {
    actions = (
      <Button variant="primary" size="sm" loading={busy} onClick={() => void ask()}>
        Allow
      </Button>
    );
  }

  return (
    <div>
      {hint ? <p className="mb-3 text-[12px] text-fg-muted">{hint}</p> : null}
      <div className="flex flex-wrap items-center gap-2">
        {actions}
        {step.optional ? (
          <Button variant="ghost" size="sm" onClick={onSkip}>
            Skip
          </Button>
        ) : null}
      </div>
      {error ? <p className="mt-2 text-[12px] text-danger">{error}</p> : null}
    </div>
  );
}

/**
 * Walks through what recording desktop calls needs, one step at a time:
 * only the current step is open (why + one action), finished ones collapse
 * to a tick, the rest wait as numbered lines. Used at first launch.
 */
export function CallSetup({
  status,
  refresh,
  showKey = true,
  restartable = true,
}: {
  /** From `useCallsStatus()` in the parent, which also decides when it can go on. */
  status: CallsStatus;
  refresh: () => void;
  showKey?: boolean;
  restartable?: boolean;
}) {
  const [skipped, setSkipped] = useState<StepId[]>([]);
  const [open, setOpen] = useState<StepId | null>(null);

  const steps = STEPS.filter(
    (s) =>
      (s.id !== "microphone" || status.record_mic) &&
      (s.id !== "screen_recording" || status.records_video) &&
      (s.id !== "key" || showKey),
  );
  const stateOf = (s: StepInfo): State => {
    if (s.id === "key") {
      if (status.transcription !== null) return "done";
      return skipped.includes("key") ? "skipped" : "pending";
    }
    const p = status.permissions[s.id];
    if (granted(p)) return "done";
    if (skipped.includes(s.id)) return "skipped";
    return p === "denied" ? "declined" : "pending";
  };
  const current = steps.find((s) => !["done", "skipped"].includes(stateOf(s)))?.id ?? null;
  const expanded = open ?? current;

  return (
    <ol className="overflow-hidden rounded-xl border border-border">
      {steps.map((step, i) => {
        const state = stateOf(step);
        const isOpen = expanded === step.id && state !== "done";
        const summary =
          state === "done"
            ? step.id === "key"
              ? `Using ${status.transcription}`
              : "Allowed"
            : state === "skipped"
              ? "Skipped"
              : null;
        return (
          <li
            key={step.id}
            className={clsx("border-b border-border last:border-b-0", isOpen && "bg-surface")}
          >
            <button
              type="button"
              onClick={() => setOpen(isOpen ? null : step.id)}
              disabled={state === "done"}
              className="flex w-full items-center gap-3 px-4 py-3.5 text-left disabled:cursor-default"
            >
              <Badge state={state} n={i + 1} current={step.id === current} />
              <span
                className={clsx(
                  "min-w-0 flex-1 truncate text-[14px]",
                  isOpen ? "font-semibold" : "font-medium",
                  state === "pending" && !isOpen && step.id !== current && "text-fg-muted",
                )}
              >
                {step.title}
              </span>
              {step.optional && state !== "done" ? (
                <span className="shrink-0 text-[12px] text-fg-subtle">Optional</span>
              ) : null}
              {summary ? (
                <span
                  className={clsx(
                    "shrink-0 text-[12px]",
                    state === "done" ? "text-success" : "text-fg-subtle",
                  )}
                >
                  {summary}
                </span>
              ) : (
                <ChevronDown
                  className={clsx(
                    "h-4 w-4 shrink-0 text-fg-subtle transition-transform",
                    isOpen && "rotate-180",
                  )}
                />
              )}
            </button>
            {isOpen ? (
              <div className="pr-4 pb-4 pl-[52px]">
                <p className="mb-3 text-[13px] text-fg-muted">
                  {step.detail}
                  {step.name ? (
                    <span className="text-fg-subtle"> macOS calls it {step.name}.</span>
                  ) : null}
                </p>
                <StepBody
                  step={step}
                  status={status}
                  state={state}
                  restartable={restartable}
                  onSkip={() => {
                    setSkipped((s) => [...s, step.id]);
                    setOpen(null);
                  }}
                  refresh={refresh}
                />
              </div>
            ) : null}
          </li>
        );
      })}
    </ol>
  );
}
