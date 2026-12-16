import type { HintEvent, Participant, RecordingMode, StopReason } from "@offrecord/protocol";

/** What the user picks before recording. */
export interface RecordOptions {
  mode: RecordingMode;
  mic: boolean;
  /** Transcription language code, or `null` for auto-detect. */
  language: string | null;
}

export const DEFAULT_OPTIONS: RecordOptions = { mode: "video", mic: true, language: null };

/** Web call apps with a page reader (see lib/platforms). */
export type PlatformId = "google-meet" | "microsoft-teams";

/** What the content script knows about the call page. */
export interface CallState {
  /** `browser-tab` for any other tab, which has no page reader. */
  platform: PlatformId | "browser-tab";
  inCall: boolean;
  /** `null` when the mute state cannot be read. */
  muted: boolean | null;
  title: string | null;
  code: string | null;
  url: string;
}

/** Who the call page shows at the moment. */
export interface CallParticipants {
  participants: Participant[];
  /** How many people it counts besides the user, listed or not; missing when it doesn't say. */
  others?: number;
}

/** "Last recording saved" is news for this long, about what processing a call takes. */
export const SAVED_NEWS_MS = 2 * 60_000;

export type RecorderStatus = "idle" | "starting" | "recording" | "stopping";

export interface RecorderState {
  status: RecorderStatus;
  /**
   * The tab being recorded. When idle, the one whose page tells how the last
   * recording ended; missing when the popup does.
   */
  tabId?: number;
  sessionId?: string;
  startedAt?: number;
  mode?: RecordingMode;
  micCaptured?: boolean;
  /** Last user-facing error, until somebody has seen it or the next start. */
  error?: string;
  /** Set when the last recording was handed to the app. */
  lastSavedAt?: number;
}

export interface StateReply {
  state: RecorderState;
  /** The caller's tab, when asked from a content script. */
  tabId?: number;
}

export interface HostStatus {
  ok: boolean;
  error?: string;
  libraryConfigured?: boolean;
  freeBytes?: number | null;
  hostVersion?: string;
  /** Video or audio only per service, from the app's Settings → Calls. */
  modes?: Record<string, RecordingMode>;
}

/**
 * The mode to preselect for a service (`google-meet`, `microsoft-teams`,
 * `browser-tab`): the app's choice in Settings → Calls, video when it has
 * none; the last mode used when the app is too old to say.
 */
export function defaultMode(
  host: HostStatus | null | undefined,
  service: string,
  last: RecordingMode,
): RecordingMode {
  if (!host?.ok || !host.modes) return last;
  return host.modes[service] ?? "video";
}

/** Requests handled by the background service worker. */
export type BackgroundRequest =
  | { type: "get-state" }
  | { type: "host-status" }
  /**
   * The popup names the tab and what the user picked. The button on a call page
   * has no picker and sends neither.
   */
  | { type: "start"; tabId?: number; options?: RecordOptions }
  | { type: "stop"; reason: StopReason }
  /** The user has seen the last error, so the popup doesn't bring it up again later. */
  | { type: "error-seen" }
  | { type: "call-state"; state: CallState }
  | { type: "hint"; event: HintEvent }
  | { type: "open-setup" };

/**
 * Chrome lets an extension record a tab only after the user clicks its icon or
 * presses its shortcut there. This is what the call page tells them to do.
 */
export interface StartHint {
  /** The way Chrome writes it ("⌥⇧R", "Alt+Shift+R"); `null` when there is none. */
  shortcut: string | null;
  /** The icon is in the toolbar, not only in the menu behind the puzzle icon. */
  pinned: boolean;
}

export type StartResult =
  | { ok: true }
  | { ok: false; code: "needs-invocation"; message: string; hint: StartHint }
  | { ok: false; code: "busy" | "tab-in-use" | "host" | "error"; message: string };

/** Commands from the background to the offscreen document. */
export type OffscreenCommand =
  | {
      target: "offscreen";
      type: "start";
      sessionId: string;
      streamId: string;
      options: RecordOptions;
      meeting: CallState | null;
      platform: string;
      hostName: string;
      client: string;
    }
  | { target: "offscreen"; type: "stop"; reason: StopReason }
  | { target: "offscreen"; type: "mute"; muted: boolean | null }
  | { target: "offscreen"; type: "hint"; event: HintEvent };

/** Events from the offscreen document to the background. */
export type OffscreenEvent =
  | {
      target: "background";
      type: "recording-started";
      sessionId: string;
      startedAt: number;
      micCaptured: boolean;
      mimeType: string;
    }
  | {
      target: "background";
      type: "recording-stopped";
      sessionId: string;
      reason: StopReason;
      saved: boolean;
      error?: string;
    }
  | { target: "background"; type: "recording-error"; message: string };

/** What a call page is told. */
export type PageMessage =
  /** From the background, which tells the popup too. */
  | { type: "state"; state: RecorderState }
  /** From the popup over the page. An answer means the page shows the recording itself. */
  | { type: "popup-opened" }
  /**
   * From the background. The page answers with what it knows about the call
   * (`CallState`); no answer means that the tab has left it.
   */
  | { type: "still-there" };
