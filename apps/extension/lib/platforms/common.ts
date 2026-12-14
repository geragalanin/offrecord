/** Helpers shared by the call page readers. */

/** "(You)" and its translations, as call apps append it to the user's own name. */
export const SELF_LABEL = /[(（](you|вы|ви|du|tú|vous|você|voi|ty|ich|yo|moi|eu|io|あなた)[)）]/i;

/**
 * Placeholders call apps show instead of a name. Using one as a speaker name
 * would be a confident wrong answer, so these are dropped.
 */
const PLACEHOLDER_NAMES = new Set([
  "unknown",
  "unknown user",
  "guest",
  "participant",
  "anonymous",
  "неизвестный пользователь",
  "гость",
  "участник",
  "unbekannter benutzer",
  "gast",
  "invité",
  "invitado",
  "convidado",
  "ospite",
]);

/** Machine identifiers (`video-stream-2`, `videoTile`, `12345`) are not names. */
const MACHINE_TOKEN = /^(?:[a-z0-9]+(?:[-_][a-z0-9]+)+|[a-z][a-z0-9]*(?:[A-Z][a-z0-9]*)+|\d+)$/;
const CLOCK = /^\d{1,2}:\d{2}/;

/** Whether a text can be somebody's name. */
function isName(name: string): boolean {
  if (name.length < 2 || name.length > 80) return false;
  if (!/\p{L}/u.test(name)) return false;
  if (MACHINE_TOKEN.test(name) || CLOCK.test(name)) return false;
  return !PLACEHOLDER_NAMES.has(name.toLowerCase());
}

/** The text as a name, with nothing cut off, or `null` if it does not look like one. */
export function plainName(raw: string | null | undefined): string | null {
  const name = (raw ?? "").replace(/\s+/g, " ").trim();
  return isName(name) ? name : null;
}

/** Cleans a display name of "(You)" and returns it, or `null` if it does not look like one. */
export function displayName(raw: string | null | undefined): string | null {
  return plainName(raw?.replace(SELF_LABEL, ""));
}

export function hostMatches(url: string | undefined, hosts: readonly string[]): boolean {
  if (!url) return false;
  try {
    const { protocol, hostname } = new URL(url);
    return protocol === "https:" && hosts.includes(hostname);
  } catch {
    return false;
  }
}
