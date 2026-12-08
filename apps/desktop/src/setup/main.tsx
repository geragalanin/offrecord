import "@fontsource-variable/inter";
import "../styles.css";
import React, { useEffect, useState } from "react";
import ReactDOM from "react-dom/client";
import { CallSetup } from "../components/CallSetup";
import {
  permissionOk,
  requiredGranted,
  requiredKinds,
  useCallsStatus,
} from "../components/PermissionChecklist";
import { Button } from "../components/ui";
import { api, type Theme } from "../lib/api";
import { callsApi } from "../lib/calls";
import { useTheme } from "../lib/theme";

/** First-launch window: permissions for recording desktop calls, once. */
function SetupApp() {
  const [theme, setTheme] = useState<Theme | undefined>(undefined);
  useTheme(theme);
  useEffect(() => {
    void api
      .appInfo()
      .then((i) => setTheme(i.config.theme))
      .catch(() => undefined);
  }, []);
  const { status, refresh } = useCallsStatus();
  const ready = status ? requiredGranted(status) : false;
  // Steps 1 (system audio) and 2 (microphone) are needed; the rest is optional.
  const missing = status
    ? requiredKinds(status)
        .filter((k) => !permissionOk(status.permissions[k]))
        .map((k) => (k === "system_audio" ? 1 : 2))
    : [];
  const missingHint = ready
    ? ""
    : missing.length > 1
      ? "Allow steps 1 and 2 to finish."
      : `Allow step ${missing[0] ?? 1} to finish.`;

  return (
    <div className="flex h-full flex-col">
      <div data-tauri-drag-region className="h-11 shrink-0" />
      <div className="min-h-0 flex-1 overflow-y-auto px-8 pb-6">
        <div className="mb-5 flex items-center gap-2">
          <span className="h-2.5 w-2.5 rounded-full bg-record" />
          <span className="text-[14px] font-semibold">Offrecord</span>
        </div>
        <h1 className="text-[22px] font-semibold tracking-tight">Get ready to record calls</h1>
        <p className="mt-2 text-[14px] text-fg-muted">
          Offrecord offers to record calls in Microsoft Teams, Zoom, Webex and Slack. macOS needs
          your OK for a few things first. It takes a minute, and only once, so your calls aren't
          interrupted later.
        </p>
        <div className="mt-6">
          {status ? <CallSetup status={status} refresh={refresh} /> : null}
        </div>
      </div>
      <div className="flex items-center gap-3 border-t border-border px-8 py-4">
        <button
          type="button"
          onClick={() => void callsApi.setupDone()}
          className="text-[13px] text-fg-muted hover:text-fg"
        >
          Set up later
        </button>
        <span className="flex-1 text-right text-[12px] text-fg-subtle">{missingHint}</span>
        <Button variant="primary" disabled={!ready} onClick={() => void callsApi.setupDone()}>
          Done
        </Button>
      </div>
    </div>
  );
}

const root = document.getElementById("root");
if (!root) throw new Error("Root element not found");

// In a plain browser during development, fake the backend so the window can be reviewed.
if (import.meta.env.DEV && !("__TAURI_INTERNALS__" in window)) {
  const mock = await import("../dev/mock");
  mock.install();
}

ReactDOM.createRoot(root).render(
  <React.StrictMode>
    <SetupApp />
  </React.StrictMode>,
);
