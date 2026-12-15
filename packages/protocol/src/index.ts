/**
 * Messages exchanged between the browser extension and `offrecord-host` over
 * Chrome native messaging. Mirrors `crates/offrecord-core/src/protocol.rs`.
 *
 * Every message that changes state on disk carries a `seq`. The host applies
 * `seq === last + 1`, re-acknowledges duplicates and rejects gaps. The
 * extension keeps each message until it is acknowledged and resends from
 * `next_seq` after reconnecting.
 */

export const PROTOCOL_VERSION = 1;

/** Native host name for release builds of the extension. */
export const HOST_NAME = "app.offrecord.host";
/** Native host name for development builds of the extension. */
export const HOST_NAME_DEV = "app.offrecord.host.dev";

export type RecordingMode = "video" | "audio";

export interface StartInfo {
  platform: string;
  meeting_url?: string | null;
  meeting_code?: string | null;
  title?: string | null;
  /** Wall clock (Unix ms) at which the recorder started. */
  started_at_ms: number;
  mode: RecordingMode;
  mime_type: string;
  /** Requested transcription language; `null` = auto-detect. */
  language?: string | null;
  /** The microphone is part of the recording (left channel). */
  mic_captured: boolean;
  client?: string | null;
}

export type SequencedMessage =
  | { type: "start"; seq: number; info: StartInfo }
  | { type: "chunk"; seq: number; segment: number; data: string }
  | { type: "timeline"; seq: number; event: TimelineEvent }
  | { type: "hint"; seq: number; event: HintEvent }
  | { type: "stop"; seq: number; ended_at_ms: number; reason: StopReason };

export type ClientMessage =
  | { type: "hello"; protocol: number; session_id: string }
  | { type: "status" }
  | SequencedMessage;

export type ErrorCode =
  | "protocol_mismatch"
  | "bad_request"
  | "no_session"
  | "sequence_gap"
  | "not_started"
  | "already_completed"
  | "already_saved"
  | "session_busy"
  | "io"
  | "low_disk_space";

export type HostMessage =
  | {
      type: "ready";
      protocol: number;
      session_id: string;
      next_seq: number;
      resumed: boolean;
      completed: boolean;
    }
  | { type: "ack"; seq: number }
  | {
      type: "status";
      protocol: number;
      host_version: string;
      library_configured: boolean;
      staging_free_bytes: number | null;
      library_free_bytes: number | null;
      /**
       * Video or audio only per service (Settings → Calls), keyed like
       * `StartInfo.platform`; services not listed record video. Missing
       * from apps older than per-service modes.
       */
      modes?: Record<string, RecordingMode>;
    }
  | { type: "error"; code: ErrorCode; message: string; seq?: number; fatal: boolean };

export type StopReason =
  | "user"
  | "call-ended"
  | "tab-closed"
  | "capture-ended"
  | "low-disk-space"
  | "error";

/** Lines of `timeline.jsonl`. `t` is wall-clock Unix ms. */
export type TimelineEvent =
  | {
      kind: "start";
      t: number;
      mime_type: string;
      mode: RecordingMode;
      mic: boolean;
      segment: number;
    }
  | { kind: "segment"; t: number; segment: number }
  | { kind: "mute"; t: number; muted: boolean | null }
  | { kind: "clock"; t: number; audio_time: number }
  | { kind: "stop"; t: number; reason: StopReason };

export interface Participant {
  id: string;
  /** Empty when the page gives none that can be used, like a phone number. */
  name: string;
  is_self: boolean;
}

/** Lines of `speaker-hints.jsonl`. `t` is wall-clock Unix ms. */
export type HintEvent =
  | {
      kind: "participants";
      t: number;
      participants: Participant[];
      /**
       * How many people are in the call besides the user, by the page's own
       * count: more than it lists when a layout hides somebody. Missing when
       * the page doesn't say.
       */
      others?: number;
    }
  | { kind: "speaking"; t: number; id: string; name: string; speaking: boolean };

/** Session ids double as directory names: lowercase ASCII, digits and dashes. */
export function isValidSessionId(id: string): boolean {
  return /^[a-z0-9-]{8,64}$/.test(id);
}
