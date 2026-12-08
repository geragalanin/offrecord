import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Check, ExternalLink, Phone, Square } from "lucide-react";
import { useState } from "react";
import { Badge, Button, Field, Notice, Switch } from "../components/ui";
import { errorText } from "../lib/api";
import {
  type CallAppStatus,
  type CallsPatch,
  callsApi,
  type Permission,
  type PermissionKind,
} from "../lib/calls";

const KEY = ["calls"] as const;

const PERMISSIONS: { kind: PermissionKind; label: string; hint: string }[] = [
  {
    kind: "system_audio",
    label: "System Audio Recording",
    hint: "Needed. Lets Offrecord hear the call app, so everyone else is in the recording.",
  },
  {
    kind: "microphone",
    label: "Microphone",
    hint: "Your own voice, on a separate track.",
  },
  {
    kind: "screen_recording",
    label: "Screen Recording",
    hint: "For video of the call window only. macOS applies it after Offrecord restarts.",
  },
];

function StatusBadge({ status }: { status: Permission }) {
  if (status === "granted") {
    return (
      <Badge className="text-success">
        <Check className="h-3 w-3" /> Allowed
      </Badge>
    );
  }
  const text = {
    denied: "Not allowed",
    not_determined: "Not allowed yet",
    unknown: "Asked when first needed",
    unsupported: "Not available",
  }[status];
  return <Badge className={status === "denied" ? "text-danger" : undefined}>{text}</Badge>;
}

function PermissionRow({
  kind,
  label,
  hint,
  status,
  restartable,
  onChanged,
}: {
  kind: PermissionKind;
  label: string;
  hint: string;
  status: Permission;
  restartable: boolean;
  onChanged: () => void;
}) {
  const [busy, setBusy] = useState(false);
  const [asked, setAsked] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // macOS shows its dialog only once; after that (or if the user said no)
  // only System Settings can change it, so the button goes there instead.
  // Screen Recording cannot tell "not asked yet" from "not allowed".
  const canAsk = status === "not_determined" && !asked;
  const screen = kind === "screen_recording";
  const showRestart = screen && restartable && asked && status !== "granted";
  const ask = async () => {
    setBusy(true);
    setAsked(true);
    await callsApi.requestPermission(kind).catch(() => undefined);
    setBusy(false);
    onChanged();
  };
  const openSettings = () => {
    setAsked(true);
    void callsApi.openSettings(kind);
  };
  return (
    <div className="border-b border-border py-4 last:border-b-0">
      <div className="flex items-start justify-between gap-6">
        <div className="min-w-0">
          <div className="text-[13px] font-medium">{label}</div>
          <div className="mt-0.5 text-[12px] text-fg-muted">{hint}</div>
        </div>
        <div className="flex shrink-0 items-center gap-2">
          <StatusBadge status={status} />
          {status === "granted" || status === "unsupported" ? null : canAsk ? (
            <Button size="sm" variant="primary" loading={busy} onClick={() => void ask()}>
              Allow…
            </Button>
          ) : (
            <Button size="sm" onClick={openSettings}>
              Open System Settings <ExternalLink className="h-3 w-3" />
            </Button>
          )}
        </div>
      </div>
      {showRestart ? (
        <div className="mt-3 flex items-center gap-3 rounded-lg border border-border bg-subtle px-3 py-2 text-[12px] text-fg-muted">
          <span className="flex-1">
            Turned Offrecord on under Screen Recording? Restart Offrecord to start recording video.
          </span>
          <Button
            size="sm"
            onClick={() => {
              setError(null);
              callsApi.restart().catch((e) => setError(errorText(e)));
            }}
          >
            Restart Offrecord
          </Button>
        </div>
      ) : null}
      {error ? (
        <Notice tone="danger" className="mt-2">
          {error}
        </Notice>
      ) : null}
    </div>
  );
}

/** The permissions calls need, with what to do for each. */
export function CallPermissions({ restartable = true }: { restartable?: boolean }) {
  const client = useQueryClient();
  const { data: status } = useQuery({
    queryKey: KEY,
    queryFn: callsApi.status,
    refetchInterval: 3_000,
  });
  if (!status) return null;
  const refresh = () => void client.invalidateQueries({ queryKey: KEY });
  const missingAudio = status.permissions.system_audio === "denied";
  return (
    <div>
      {missingAudio ? (
        <Notice className="mb-2">
          Without System Audio Recording, recordings have only your microphone. Open System Settings
          and turn on Offrecord under System Audio Recording Only.
        </Notice>
      ) : null}
      {PERMISSIONS.map((p) => (
        <PermissionRow
          key={p.kind}
          {...p}
          status={status.permissions[p.kind]}
          restartable={restartable}
          onChanged={refresh}
        />
      ))}
    </div>
  );
}

function AppRow({
  app,
  active,
  recording,
  recordable,
  disabled,
  onToggle,
  onRecord,
}: {
  app: CallAppStatus;
  active: boolean;
  recording: boolean;
  recordable: boolean;
  disabled: boolean;
  onToggle: (ask: boolean) => void;
  onRecord: () => void;
}) {
  const state = recording
    ? "Recording now"
    : active
      ? "In a call now"
      : app.installed
        ? null
        : "Not installed";
  return (
    <div className="flex items-center gap-3 border-b border-border py-3 last:border-b-0">
      {app.icon ? (
        <img src={app.icon} alt="" width={28} height={28} draggable={false} />
      ) : (
        <span className="flex h-7 w-7 items-center justify-center rounded-md border border-border text-fg-subtle">
          <Phone className="h-3.5 w-3.5" />
        </span>
      )}
      <div className="min-w-0 flex-1">
        <div className="text-[13px] font-medium">{app.name}</div>
        {state ? (
          <div className={recording ? "text-[12px] text-record" : "text-[12px] text-fg-muted"}>
            {state}
          </div>
        ) : null}
      </div>
      {recording ? (
        <Button size="sm" onClick={() => void callsApi.stop()}>
          <Square className="h-3 w-3 fill-current" /> Stop
        </Button>
      ) : recordable ? (
        <Button size="sm" onClick={onRecord}>
          <span className="h-2 w-2 rounded-full bg-record" /> Record
        </Button>
      ) : null}
      <Switch
        checked={app.ask}
        disabled={disabled}
        label={`Offer to record ${app.name} calls`}
        onChange={onToggle}
      />
    </div>
  );
}

/** Settings → Calls: detection, apps, permissions. */
export function CallsSettings() {
  const client = useQueryClient();
  const { data: status, error: loadError } = useQuery({
    queryKey: KEY,
    queryFn: callsApi.status,
    // Permissions change in System Settings and calls come and go.
    refetchInterval: 3_000,
  });
  const [error, setError] = useState<string | null>(null);
  const refresh = () => void client.invalidateQueries({ queryKey: KEY });
  const patch = (p: CallsPatch) => {
    setError(null);
    callsApi
      .update(p)
      .then(refresh)
      .catch((e) => setError(errorText(e)));
  };

  return (
    <div className="max-w-2xl">
      <h1 className="text-xl font-semibold tracking-tight">Calls</h1>
      <p className="mt-1 text-[13px] text-fg-muted">
        While Offrecord runs, even from the menu bar, it notices when a call starts in a desktop app
        and offers to record it. Calls in the browser are recorded by the Chrome extension.
      </p>
      <div className="mt-6">
        {loadError ? <Notice tone="danger">{errorText(loadError)}</Notice> : null}
        {status?.unsupported ? <Notice className="mb-4">{status.unsupported}</Notice> : null}
        {error ? (
          <Notice tone="danger" className="mb-4">
            {error}
          </Notice>
        ) : null}
        {status ? (
          <>
            <Field
              label="Offer to record calls"
              hint="A small window in the top-right corner asks when a call starts. Recording stops when the call ends."
            >
              <Switch
                checked={status.detect}
                label="Offer to record calls"
                onChange={(detect) => patch({ detect })}
              />
            </Field>
            <Field
              label="Shrink the prompt after 20 seconds"
              hint="Off: the prompt stays until you answer it or the call ends. On: an unanswered prompt shrinks to a small Record button."
            >
              <Switch
                checked={status.shrink_prompt}
                label="Shrink the prompt after 20 seconds"
                onChange={(shrink_prompt) => patch({ shrink_prompt })}
              />
            </Field>
            <Field
              label="Record my microphone"
              hint="Your microphone is recorded for the whole call, even while you're muted in the call app: Offrecord can't see its mute button. Turn this off to record only the other participants."
            >
              <Switch
                checked={status.record_mic}
                label="Record my microphone"
                onChange={(record_mic) => patch({ record_mic })}
              />
            </Field>

            <Field
              label="Record video of the call window"
              hint="Only the call window, never the rest of your screen. Needs Screen Recording; about 0.5 GB per hour. Without it, calls are recorded as audio."
            >
              <Switch
                checked={status.record_video}
                label="Record video of the call window"
                onChange={(record_video) => patch({ record_video })}
              />
            </Field>

            <h2 className="mt-8 mb-1 text-[13px] font-semibold">Apps</h2>
            <div>
              {status.apps.map((app) => (
                <AppRow
                  key={app.id}
                  app={app}
                  active={status.active.includes(app.id)}
                  recording={status.recording === app.id}
                  recordable={status.recordable === app.id}
                  disabled={!status.detect}
                  onToggle={(ask) => patch({ app: [app.id, ask] })}
                  onRecord={() => {
                    setError(null);
                    callsApi
                      .record(app.id)
                      .then(refresh)
                      .catch((e) => setError(errorText(e)));
                  }}
                />
              ))}
            </div>

            <h2 className="mt-8 mb-1 text-[13px] font-semibold">Permissions</h2>
            <p className="text-[12px] text-fg-muted">
              macOS asks for each permission once. Allowing them here, before your next call, saves
              dialogs during the call. Changed your mind later? The buttons open the right page of
              System Settings.
            </p>
            <div className="mt-1">
              <CallPermissions />
            </div>
          </>
        ) : null}
      </div>
    </div>
  );
}
