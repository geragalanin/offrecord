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
    hint: "Lets Offrecord hear the call app, so everyone else is in the recording.",
  },
  {
    kind: "microphone",
    label: "Microphone",
    hint: "Records your own voice on a separate track.",
  },
  {
    kind: "screen_recording",
    label: "Screen Recording",
    hint: "For video of the call window. After allowing it, video starts with the next call.",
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
    not_determined: "Not asked yet",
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
  onChanged,
}: {
  kind: PermissionKind;
  label: string;
  hint: string;
  status: Permission;
  onChanged: () => void;
}) {
  const [busy, setBusy] = useState(false);
  // macOS asks only once; after that only System Settings can change it.
  // Screen Recording cannot tell "not asked" from "denied", so it always
  // offers System Settings next to the request.
  const canAsk = status === "not_determined";
  return (
    <Field label={label} hint={hint}>
      <StatusBadge status={status} />
      {canAsk ? (
        <Button
          size="sm"
          loading={busy}
          onClick={async () => {
            setBusy(true);
            await callsApi.requestPermission(kind).catch(() => undefined);
            setBusy(false);
            onChanged();
          }}
        >
          Allow…
        </Button>
      ) : null}
      {status !== "granted" && status !== "unsupported" ? (
        <Button
          size="sm"
          variant={canAsk ? "ghost" : "secondary"}
          title="Open System Settings"
          onClick={() => void callsApi.openSettings(kind)}
        >
          {canAsk ? <ExternalLink className="h-3.5 w-3.5" /> : "Open System Settings"}
        </Button>
      ) : null}
    </Field>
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
              macOS asks for each permission once. To change an answer later, use System Settings →
              Privacy & Security.
            </p>
            <div className="mt-1">
              {PERMISSIONS.map((p) => (
                <PermissionRow
                  key={p.kind}
                  {...p}
                  status={status.permissions[p.kind]}
                  onChanged={refresh}
                />
              ))}
            </div>
          </>
        ) : null}
      </div>
    </div>
  );
}
