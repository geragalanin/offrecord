// Mirrors `offrecord_core::tags`: the backend has the last word, this lets
// the UI show a tag as it will be saved and group spellings of one tag.

/** Longest tag, in characters. */
export const MAX_TAG_LENGTH = 40;

/** A tag as typed, cleaned up the way the backend saves it; "" when empty. */
export function normalizeTag(tag: string): string {
  // White_Space is the set Rust's `char::is_whitespace` and `trim` use; JS
  // `\s` and `trim()` also take U+FEFF and leave out U+0085.
  const joined = tag
    .split(/\p{White_Space}+/u)
    .map((w) => w.replace(/\p{Cc}/gu, ""))
    .filter(Boolean)
    .join(" ")
    .replace(/^#+/u, "")
    .replace(/^\p{White_Space}+|\p{White_Space}+$/gu, "");
  return Array.from(joined)
    .slice(0, MAX_TAG_LENGTH)
    .join("")
    .replace(/\p{White_Space}+$/u, "");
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
  /** Spellings meetings use for it: more than one only after hand edits. */
  spellings: number;
}

/**
 * Every tag of these meetings with its number of meetings, by name. A tag
 * spelled in several ways is named by the smallest spelling, as the index's
 * `min(tag)` names it, so the UI and the backend agree.
 */
export function tagCounts(meetings: { tags?: string[] }[]): TagCount[] {
  const byKey = new Map<string, { count: number; spellings: Set<string> }>();
  for (const m of meetings) {
    const seen = new Set<string>();
    for (const tag of m.tags ?? []) {
      const key = tagKey(tag);
      if (!key) continue;
      const entry = byKey.get(key) ?? { count: 0, spellings: new Set<string>() };
      byKey.set(key, entry);
      entry.spellings.add(normalizeTag(tag));
      if (seen.has(key)) continue;
      seen.add(key);
      entry.count += 1;
    }
  }
  return [...byKey.entries()]
    .sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))
    .map(([, v]) => ({
      name: [...v.spellings].sort()[0] as string,
      count: v.count,
      spellings: v.spellings.size,
    }));
}

/** A line in the list under the tag field. */
export type PickerRow =
  | { kind: "tag"; name: string; count: number; on: boolean }
  | { kind: "new"; name: string };

/**
 * The tags of the library that have the typed text, and a line that creates a
 * new one. What Enter takes comes first: the tag that was typed, else one the
 * meeting doesn't have yet that begins so, else the new one. It never takes
 * off a tag that only looks like what was typed.
 */
export function pickerRows(library: TagCount[], current: string[], query: string): PickerRow[] {
  const typed = normalizeTag(query);
  const key = tagKey(query);
  const rows: PickerRow[] = library
    .filter((t) => tagKey(t.name).includes(key))
    .map((t) => ({
      kind: "tag",
      name: t.name,
      count: t.count,
      on: current.some((c) => sameTag(c, t.name)),
    }));
  if (!typed) return rows;
  const isExact = (r: PickerRow) => tagKey(r.name) === key;
  const exact = rows.find(isExact);
  if (!exact) rows.push({ kind: "new", name: typed });
  const first =
    exact ??
    rows.find((r) => r.kind === "tag" && !r.on && tagKey(r.name).startsWith(key)) ??
    rows.at(-1);
  return first ? [first, ...rows.filter((r) => r !== first)] : rows;
}

/** A meeting's tags cleaned up, one per tag (`meeting.json` may be edited by hand). */
export function uniqueTags(tags: string[]): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  for (const tag of tags) {
    const name = normalizeTag(tag);
    const key = name.toLowerCase();
    if (!name || seen.has(key)) continue;
    seen.add(key);
    out.push(name);
  }
  return out;
}

export function hasTag(m: { tags?: string[] }, tag: string): boolean {
  const key = tagKey(tag);
  return (m.tags ?? []).some((t) => tagKey(t) === key);
}
