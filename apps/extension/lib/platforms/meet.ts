import type { Participant } from "@offrecord/protocol";
import type { CallState } from "../messages";
import { displayName, SELF_LABEL } from "./common";

/**
 * Everything Offrecord reads from the Google Meet page lives here.
 *
 * Meet's markup is not a public API and changes without notice, so every
 * reader is best-effort: it returns `null`/empty instead of throwing, and the
 * recording keeps working without it (an unknown mute state silences the
 * microphone; missing participants fall back to plain diarization).
 *
 * Icons in Meet are Material Symbols ligatures, so their text content
 * (`call_end`, `mic`, `mic_off`) is the same in every UI language.
 */
export const MEET_SELECTORS = {
  /** Material icon elements whose text is the icon name. */
  icon: "i, span.google-symbols, span.material-icons-extended, span.google-material-icons",
  /** Toggle buttons that expose their state. */
  toggles: "button[data-is-muted], div[role='button'][data-is-muted]",
  /** Participant tiles and list entries. */
  participant: "[data-participant-id]",
  /** Meeting title attribute rendered in the call info area, when present. */
  meetingTitle: "[data-meeting-title]",
} as const;

export const MEET_HOSTS = ["meet.google.com"] as const;

const MIC_LABEL = /micro|микрофон|mikrofon|micrófono|microfone/i;
const CAMERA_LABEL = /camera|cam|камер|kamera|cámara|câmera/i;
const CODE_RE = /^\/([a-z]{3}-[a-z]{4}-[a-z]{3})(?:$|[/?#])/;

function iconText(el: Element): string[] {
  return Array.from(el.querySelectorAll(MEET_SELECTORS.icon)).map((i) =>
    (i.textContent ?? "").trim(),
  );
}

/** The call is active when a "leave call" button is on screen. */
export function readInCall(doc: Document = document): boolean {
  for (const button of Array.from(doc.querySelectorAll("button"))) {
    if (iconText(button).includes("call_end")) return true;
  }
  return false;
}

/** `true`/`false` from Meet's microphone toggle, or `null` if it cannot be found. */
export function readMicMuted(doc: Document = document): boolean | null {
  const toggles = Array.from(doc.querySelectorAll(MEET_SELECTORS.toggles));
  for (const el of toggles) {
    const icons = iconText(el);
    const label = el.getAttribute("aria-label") ?? "";
    const isMic =
      icons.some((t) => t === "mic" || t === "mic_off" || t === "mic_none") ||
      (MIC_LABEL.test(label) && !CAMERA_LABEL.test(label));
    if (!isMic) continue;
    const value = el.getAttribute("data-is-muted");
    if (value === "true") return true;
    if (value === "false") return false;
  }
  return null;
}

export function readMeetingCode(loc: Location = location): string | null {
  return CODE_RE.exec(loc.pathname)?.[1] ?? null;
}

export function readTitle(doc: Document = document): string | null {
  const attr = doc.querySelector(MEET_SELECTORS.meetingTitle)?.getAttribute("data-meeting-title");
  if (attr?.trim()) return attr.trim();
  const title = doc.title.trim();
  return title || null;
}

export function readParticipants(doc: Document = document): Participant[] {
  const byId = new Map<string, Participant>();
  for (const el of Array.from(doc.querySelectorAll(MEET_SELECTORS.participant))) {
    const id = el.getAttribute("data-participant-id");
    if (!id || byId.has(id)) continue;
    const raw =
      el.getAttribute("data-self-name") ??
      el.querySelector("[data-self-name]")?.getAttribute("data-self-name") ??
      el.getAttribute("aria-label") ??
      "";
    const name = displayName(raw);
    if (!name) continue;
    byId.set(id, { id, name, is_self: SELF_LABEL.test(raw) });
  }
  return Array.from(byId.values());
}

export function readState(doc: Document = document, loc: Location = location): CallState {
  return {
    platform: "google-meet",
    inCall: readInCall(doc),
    muted: readMicMuted(doc),
    title: readTitle(doc),
    code: readMeetingCode(loc),
    url: `${loc.origin}${loc.pathname}`,
  };
}
