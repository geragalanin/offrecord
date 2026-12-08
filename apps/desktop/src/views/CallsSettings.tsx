import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Globe, Phone, Square } from "lucide-react";
import { useState } from "react";
import { PermissionChecklist, useCallsStatus } from "../components/PermissionChecklist";
import { Button, Field, Notice, Segmented, Switch } from "../components/ui";
import { errorText } from "../lib/api";
import {
  type CallAppStatus,
  type CallsPatch,
  type CallsStatus,
  callsApi,
  type RecordingMode,
} from "../lib/calls";

const KEY = ["calls"] as const;

/** Call services the extension records in Chrome (apps/extension/lib/platforms). */
const WEB_SERVICES = [
  { id: "google-meet", name: "Google Meet" },
  { id: "microsoft-teams", name: "Microsoft Teams" },
];
/** Any other tab the extension records. */
const OTHER_TABS = { id: "browser-tab", name: "Other Chrome tabs" };

const MODES: { value: RecordingMode; label: string }[] = [
  { value: "video", label: "Video + audio" },
  { value: "audio", label: "Audio only" },
];

interface Service {
  id: string;
  name: string;
  /** Where Offrecord records it. */
  where: string;
  icon: string | null;
  web: boolean;
}

/** Every service once: Chrome-only ones, the call apps (Teams also in Chrome), other tabs. */
function services(apps: CallAppStatus[]): Service[] {
  const out: Service[] = WEB_SERVICES.filter((w) => !apps.some((a) => a.id === w.id)).map((w) => ({
    ...w,
    where: "In Chrome",
    icon: null,
    web: true,
  }));
  for (const a of apps) {
    const inChrome = WEB_SERVICES.some((w) => w.id === a.id);
    out.push({
      id: a.id,
      name: a.name,
      where: inChrome ? "App and Chrome" : "App",
      icon: a.icon,
      web: false,
    });
  }
  out.push({ ...OTHER_TABS, where: "In Chrome", icon: null, web: true });
  return out;
}

function ServiceIcon({ icon, web = false }: { icon: string | null; web?: boolean }) {
  if (icon) return <img src={icon} alt="" width={28} height={28} draggable={false} />;
  const Icon = web ? Globe : Phone;
  return (
    <span className="flex h-7 w-7 shrink-0 items-center justify-center rounded-md border border-border text-fg-subtle">
      <Icon className="h-3.5 w-3.5" />
    </span>
  );
}

/** Video + audio or audio only, per service. */
function Modes({
  status,
  onChange,
}: {
  status: CallsStatus;
  onChange: (id: string, mode: RecordingMode) => void;
}) {
  return (
    <>
      <h2 className="mt-8 mb-1 text-[13px] font-semibold">Video or audio</h2>
      <p className="text-[12px] text-fg-muted">
        Choose for each service. You can still change it for one call when you start recording.
      </p>
      <div className="mt-1">
        {services(status.apps).map((s) => (
          <div
            key={s.id}
            className="flex items-center gap-3 border-b border-border py-2.5 last:border-b-0"
          >
            <ServiceIcon icon={s.icon} web={s.web} />
            <div className="min-w-0 flex-1">
              <div className="truncate text-[13px] font-medium">{s.name}</div>
              <div className="text-[12px] text-fg-muted">{s.where}</div>
            </div>
            <Segmented
              value={status.modes[s.id] ?? "video"}
              onChange={(mode) => onChange(s.id, mode)}
              options={MODES}
            />
          </div>
        ))}
      </div>
      <p className="mt-2 text-[12px] text-fg-muted">
        Video of a desktop app shows only its call window, never the rest of your screen. It needs
        Screen Recording and takes about 0.5 GB per hour.
      </p>
    </>
  );
}

/** The permissions calls need, with what to do for each (also used in onboarding). */
export function CallPermissions({ restartable = true }: { restartable?: boolean }) {
  const { status, refresh } = useCallsStatus();
  if (!status) return null;
  return <PermissionChecklist status={status} refresh={refresh} restartable={restartable} />;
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
      <ServiceIcon icon={app.icon} />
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
  const setMode = (id: string, mode: RecordingMode) => {
    // Show the choice at once; the next status read confirms it.
    client.setQueryData<CallsStatus>(KEY, (s) => s && { ...s, modes: { ...s.modes, [id]: mode } });
    patch({ mode: [id, mode] });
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

            <Modes status={status} onChange={setMode} />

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
