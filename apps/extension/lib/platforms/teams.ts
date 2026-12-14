import type { Participant } from "@offrecord/protocol";
import type { CallParticipants, CallState } from "../messages";
import { displayName, SELF_LABEL } from "./common";

/**
 * Everything Offrecord reads from Microsoft Teams on the web (the "new
 * Teams" client at teams.microsoft.com, teams.live.com for personal accounts
 * and teams.cloud.microsoft).
 *
 * Like Meet, the markup is not a public API. Teams keys its controls with
 * stable ids and `data-tid` attributes, which are preferred here; labels are
 * a localized fallback. Every reader returns `null`/empty when unsure, and an
 * unknown mute state keeps the microphone out of the recording.
 */
export const TEAMS_SELECTORS = {
  /** "Leave"/"Hang up" in the call toolbar; present only while in a call. */
  hangUp: [
    "button#hangup-button",
    "button[data-tid='hangup-main-btn']",
    "button[data-tid='call-hangup']",
    "[data-tid='call-hangup'] button",
    "button[data-tid='hangup-button']",
  ].join(", "),
  /** The call toolbar microphone button (the pre-join switch is ignored). */
  mic: [
    "button#microphone-button",
    "button[data-tid='microphone-button']",
    "button[data-tid='toggle-mute']",
    "button#mic-button",
  ].join(", "),
  /** Video/audio tiles of participants on the stage. */
  tiles: "[data-stream-type][data-tid], [data-tid*='participant-tile'], [data-tid*='video-tile']",
  /** Name elements inside a tile. */
  tileName: "[data-tid*='display-name'], [data-tid*='participant-name']",
  /** Attributes that carry a stable participant id. */
  participantId: "[data-participant-id], [data-user-id], [data-object-id]",
} as const;

export const TEAMS_HOSTS = [
  "teams.microsoft.com",
  "teams.live.com",
  "teams.cloud.microsoft",
] as const;

/** Labels of the mic button while muted ("Unmute mic") and while live ("Mute mic"). */
const UNMUTE_LABEL =
  /^(unmute|включить (микрофон|звук)|увімкнути|stummschaltung aufheben|réactiver|activar (el )?(micr|sonido)|ativar (o )?(micr|som)|riattiva|wyłącz wyciszenie|dempen opheffen)/i;
const MUTE_LABEL =
  /^(mute|выключить (микрофон|звук)|вимкнути|stummschalten|désactiver|silenciar|desativar|disattiva|wycisz|dempen)/i;

/** Page titles that name a Teams section rather than a meeting. */
const GENERIC_TITLE =
  /^(microsoft teams|teams|chat|calendar|activity|calls?|meet|meeting|teams and channels|чат|календарь|звонки|собрание)$/i;

function attr(el: Element | null, name: string): string | null {
  return el?.getAttribute(name) ?? null;
}

/** The call is active when the hang-up button is on screen. */
export function readInCall(doc: Document = document): boolean {
  return doc.querySelector(TEAMS_SELECTORS.hangUp) !== null;
}

/** `true`/`false` from the call toolbar mic button, or `null` if unknown. */
export function readMicMuted(doc: Document = document): boolean | null {
  const button = doc.querySelector(TEAMS_SELECTORS.mic);
  if (!button) return null;
  // `data-state` is `mic` or `mic-off` in the new Teams client.
  const state = attr(button, "data-state")?.toLowerCase();
  if (state === "mic-off" || state === "mic_off" || state === "muted") return true;
  if (state === "mic" || state === "unmuted") return false;
  const label = (attr(button, "aria-label") ?? attr(button, "title") ?? "").trim();
  if (UNMUTE_LABEL.test(label)) return true;
  if (MUTE_LABEL.test(label)) return false;
  return null;
}

/**
 * The meeting name from the page title, e.g. "Weekly sync | Microsoft Teams"
 * or "(3) Chat | Weekly sync | Microsoft Teams".
 */
export function readTitle(doc: Document = document): string | null {
  const parts = doc.title
    .replace(/^\(\d+\)\s*/, "")
    .split("|")
    .map((p) => p.trim())
    .filter((p) => p && !GENERIC_TITLE.test(p));
  return parts[0] ?? null;
}

export function readParticipants(doc: Document = document): CallParticipants {
  const byId = new Map<string, Participant>();
  for (const tile of Array.from(doc.querySelectorAll(TEAMS_SELECTORS.tiles))) {
    const label = attr(tile, "aria-label")?.split(",")[0];
    const candidates = [
      tile.querySelector(TEAMS_SELECTORS.tileName)?.textContent,
      attr(tile, "data-tid"),
      label,
    ];
    const raw = candidates.find((c) => displayName(c)) ?? null;
    const name = displayName(raw);
    if (!raw || !name) continue;
    const idEl = tile.closest(TEAMS_SELECTORS.participantId);
    const id =
      attr(idEl, "data-participant-id") ??
      attr(idEl, "data-user-id") ??
      attr(idEl, "data-object-id") ??
      name;
    if (byId.has(id)) continue;
    byId.set(id, { id, name, is_self: SELF_LABEL.test(raw) });
  }
  return { participants: Array.from(byId.values()) };
}

export function readState(doc: Document = document, loc: Location = location): CallState {
  return {
    platform: "microsoft-teams",
    inCall: readInCall(doc),
    muted: readMicMuted(doc),
    title: readTitle(doc),
    code: null,
    url: `${loc.origin}${loc.pathname}`,
  };
}
