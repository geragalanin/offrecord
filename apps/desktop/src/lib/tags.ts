// Mirrors `offrecord_core::tags`: the backend has the last word, this lets
// the UI show a tag as it will be saved and group spellings of one tag.

/** Longest tag, in characters. */
export const MAX_TAG_LENGTH = 40;

/** A tag as typed, cleaned up the way the backend saves it; "" when empty. */
export function normalizeTag(tag: string): string {
  const joined = tag
    .split(/\s+/u)
    .map((w) => w.replace(/\p{Cc}/gu, ""))
    .filter(Boolean)
    .join(" ")
    .replace(/^#+/u, "")
    .trim();
  return Array.from(joined).slice(0, MAX_TAG_LENGTH).join("").trimEnd();
}

/** What two spellings of one tag have in common. */
export function tagKey(tag: string): string {
  return normalizeTag(tag).toLowerCase();
}

export function sameTag(a: string, b: string): boolean {
  return tagKey(a) === tagKey(b);
}

export interface TagCount {
  name: string;
  count: number;
}

/** Every tag of these meetings with its number of meetings, by name. */
export function tagCounts(meetings: { tags?: string[] }[]): TagCount[] {
  const byKey = new Map<string, TagCount>();
  for (const m of meetings) {
    const seen = new Set<string>();
    for (const tag of m.tags ?? []) {
      const key = tagKey(tag);
      if (!key || seen.has(key)) continue;
      seen.add(key);
      const entry = byKey.get(key);
      if (entry) entry.count += 1;
      else byKey.set(key, { name: normalizeTag(tag), count: 1 });
    }
  }
  return [...byKey.entries()].sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0)).map(([, v]) => v);
}

export function hasTag(m: { tags?: string[] }, tag: string): boolean {
  const key = tagKey(tag);
  return (m.tags ?? []).some((t) => tagKey(t) === key);
}
