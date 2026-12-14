import type { NameChange, NamesChoice, NamesReview } from "./api";

/** The speaker a change is about. */
const speakerOf = (c: NameChange) => (c.kind === "merge" ? c.from : c.speaker);

/** The change a review suggests for a speaker. */
export const changeFor = (review: NamesReview, id: string) =>
  review.changes.find((c) => speakerOf(c) === id);

/** The name read for a speaker. */
const readFor = (review: NamesReview, id: string) => {
  const change = changeFor(review, id);
  return change?.kind === "rename" ? change.name : undefined;
};

/** The speakers of a meeting as they are now, parts of split voices included. */
export interface Present {
  /** Speakers with lines. */
  shown: string[];
  /** The user, and speakers the user named. */
  mine: string[];
  named: string[];
  merges: { from: string; into: string }[];
}

/** Whoever has a speaker's lines after the meeting's merges. */
function holder(now: Present, id: string): string {
  let at = id;
  for (let i = 0; i <= now.merges.length; i++) {
    const merge = now.merges.find((m) => m.from === at);
    if (!merge) break;
    at = merge.into;
  }
  return at;
}

/**
 * A review as it fits the meeting now: the user may have merged, separated or
 * renamed speakers while it waited. What was read for a speaker who was merged
 * since goes to whoever has the lines.
 */
export function upToDate(review: NamesReview, now: Present): NamesReview {
  const changes: NameChange[] = [];
  /** Who takes the place of somebody others were to join. */
  const heirs = new Map<string, string>();
  const moved = (c: NameChange) => holder(now, speakerOf(c)) !== speakerOf(c);
  for (const c of [...review.changes.filter((c) => !moved(c)), ...review.changes.filter(moved)]) {
    const id = holder(now, speakerOf(c));
    if (!now.shown.includes(id) || changes.some((x) => speakerOf(x) === id)) continue;
    if (now.mine.includes(id) || (moved(c) && now.named.includes(id))) continue;
    if (c.kind === "me") {
      if (!now.mine.length) changes.push({ ...c, speaker: id });
      continue;
    }
    if (c.kind === "rename") {
      changes.push({ ...c, speaker: id });
      continue;
    }
    const into = holder(now, c.into);
    if (into === id) continue;
    if (now.shown.includes(into)) {
      changes.push({ ...c, from: id, into });
      continue;
    }
    // Whoever it was to join is gone, and the name read there is its own.
    const heir = heirs.get(c.into);
    const name = readFor(review, c.into);
    if (heir) changes.push({ ...c, from: id, into: heir });
    else if (name) {
      heirs.set(c.into, id);
      changes.push({ kind: "rename", speaker: id, name, frames: c.frames });
    }
  }
  const splits = review.splits
    ?.filter((s) => now.shown.includes(s.id))
    // A voice keeps the name the user gave it.
    .map((s) => (now.named.includes(s.from) ? { ...s, rest: undefined } : s));
  return { ...review, changes, splits };
}

/** What the user decided about a review so far. */
export interface Decisions {
  /** Speakers whose suggested change is turned down. */
  off: Record<string, boolean>;
  /** Names as typed, by speaker. */
  names: Record<string, string>;
  /** Speakers the user recognized: who they are the same person as, or "" for a name of their own. */
  picks: Record<string, string>;
}

/** A new review starts with every change kept and the names as read. */
export const asRead: Decisions = { off: {}, names: {}, picks: {} };

/** What becomes of a speaker once the decisions apply. */
export type Fate =
  | { kind: "stays" }
  | { kind: "me" }
  | { kind: "named"; name: string }
  /** The lines go to another speaker. */
  | { kind: "same"; as: string }
  /** A part of a voice that is not split off after all. */
  | { kind: "back"; to: string };

/** Whether the change suggested for a speaker is kept. */
export const isKept = (review: NamesReview, d: Decisions, id: string) =>
  !!changeFor(review, id) && !d.off[id] && d.picks[id] === undefined;

export function fateOf(review: NamesReview, d: Decisions, id: string, asked: string[] = []): Fate {
  // A part that stays with its voice is nobody to be the same person as.
  const isSomebody = (other: string) =>
    asked.includes(other) || fateOf(review, d, other, [...asked, id]).kind !== "back";
  const typed = d.names[id]?.trim();
  const pick = d.picks[id];
  if (pick && isSomebody(pick)) return { kind: "same", as: pick };
  if (pick === "" && typed) return { kind: "named", name: typed };
  const change = changeFor(review, id);
  if (change && isKept(review, d, id)) {
    if (change.kind === "me") return { kind: "me" };
    if (change.kind === "rename") return { kind: "named", name: typed || change.name };
    if (isSomebody(change.into)) return { kind: "same", as: change.into };
    // The name read for that part is this speaker's all the same, and that of
    // others who were to join it.
    const heir = review.changes.find(
      (c) => c.kind === "merge" && c.into === change.into && isKept(review, d, c.from),
    );
    if (heir?.kind === "merge" && heir.from !== id) return { kind: "same", as: heir.from };
    const name = typed || readFor(review, change.into);
    if (name) return { kind: "named", name };
  }
  const part = review.splits?.find((s) => s.id === id);
  return part ? { kind: "back", to: part.from } : { kind: "stays" };
}

/** Whoever a speaker's lines go to next, if anybody. */
const next = (review: NamesReview, d: Decisions, id: string): string | undefined => {
  const fate = fateOf(review, d, id);
  return fate.kind === "same" ? fate.as : fate.kind === "back" ? fate.to : undefined;
};

/** Whoever has a speaker's lines in the end. */
export function endsAs(review: NamesReview, d: Decisions, id: string): string {
  const seen = new Set<string>();
  let at = id;
  for (;;) {
    seen.add(at);
    const to = next(review, d, at);
    if (to === undefined || seen.has(to)) return at;
    at = to;
  }
}

/** What a voice is called once lines are split off it, if not as before. */
export const restName = (review: NamesReview, d: Decisions, id: string): string | undefined =>
  review.splits?.find((s) => s.from === id && fateOf(review, d, s.id).kind !== "back")?.rest;

/** Speakers that are left, of those shown. */
export const left = (review: NamesReview, d: Decisions, ids: string[]) =>
  ids.filter((id) => endsAs(review, d, id) === id);

/** The decisions without matches by hand that go round in a circle. */
function straight(review: NamesReview, d: Decisions): Decisions {
  const goesRound = (from: string) => {
    const seen = new Set<string>();
    let at: string | undefined = from;
    while (at !== undefined && !seen.has(at)) {
      seen.add(at);
      at = next(review, d, at);
    }
    return at !== undefined;
  };
  const picks = Object.entries(d.picks).filter(([from, as]) => !as || !goesRound(from));
  return { ...d, picks: Object.fromEntries(picks) };
}

/**
 * The decisions as they fit the meeting now. A match goes to whoever has the
 * lines, and speakers the user named while the review waited keep that name,
 * unless they tick the change all the same.
 */
export function stillFits(review: NamesReview, d: Decisions, now: Present): Decisions {
  const picks = Object.entries(d.picks).flatMap(([from, as]) => {
    const other = as && holder(now, as);
    return other === from || (other && !now.shown.includes(other)) ? [] : [[from, other]];
  });
  return straight(review, {
    ...d,
    off: { ...Object.fromEntries(now.named.map((id) => [id, true])), ...d.off },
    picks: Object.fromEntries(picks),
  });
}

/** Keeps or turns down a suggested change. A match made by hand gives way. */
export function keep(review: NamesReview, d: Decisions, id: string, on: boolean): Decisions {
  const { [id]: _, ...picks } = d.picks;
  return straight(review, { ...d, off: { ...d.off, [id]: !on }, picks });
}

/** Says who a speaker is: another one's id, "" for a name of their own, or nobody. */
export function match(
  review: NamesReview,
  d: Decisions,
  id: string,
  as: string | undefined,
): Decisions {
  const { [id]: _, ...picks } = d.picks;
  if (as === undefined) return straight(review, { ...d, picks });
  const names = as ? d.names : { ...d.names, [id]: "" };
  return straight(review, { ...d, names, picks: { ...picks, [id]: as } });
}

/** What to send, for the speakers shown: how many changes, and which. */
export function choiceOf(
  review: NamesReview,
  d: Decisions,
  ids: string[],
): { changes: number; choice: NamesChoice } {
  const choice: NamesChoice = { splits: [], merges: {}, names: {} };
  let changes = 0;
  for (const id of ids) {
    const fate = fateOf(review, d, id);
    if (fate.kind === "stays" || fate.kind === "back") continue;
    changes += 1;
    if (review.splits?.some((s) => s.id === id)) choice.splits.push(id);
    if (fate.kind === "me") choice.me = id;
    else if (fate.kind === "named") choice.names[id] = fate.name;
    else choice.merges[id] = endsAs(review, d, id);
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
