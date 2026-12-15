import type { Participant } from "@offrecord/protocol";
import type { CallParticipants, CallState } from "../messages";
import type { Box } from "../place";
import { plainName, SELF_LABEL } from "./common";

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
  /**
   * Tiles, and the rows of the People panel (on the page from the first time
   * it is opened, also while it is closed).
   */
  participant: "[data-participant-id]",
  /** Text that page translation must leave alone: names, and icons. */
  untranslated: ".notranslate",
  /** The faces on the People button, next to the number of participants. */
  faces: "[data-avatar-count]",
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

/** Controls that only the user's own tile has: framing and effects of the camera. */
const OWN_TILE_ICONS = ["frame_person", "visual_effects"];
/** Stands before the name on a shared screen's tile ("Anna Petrova (Presentation)"). */
const SHARED_SCREEN_ICON = "present_to_all";
/** Makes the stage fill the screen, or the user's minimized tile a tile again. */
const EXPAND_ICON = "open_in_full";
/**
 * Controls of a shared screen in front, which has no name. A person in front
 * has one, and a tile too small for a name has none of these controls.
 */
const SCREEN_IN_FRONT_ICONS = [EXPAND_ICON, "keep_off"];

interface PictureInPicture {
  documentPictureInPicture?: { window: Window | null };
}

/**
 * The page, and the picture-in-picture window if it is open: Meet moves all
 * the tiles there, for example while the user shares their screen.
 */
function callDocuments(doc: Document): Document[] {
  try {
    const view = doc.defaultView as (Window & PictureInPicture) | null;
    const pip = view?.documentPictureInPicture?.window?.document;
    return pip ? [doc, pip] : [doc];
  } catch {
    return [doc];
  }
}

/** The first text in an element that is neither an icon nor up for translation: a name. */
function untranslatedText(el: Element): string | null {
  for (const text of Array.from(el.querySelectorAll(MEET_SELECTORS.untranslated))) {
    if (text.matches(MEET_SELECTORS.icon) || text.querySelector(MEET_SELECTORS.icon)) continue;
    const label = text.textContent?.trim();
    if (label) return label;
  }
  return null;
}

/** "(You)" stands by itself next to the user's name in the People panel. */
function hasSelfLabel(el: Element): boolean {
  return Array.from(el.querySelectorAll("span")).some((span) => {
    const text = span.textContent?.trim();
    return !!text && text.replace(SELF_LABEL, "") === "";
  });
}

/** The name on the user's minimized tile: a bar on the stage with a button to expand it, and no id. */
function minimizedName(doc: Document): string | null {
  for (const button of Array.from(doc.querySelectorAll("main button"))) {
    if (!iconText(button).includes(EXPAND_ICON)) continue;
    let bar = button.closest(MEET_SELECTORS.participant) ? null : button.parentElement;
    while (bar && bar.localName !== "main" && !bar.querySelector(MEET_SELECTORS.participant)) {
      const name = untranslatedText(bar);
      if (name) return name;
      bar = bar.parentElement;
    }
  }
  return null;
}

/** How many Meet counts in the call: the user, everyone else and shared screens. */
function readCount(doc: Document): number | null {
  const button = doc.querySelector(MEET_SELECTORS.faces)?.closest("button, [role='button']");
  const number = Array.from(button?.querySelectorAll("*") ?? [])
    .filter((el) => el.childElementCount === 0)
    .map((el) => (el.textContent ?? "").trim())
    .find((text) => /^\d+$/.test(text));
  return number ? Number(number) : null;
}

/**
 * Everyone with a tile or a row in the People panel. Meet gives an id to
 * every device that joins, so the same person may be listed twice, and to
 * every shared screen, which is not a person.
 *
 * Layouts that show one person, and small windows, leave the others out of the
 * page, so the list may be incomplete: `others` is what Meet's own count says.
 */
export function readParticipants(doc: Document = document): CallParticipants {
  const pages = callDocuments(doc);
  const shown = new Map<string, { name: string | null; isSelf: boolean; isScreen: boolean }>();
  for (const el of pages.flatMap((page) =>
    Array.from(page.querySelectorAll(MEET_SELECTORS.participant)),
  )) {
    const id = el.getAttribute("data-participant-id");
    if (!id) continue;
    const icons = iconText(el);
    const has = (icon: string) => icons.includes(icon);
    // A row of the People panel has the name as its label.
    const label = untranslatedText(el) ?? el.getAttribute("aria-label");
    const seen = shown.get(id) ?? { name: null, isSelf: false, isScreen: false };
    seen.name ??= plainName(label);
    seen.isSelf ||= OWN_TILE_ICONS.some(has) || hasSelfLabel(el);
    seen.isScreen ||= has(SHARED_SCREEN_ICON) || (!label && SCREEN_IN_FRONT_ICONS.some(has));
    shown.set(id, seen);
  }

  const participants: Participant[] = [];
  let userShown = false;
  let screens = 0;
  for (const [id, { name, isSelf, isScreen }] of shown) {
    userShown ||= isSelf;
    if (isScreen) screens++;
    else participants.push({ id, name: name ?? "", is_self: isSelf });
  }
  if (!userShown) {
    const name = plainName(pages.map(minimizedName).find(Boolean));
    if (name) participants.push({ id: "minimized", name, is_self: true });
  }

  const count = readCount(doc);
  if (count === 1) return { participants, others: 0 };
  // Without a single tile the call is in a window this can't see, perhaps with
  // a shared screen among those counted.
  if (count === null || shown.size === 0) return { participants };
  return { participants, others: Math.max(count - 1 - screens, 0) };
}

/** The boxes of the buttons on screen. Hidden ones have no size. */
export function readControls(doc: Document = document): Box[] {
  return Array.from(doc.querySelectorAll("button, [role='button']"))
    .map((button) => button.getBoundingClientRect())
    .filter((box) => box.width > 0 && box.height > 0);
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
