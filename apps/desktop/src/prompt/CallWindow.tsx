import { listen } from "@tauri-apps/api/event";
import { AlertCircle, Check, Mic, MicOff, Phone, Square, Video, VideoOff, X } from "lucide-react";
import { type ReactNode, useEffect, useState } from "react";
import {
  PermissionChecklist,
  requiredGranted,
  useCallsStatus,
} from "../components/PermissionChecklist";
import { clsx, Spinner } from "../components/ui";
import {
  type CallAppView,
  type CallLevels,
  type CallUi,
  callsApi,
  type PermissionKind,
} from "../lib/calls";

/** Seconds as m:ss or h:mm:ss. */
function clock(totalSeconds: number): string {
  const s = Math.max(0, Math.floor(totalSeconds));
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const ss = String(s % 60).padStart(2, "0");
  return h > 0 ? `${h}:${String(m).padStart(2, "0")}:${ss}` : `${m}:${ss}`;
}

function useNow(active: boolean): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (!active) return;
    const t = setInterval(() => setNow(Date.now()), 500);
    return () => clearInterval(t);
  }, [active]);
  return now;
}

function AppIcon({ app, size = 36 }: { app: CallAppView | null; size?: number }) {
  if (app?.icon) {
    return (
      <img
        src={app.icon}
        alt=""
        width={size}
        height={size}
        style={{ width: size, height: size }}
        className="shrink-0 self-start object-contain"
        draggable={false}
      />
    );
  }
  return (
    <span
      className="flex shrink-0 items-center justify-center rounded-lg border border-border text-fg-muted"
      style={{ width: size, height: size }}
    >
      <Phone className="h-4 w-4" />
    </span>
  );
}

const PERMISSION_NAMES: Record<PermissionKind, string> = {
  microphone: "Microphone",
  system_audio: "System Audio Recording",
  screen_recording: "Screen Recording",
};

/** The whole window is the card; its corners are rounded natively too. */
function Card({ children, className }: { children: ReactNode; className?: string }) {
  return (
    <div
      className={clsx(
        "relative h-full w-full overflow-hidden rounded-[12px] border border-border-strong bg-bg",
        className,
      )}
    >
      {children}
    </div>
  );
}

function CloseButton({ onClick, label }: { onClick: () => void; label: string }) {
  return (
    <button
      type="button"
      aria-label={label}
      title={label}
      onClick={onClick}
      className="flex h-6 w-6 shrink-0 items-center justify-center rounded-md text-fg-subtle hover:bg-subtle hover:text-fg"
    >
      <X className="h-3.5 w-3.5" />
    </button>
  );
}

function Prompt({ ui }: { ui: Extract<CallUi, { mode: "prompt" }> }) {
  const [busy, setBusy] = useState(false);
  const answer = (a: "record" | "not_now" | "dont_ask") => {
    setBusy(true);
    void callsApi.respond(a).finally(() => setBusy(false));
  };
  const total = ui.expires_at_ms ? Math.max(1, ui.expires_at_ms - ui.shown_at_ms) : 0;
  const left = ui.expires_at_ms ? Math.max(0, ui.expires_at_ms - Date.now()) : 0;
  const name = ui.app.short_name;
  return (
    <Card>
      <div className="flex h-full gap-3 px-3.5 pt-3.5 pb-3">
        <AppIcon app={ui.app} />
        <div className="flex min-w-0 flex-1 flex-col">
          <div className="flex items-start gap-2">
            <div className="min-w-0 flex-1">
              <div className="truncate text-[13px] font-semibold leading-5">
                Record this {name} {ui.app.call_noun}?
              </div>
              <div className="mt-0.5 text-[12px] leading-4 text-fg-muted">
                {ui.record_mic
                  ? `Includes your microphone, even while you're muted in ${name}.`
                  : "Only the other participants are recorded."}
              </div>
            </div>
            <CloseButton label="Not now" onClick={() => answer("not_now")} />
          </div>
          <div className="mt-auto flex items-center gap-1.5">
            <button
              type="button"
              disabled={busy}
              onClick={() => answer("record")}
              className="inline-flex h-7 items-center gap-1.5 rounded-md bg-primary px-2.5 text-[12px] font-medium text-primary-fg hover:opacity-90 disabled:opacity-50"
            >
              <span className="h-2 w-2 rounded-full bg-record" />
              Record
            </button>
            <button
              type="button"
              disabled={busy}
              onClick={() => answer("not_now")}
              className="inline-flex h-7 items-center rounded-md border border-border px-2.5 text-[12px] font-medium text-fg hover:bg-subtle disabled:opacity-50"
            >
              Not now
            </button>
            <button
              type="button"
              disabled={busy}
              onClick={() => answer("dont_ask")}
              className="ml-auto truncate px-1 text-[11px] text-fg-subtle hover:text-fg"
            >
              Don't ask for {name}
            </button>
          </div>
        </div>
      </div>
      {/* Time left before the prompt shrinks to a pill (if it does). */}
      {total > 0 ? (
        <div className="absolute right-0 bottom-0 left-0 h-[2px] bg-subtle">
          <div
            className="h-full bg-border-strong"
            style={{
              width: `${(left / total) * 100}%`,
              animation: `shrink ${left}ms linear forwards`,
            }}
          />
        </div>
      ) : null}
    </Card>
  );
}

function Pill({ children }: { children: ReactNode }) {
  return (
    <Card className="cursor-default">
      <div data-tauri-drag-region className="flex h-full items-center gap-2.5 pr-2 pl-3.5">
        {children}
      </div>
    </Card>
  );
}

/** A status icon in the indicator; clickable when it can fix something. */
function IconButton({
  title,
  tone,
  onClick,
  children,
}: {
  title: string;
  tone: "fg" | "subtle" | "muted" | "danger";
  onClick?: () => void;
  children: ReactNode;
}) {
  const color = {
    fg: "text-fg",
    subtle: "text-fg-subtle",
    muted: "text-fg-subtle opacity-60",
    danger: "text-danger",
  }[tone];
  return (
    <button
      type="button"
      title={title}
      aria-label={title}
      disabled={!onClick}
      onClick={onClick}
      className={clsx(
        "flex h-6 w-6 shrink-0 items-center justify-center rounded-md",
        color,
        onClick ? "hover:bg-subtle" : "cursor-default",
      )}
    >
      {children}
    </button>
  );
}

function Recording({ ui }: { ui: Extract<CallUi, { mode: "recording" }> }) {
  const now = useNow(true);
  const [levels, setLevels] = useState<CallLevels | null>(null);
  const [stopping, setStopping] = useState(false);
  useEffect(() => {
    const un = listen<CallLevels>("call-levels", (e) => setLevels(e.payload));
    return () => {
      void un.then((f) => f());
    };
  }, []);
  const speaking = (levels?.mic ?? 0) > 0.04;
  const micTitle = ui.mic ? `Recording ${ui.mic}` : (ui.mic_note ?? "Microphone not recorded");
  return (
    <Pill>
      <span data-tauri-drag-region className="relative flex h-2.5 w-2.5 shrink-0">
        <span className="absolute inline-flex h-full w-full animate-ping rounded-full bg-record opacity-40" />
        <span className="relative inline-flex h-2.5 w-2.5 rounded-full bg-record" />
      </span>
      <div data-tauri-drag-region className="flex min-w-0 flex-1 items-baseline gap-1.5">
        <span data-tauri-drag-region className="truncate text-[12px] font-medium">
          Recording {ui.app.short_name}
        </span>
        <span data-tauri-drag-region className="tabular shrink-0 text-[12px] text-fg-muted">
          {clock((now - ui.started_at_ms) / 1000)}
        </span>
      </div>
      <IconButton
        title={micTitle}
        tone={!ui.mic ? "danger" : speaking ? "fg" : "subtle"}
        onClick={ui.mic ? undefined : () => void callsApi.openSettings("microphone")}
      >
        {ui.mic ? <Mic className="h-3.5 w-3.5" /> : <MicOff className="h-3.5 w-3.5" />}
      </IconButton>
      <IconButton
        title={ui.video ? "Recording the call window" : (ui.video_note ?? "Video is off")}
        tone={ui.video ? "subtle" : "muted"}
        onClick={
          ui.video || !ui.video_note?.includes("Screen Recording")
            ? undefined
            : () => void callsApi.openSettings("screen_recording")
        }
      >
        {ui.video ? <Video className="h-3.5 w-3.5" /> : <VideoOff className="h-3.5 w-3.5" />}
      </IconButton>
      <button
        type="button"
        disabled={stopping}
        onClick={() => {
          setStopping(true);
          void callsApi.stop();
        }}
        className="inline-flex h-7 shrink-0 items-center gap-1.5 rounded-md border border-border px-2 text-[12px] font-medium hover:bg-subtle disabled:opacity-50"
      >
        <Square className="h-3 w-3 fill-current" />
        Stop
      </button>
    </Pill>
  );
}

/** Record was pressed but permissions are missing: explain, then start. */
function PermissionsCard({ ui }: { ui: Extract<CallUi, { mode: "permissions" }> }) {
  const { status, refresh } = useCallsStatus();
  const ready = status ? requiredGranted(status) : false;
  const [starting, setStarting] = useState(false);
  return (
    <Card>
      <div className="flex h-full flex-col px-4 pt-4 pb-3.5">
        <div className="flex items-start gap-3">
          <AppIcon app={ui.app} size={32} />
          <div className="min-w-0 flex-1">
            <div className="text-[13px] font-semibold leading-5">
              Before you record {ui.app.short_name}
            </div>
            <div className="text-[12px] leading-4 text-fg-muted">
              macOS asks once for each permission. Nothing is recorded until you press Start.
            </div>
          </div>
          <CloseButton label="Not now" onClick={() => void callsApi.respond("not_now")} />
        </div>
        <div className="mt-2 min-h-0 flex-1">
          {status ? (
            <PermissionChecklist status={status} refresh={refresh} compact showKey />
          ) : null}
        </div>
        <div className="flex items-center justify-end gap-1.5 pt-2">
          <button
            type="button"
            onClick={() => void callsApi.respond("back")}
            className="mr-auto px-1 text-[12px] text-fg-subtle hover:text-fg"
          >
            Back
          </button>
          <button
            type="button"
            disabled={!ready || starting}
            onClick={() => {
              setStarting(true);
              void callsApi.respond("record").finally(() => setStarting(false));
            }}
            className="inline-flex h-7 items-center gap-1.5 rounded-md bg-primary px-2.5 text-[12px] font-medium text-primary-fg hover:opacity-90 disabled:opacity-40"
          >
            <span className="h-2 w-2 rounded-full bg-record" />
            Start recording
          </button>
        </div>
      </div>
    </Card>
  );
}

function ErrorCard({ ui }: { ui: Extract<CallUi, { mode: "error" }> }) {
  return (
    <Card>
      <div className="flex h-full gap-3 px-3.5 pt-3.5 pb-3">
        <span className="flex h-9 w-9 shrink-0 items-center justify-center rounded-lg border border-border text-danger">
          <AlertCircle className="h-4 w-4" />
        </span>
        <div className="flex min-w-0 flex-1 flex-col">
          <div className="flex items-start gap-2">
            <div className="min-w-0 flex-1">
              <div className="text-[13px] font-semibold leading-5">
                {ui.app ? `Couldn't record ${ui.app.short_name}` : "Recording problem"}
              </div>
              <div className="mt-0.5 line-clamp-2 text-[12px] leading-4 text-fg-muted">
                {ui.message}
              </div>
            </div>
            <CloseButton label="Close" onClick={() => void callsApi.close()} />
          </div>
          <div className="mt-auto flex items-center gap-1.5">
            {ui.permission ? (
              <button
                type="button"
                title={`Privacy & Security → ${PERMISSION_NAMES[ui.permission]}`}
                onClick={() => {
                  if (ui.permission) void callsApi.openSettings(ui.permission);
                  void callsApi.close();
                }}
                className="inline-flex h-7 items-center rounded-md bg-primary px-2.5 text-[12px] font-medium text-primary-fg hover:opacity-90"
              >
                Open Settings
              </button>
            ) : null}
            <button
              type="button"
              onClick={() => void callsApi.close()}
              className="inline-flex h-7 items-center rounded-md border border-border px-2.5 text-[12px] font-medium hover:bg-subtle"
            >
              Close
            </button>
          </div>
        </div>
      </div>
    </Card>
  );
}

export function CallWindow({ ui }: { ui: CallUi }) {
  switch (ui.mode) {
    case "prompt":
      return <Prompt key={ui.shown_at_ms} ui={ui} />;
    case "offer":
      return (
        <Pill>
          <AppIcon app={ui.app} size={20} />
          <div data-tauri-drag-region className="min-w-0 flex-1 truncate text-[12px] font-medium">
            {ui.app.short_name} {ui.app.call_noun}
          </div>
          <button
            type="button"
            onClick={() => void callsApi.respond("record")}
            className="inline-flex h-7 shrink-0 items-center gap-1.5 rounded-md bg-primary px-2.5 text-[12px] font-medium text-primary-fg hover:opacity-90"
          >
            <span className="h-2 w-2 rounded-full bg-record" />
            Record
          </button>
          <CloseButton label="Not now" onClick={() => void callsApi.respond("not_now")} />
        </Pill>
      );
    case "permissions":
      return <PermissionsCard ui={ui} />;
    case "starting":
      return (
        <Pill>
          <Spinner className="text-fg-muted" />
          <div className="flex-1 truncate text-[12px] font-medium">
            Starting to record {ui.app.short_name}…
          </div>
        </Pill>
      );
    case "recording":
      return <Recording ui={ui} />;
    case "saved":
      return (
        <Pill>
          <Check className="h-4 w-4 shrink-0 text-success" />
          <div className="min-w-0 flex-1 truncate text-[12px] font-medium">
            {ui.needs_key
              ? "Saved. Add a key to transcribe it."
              : "Saved. Offrecord is processing it."}
          </div>
          {ui.needs_key ? (
            <button
              type="button"
              onClick={() => {
                void callsApi.openApp("keys");
                void callsApi.close();
              }}
              className="inline-flex h-7 shrink-0 items-center rounded-md border border-border px-2 text-[12px] font-medium hover:bg-subtle"
            >
              Add key
            </button>
          ) : null}
          <CloseButton label="Close" onClick={() => void callsApi.close()} />
        </Pill>
      );
    case "error":
      return <ErrorCard ui={ui} />;
    default:
      return null;
  }
}
