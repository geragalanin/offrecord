import { invoke } from "@tauri-apps/api/core";
import type { Route } from "./route";

// Mirrors apps/desktop/src-tauri/src/calls.rs and crates/offrecord-capture.

export type Permission = "granted" | "denied" | "not_determined" | "unknown" | "unsupported";
/** Video and audio, or audio only. */
export type RecordingMode = "video" | "audio";
export type PermissionKind = "microphone" | "system_audio" | "screen_recording";

export interface CallAppView {
  id: string;
  name: string;
  short_name: string;
  call_noun: string;
  /** PNG data URL of the installed app's icon. */
  icon: string | null;
}

/** What the floating call window shows (`call-ui` event). */
export type CallUi =
  | { mode: "hidden" }
  | {
      mode: "prompt";
      app: CallAppView;
      shown_at_ms: number;
      /** When it shrinks to a pill; null = stays until answered. */
      expires_at_ms: number | null;
      record_mic: boolean;
      /** The app records video (Settings → Calls); the prompt can change it for this call. */
      video: boolean;
    }
  | { mode: "offer"; app: CallAppView }
  | { mode: "starting"; app: CallAppView }
  | {
      mode: "recording";
      app: CallAppView;
      started_at_ms: number;
      mic: string | null;
      mic_note: string | null;
      video: boolean;
      video_note: string | null;
      /** The controls are open (the user asked for them in the menu bar). */
      panel: boolean;
    }
  | {
      mode: "notice";
      app: CallAppView;
      title: string;
      message: string;
      permission: PermissionKind | null;
    }
  /** `id`: the recording, and the meeting it becomes. */
  | { mode: "saved"; app: CallAppView; id: string; needs_key: boolean }
  | {
      mode: "error";
      app: CallAppView | null;
      message: string;
      permission: PermissionKind | null;
    };

/** Loudness of the two recorded sides, sent every second while the controls are open. */
export interface CallLevels {
  mic: number;
  remote: number;
  seconds: number;
}

export interface CallAppStatus {
  id: string;
  name: string;
  short_name: string;
  ask: boolean;
  installed: boolean;
  icon: string | null;
}

export interface CallsStatus {
  unsupported: string | null;
  detect: boolean;
  record_mic: boolean;
  shrink_prompt: boolean;
  /** Video or audio only per service (call app ids, google-meet, browser-tab); missing = video. */
  modes: Record<string, RecordingMode>;
  /** Some desktop app records video, which needs Screen Recording. */
  records_video: boolean;
  apps: CallAppStatus[];
  permissions: Record<PermissionKind, Permission>;
  recording: string | null;
  /** App whose call is going on and can be recorded by hand. */
  recordable: string | null;
  /** Provider that will transcribe recordings; null = no API key yet. */
  transcription: string | null;
  active: string[];
}

export type CallsPatch = Partial<{
  detect: boolean;
  record_mic: boolean;
  shrink_prompt: boolean;
  /** [app id, ask] */
  app: [string, boolean];
  /** [service id, mode] */
  mode: [string, RecordingMode];
}>;

export const callsApi = {
  uiState: () => invoke<CallUi>("call_ui_state"),
  /** `video`: the choice for this call, when the prompt changed it. */
  respond: (answer: "record" | "not_now" | "dont_ask", video?: boolean) =>
    invoke<void>("call_respond", { answer, video: video ?? null }),
  record: (id: string) => invoke<void>("call_record", { id }),
  stop: () => invoke<void>("call_stop"),
  close: () => invoke<void>("call_close"),
  status: () => invoke<CallsStatus>("calls_status"),
  update: (patch: CallsPatch) => invoke<void>("calls_update", { patch }),
  requestPermission: (kind: PermissionKind) =>
    invoke<Permission>("calls_request_permission", { kind }),
  openSettings: (kind: PermissionKind) => invoke<void>("calls_open_settings", { kind }),
  restart: () => invoke<void>("calls_restart"),
  /** The first-launch setup was finished or put off (closes its window). */
  setupDone: () => invoke<void>("calls_setup_done"),
  /** Shows the main window at a recording or a Settings section. The "Saved"
   * message closes by itself then. */
  openApp: (page: Extract<Route, { view: "meeting" | "settings" }>) =>
    invoke<void>("calls_open_app", { page }),
};
