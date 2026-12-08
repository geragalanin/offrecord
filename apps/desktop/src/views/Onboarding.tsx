import { useQueryClient } from "@tanstack/react-query";
import { open } from "@tauri-apps/plugin-dialog";
import { FolderOpen } from "lucide-react";
import { type ReactNode, useEffect, useState } from "react";
import {
  PermissionChecklist,
  requiredGranted,
  useCallsStatus,
} from "../components/PermissionChecklist";
import { Button, clsx, Notice } from "../components/ui";
import { type AppInfo, api, errorText } from "../lib/api";
import { keys } from "../lib/data";
import { ApiKeys, ExtensionGuide } from "./Settings";

type Step = "folder" | "keys" | "calls" | "extension";
const STEPS: Step[] = ["folder", "keys", "calls", "extension"];

function Shell({
  step,
  title,
  description,
  children,
  footer,
}: {
  step: Step;
  title: string;
  description: ReactNode;
  children: ReactNode;
  footer: ReactNode;
}) {
  return (
    <div className="flex h-full flex-col">
      <div className="drag-region h-12 shrink-0" />
      <div className="flex flex-1 items-start justify-center overflow-y-auto px-6 pb-10">
        <div className="w-full max-w-xl pt-8">
          <div className="mb-8 flex items-center gap-2">
            <span className="h-2.5 w-2.5 rounded-full bg-record" />
            <span className="text-[15px] font-semibold">Offrecord</span>
            <div className="flex-1" />
            <div className="flex gap-1.5">
              {STEPS.map((s) => (
                <span
                  key={s}
                  className={clsx(
                    "h-1.5 w-6 rounded-full",
                    STEPS.indexOf(s) <= STEPS.indexOf(step) ? "bg-primary" : "bg-muted",
                  )}
                />
              ))}
            </div>
          </div>
          <h1 className="text-2xl font-semibold tracking-tight">{title}</h1>
          <p className="mt-2 text-[14px] text-fg-muted">{description}</p>
          <div className="mt-6">{children}</div>
          <div className="mt-8 flex justify-end gap-2">{footer}</div>
        </div>
      </div>
    </div>
  );
}

/** Permissions for recording calls in desktop apps, asked ahead of the first call. */
function CallsStep({ onNext }: { onNext: () => void }) {
  const { status, refresh } = useCallsStatus();
  const ready = status ? requiredGranted(status) : false;
  // Not on this Mac (other platforms, older macOS): nothing to allow.
  const unsupported = Boolean(status?.unsupported);
  useEffect(() => {
    if (unsupported) onNext();
  }, [unsupported, onNext]);
  if (unsupported) return null;
  return (
    <Shell
      step="calls"
      title="Record calls from desktop apps"
      description="When a call starts in Microsoft Teams, Zoom, Webex or Slack, Offrecord offers to record it. Allow these now so macOS doesn't interrupt your first call. Each one is asked once."
      footer={
        <Button variant={ready ? "primary" : "secondary"} onClick={onNext}>
          {ready ? "Continue" : "Skip for now"}
        </Button>
      }
    >
      {status ? (
        <PermissionChecklist status={status} refresh={refresh} restartable={false} />
      ) : null}
      <p className="mt-3 text-[12px] text-fg-muted">
        Video needs a restart of Offrecord after you allow Screen Recording; it starts working the
        next time Offrecord opens. Everything here can be changed later in Settings → Calls.
      </p>
    </Shell>
  );
}

export function Onboarding({ info, onDone }: { info: AppInfo; onDone: () => void }) {
  const client = useQueryClient();
  const [step, setStep] = useState<Step>("folder");
  const [folder, setFolder] = useState(info.config.library_dir ?? info.suggested_library);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [atLogin, setAtLogin] = useState(true);

  const saveFolder = async () => {
    setBusy(true);
    setError(null);
    try {
      await api.setLibrary(folder, "use");
      await client.invalidateQueries({ queryKey: keys.app });
      setStep("keys");
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };

  if (step === "folder") {
    return (
      <Shell
        step={step}
        title="Where should recordings live?"
        description="Every meeting becomes a folder with the video, a transcript and notes as plain files. You can change this later in Settings."
        footer={
          <Button variant="primary" loading={busy} onClick={() => void saveFolder()}>
            Continue
          </Button>
        }
      >
        <div className="flex items-center gap-2 rounded-lg border border-border p-3">
          <FolderOpen className="h-4 w-4 shrink-0 text-fg-muted" />
          <span className="selectable min-w-0 flex-1 truncate text-[13px]">{folder}</span>
          <Button
            size="sm"
            onClick={async () => {
              const picked = await open({ directory: true, title: "Choose the library folder" });
              if (typeof picked === "string") setFolder(picked);
            }}
          >
            Choose…
          </Button>
        </div>
        {error ? (
          <Notice tone="danger" className="mt-3">
            {error}
          </Notice>
        ) : null}
      </Shell>
    );
  }

  if (step === "keys") {
    const anyStt = info.providers.some((p) => p.stt_models.length && p.has_key);
    return (
      <Shell
        step={step}
        title="Add your AI keys"
        description="Keys stay in your system keychain. One xAI or OpenAI key is enough for transcripts and notes; add more to choose the best provider for each and fall back when one fails."
        footer={
          <Button variant={anyStt ? "primary" : "secondary"} onClick={() => setStep("calls")}>
            {anyStt ? "Continue" : "Skip for now"}
          </Button>
        }
      >
        <ApiKeys info={info} />
      </Shell>
    );
  }

  if (step === "calls") {
    return <CallsStep onNext={() => setStep("extension")} />;
  }

  return (
    <Shell
      step={step}
      title="Install the Chrome extension"
      description="It records Google Meet calls without a bot and saves them here."
      footer={
        <>
          <label className="mr-auto flex items-center gap-2 text-[13px] text-fg-muted">
            <input
              type="checkbox"
              checked={atLogin}
              onChange={(e) => setAtLogin(e.target.checked)}
              className="accent-[var(--fg)]"
            />
            Open Offrecord at login (runs in the menu bar)
          </label>
          <Button
            variant="primary"
            onClick={async () => {
              await api.setLaunchAtLogin(atLogin).catch(() => {});
              onDone();
            }}
          >
            Open Offrecord
          </Button>
        </>
      }
    >
      <ExtensionGuide info={info} />
    </Shell>
  );
}
