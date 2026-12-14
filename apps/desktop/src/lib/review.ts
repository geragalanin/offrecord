import type { NameChange, NamesChoice, NamesReview } from "./api";

/** The speaker a change is about. */
const speakerOf = (c: NameChange) => (c.kind === "merge" ? c.from : c.speaker);

/** The change a review suggests for a speaker. */
export const changeFor = (review: NamesReview, id: string) =>
  review.changes.find((c) => speakerOf(c) === id);

/** What the user decided about a review so far. */
export interface Decisions {
  /** Speakers whose suggested change is turned down. */
  off: Record<string, boolean>;
  /** Names as read or typed, by speaker. */
  names: Record<string, string>;
  /** Speakers the user recognized: who they are the same person as, or "" for a name of their own. */
  picks: Record<string, string>;
}

/** A new review starts with every change kept and the names as read. */
export const asRead = (review: NamesReview): Decisions => ({
  off: {},
  names: Object.fromEntries(
    review.changes.flatMap((c) => (c.kind === "rename" ? [[c.speaker, c.name]] : [])),
  ),
  picks: {},
});

/** What becomes of a speaker once the decisions apply. */
export type Fate =
  | { kind: "stays" }
  | { kind: "me" }
  | { kind: "named"; name: string }
  /** The lines go to another speaker. */
  | { kind: "same"; as: string }
  /** A part of a voice that is not split off after all. */
  | { kind: "back"; to: string };

export function fateOf(review: NamesReview, d: Decisions, id: string): Fate {
  const typed = d.names[id]?.trim();
  const pick = d.picks[id];
  if (pick) return { kind: "same", as: pick };
  if (pick === "" && typed) return { kind: "named", name: typed };
  const change = changeFor(review, id);
  if (change && pick === undefined && !d.off[id]) {
    if (change.kind === "merge") return { kind: "same", as: change.into };
    if (change.kind === "me") return { kind: "me" };
    return { kind: "named", name: typed || change.name };
  }
  const part = review.splits?.find((s) => s.id === id);
  return part ? { kind: "back", to: part.from } : { kind: "stays" };
}

/** Whoever has a speaker's lines in the end. */
export function endsAs(review: NamesReview, d: Decisions, id: string): string {
  const seen = new Set<string>();
  let at = id;
  while (!seen.has(at)) {
    seen.add(at);
    const fate = fateOf(review, d, at);
    if (fate.kind === "same") at = fate.as;
    else if (fate.kind === "back") at = fate.to;
    else break;
  }
  return at;
}

/** Speakers that are left, of those shown. */
export const left = (review: NamesReview, d: Decisions, ids: string[]) =>
  ids.filter((id) => endsAs(review, d, id) === id);

/** Keeps or turns down a suggested change. */
export function keep(review: NamesReview, d: Decisions, id: string, on: boolean): Decisions {
  // A match made by hand gives way. So does one with this speaker when the
  // speaker goes: two can't each be the other, and a part that stays with its
  // voice is nobody of its own.
  const goes = on || !!review.splits?.some((s) => s.id === id);
  const picks = Object.entries(d.picks).filter(([from, as]) => from !== id && !(goes && as === id));
  return { ...d, off: { ...d.off, [id]: !on }, picks: Object.fromEntries(picks) };
}

/** What to send, for the speakers shown: how many changes, and which. */
export function choiceOf(
  review: NamesReview,
  d: Decisions,
  ids: string[],
): { changes: number; choice: NamesChoice } {
  const choice: NamesChoice = { merges: [], names: {}, same: {}, me: false };
  let changes = 0;
  for (const id of ids) {
    const fate = fateOf(review, d, id);
    if (fate.kind === "stays" || fate.kind === "back") continue;
    changes += 1;
    if (fate.kind === "me") choice.me = true;
    else if (fate.kind === "named") choice.names[id] = fate.name;
    else if (d.picks[id]) choice.same[id] = endsAs(review, d, id);
    else choice.merges.push(id);
  }
  return { changes, choice };
}

/** "2 names, 3 merges and 1 split": what a review suggests. */
export function reviewSummary(review: NamesReview): string {
  const merges = review.changes.filter((c) => c.kind === "merge").length;
  const parts = [
    [review.changes.length - merges, "name"],
    [merges, "merge"],
    [review.splits?.length ?? 0, "split"],
  ] as const;
  const said = parts.filter(([n]) => n).map(([n, what]) => `${n} ${what}${n === 1 ? "" : "s"}`);
  const last = said.pop() ?? "nothing new";
  return said.length ? `${said.join(", ")} and ${last}` : last;
}
