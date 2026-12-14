import { describe, expect, it } from "vitest";
import type { NamesReview } from "./api";
import {
  asRead,
  choiceOf,
  type Decisions,
  endsAs,
  fateOf,
  keep,
  left,
  match,
  type Present,
  restName,
  reviewSummary,
  stillFits,
  upToDate,
} from "./review";

// s2 is Anna, s5 is Anna too except for some lines, which are Boris's, s7 is
// Boris, and nobody could tell s6.
const review: NamesReview = {
  info: { provider: "anthropic", model: "m", at: "2026-01-01T00:00:00Z" },
  frames_read: 20,
  changes: [
    { kind: "rename", speaker: "s2", name: "Anna", frames: [] },
    { kind: "rename", speaker: "s5-2", name: "Boris", frames: [] },
    { kind: "merge", from: "s5", into: "s2", frames: [] },
    { kind: "merge", from: "s7", into: "s5-2", frames: [] },
  ],
  splits: [{ from: "s5", id: "s5-2", lines: [1000] }],
  unclear: [{ speaker: "s6", why: "short", frames: [] }],
};
const ids = ["s1", "s2", "s5", "s5-2", "s6", "s7"];
const now: Present = { shown: ids, mine: ["s1"], named: [], merges: [] };
const choice = (d: Decisions) => choiceOf(review, d, ids).choice;
const typed = (d: Decisions, id: string, name: string): Decisions => ({
  ...d,
  names: { ...d.names, [id]: name },
});

describe("a review of names from the video", () => {
  it("starts with everything it suggests", () => {
    expect(choiceOf(review, asRead, ids)).toEqual({
      changes: 4,
      choice: {
        splits: ["s5-2"],
        merges: { s5: "s2", s7: "s5-2" },
        names: { s2: "Anna", "s5-2": "Boris" },
      },
    });
    expect(left(review, asRead, ids)).toEqual(["s1", "s2", "s5-2", "s6"]);
    expect(upToDate(review, now)).toEqual(review);
  });

  it("leaves a part with its voice when the user turns it down", () => {
    const d = keep(review, asRead, "s5-2", false);
    expect(fateOf(review, d, "s5-2")).toEqual({ kind: "back", to: "s5" });
    expect(endsAs(review, d, "s5-2")).toBe("s2");
    // Whoever was to join it has the name read there.
    expect(choice(d)).toEqual({
      splits: [],
      merges: { s5: "s2" },
      names: { s2: "Anna", s7: "Boris" },
    });
    expect(left(review, d, ids)).toEqual(["s1", "s2", "s6", "s7"]);
  });

  it("takes the user's word for a speaker the video doesn't settle", () => {
    const same = match(review, asRead, "s6", "s5");
    // Whoever has those lines in the end.
    expect(choice(same).merges.s6).toBe("s2");
    // There is nobody to match once that part stays with its voice.
    const part = match(review, asRead, "s6", "s5-2");
    expect(choice(part).merges.s6).toBe("s5-2");
    expect(choice(keep(review, part, "s5-2", false)).merges.s6).toBeUndefined();
    // A name of their own counts once it is typed.
    const own = match(review, asRead, "s6", "");
    expect(choiceOf(review, own, ids).changes).toBe(4);
    expect(choice(typed(own, "s6", " Clara ")).names.s6).toBe("Clara");
    expect(match(review, own, "s6", undefined)).toEqual({ ...asRead, names: { s6: "" } });
  });

  it("puts the user's match before the suggested one", () => {
    const d = match(review, keep(review, asRead, "s5", false), "s5", "s1");
    expect(choice(d).merges.s5).toBe("s1");
    // Until the box is ticked again.
    expect(choice(keep(review, d, "s5", true)).merges.s5).toBe("s2");
  });

  it("never goes round in circles", () => {
    // s5 stays apart, and s2 is the same person as s5; then s5 is s2 again.
    const d = match(review, keep(review, asRead, "s5", false), "s2", "s5");
    expect(left(review, d, ids)).toEqual(["s1", "s5", "s5-2", "s6"]);
    const again = keep(review, d, "s5", true);
    expect(again.picks).toEqual({});
    expect(left(review, again, ids)).toEqual(["s1", "s2", "s5-2", "s6"]);
    // The part is Clara, s2 is the same person, and then it stays with s5.
    let part = typed(
      match(review, keep(review, asRead, "s5-2", false), "s5-2", ""),
      "s5-2",
      "Clara",
    );
    part = match(review, part, "s2", "s5-2");
    part = match(review, part, "s5-2", undefined);
    for (const id of left(review, part, ids)) {
      expect(["same", "back"], id).not.toContain(fateOf(review, part, id).kind);
    }
  });

  it("keeps a name the user typed while it waited", () => {
    const named = { ...now, named: ["s2"] };
    expect(choice(stillFits(review, asRead, named)).names.s2).toBeUndefined();
    // Ticked all the same.
    const ticked = keep(review, asRead, "s2", true);
    expect(choice(stillFits(review, ticked, named)).names.s2).toBe("Anna");
  });

  it("sends a match to whoever has the lines by now", () => {
    const d = match(review, asRead, "s6", "s2");
    const picks = (into: string) =>
      stillFits(review, d, { ...now, merges: [{ from: "s2", into }] }).picks;
    expect(picks("s1")).toEqual({ s6: "s1" });
    expect(picks("s6")).toEqual({});
    expect(stillFits(review, d, { ...now, shown: ["s1", "s6"] }).picks).toEqual({});
  });

  it("follows what the user merged while it waited", () => {
    const without = (...gone: string[]) => ids.filter((id) => !gone.includes(id));
    // s2 is s6 by now, and so are its name and whoever was to join it.
    const merged = upToDate(review, {
      ...now,
      shown: without("s2"),
      merges: [{ from: "s2", into: "s6" }],
    });
    expect(choiceOf(merged, asRead, without("s2")).choice).toMatchObject({
      merges: { s5: "s6", s7: "s5-2" },
      names: { s6: "Anna", "s5-2": "Boris" },
    });
    // The user's own speaker takes no name from the video.
    const mine = upToDate(review, {
      ...now,
      shown: without("s2"),
      merges: [{ from: "s2", into: "s1" }],
    });
    expect(mine.changes.some((c) => c.kind === "rename" && c.speaker === "s1")).toBe(false);
    // s5 was merged whole, so there is no part any more: s7 is Boris.
    const whole = upToDate(review, {
      ...now,
      shown: without("s5", "s5-2"),
      merges: [{ from: "s5", into: "s2" }],
    });
    expect(choiceOf(whole, asRead, without("s5", "s5-2")).choice).toEqual({
      splits: [],
      merges: {},
      names: { s2: "Anna", s7: "Boris" },
    });
  });

  it("takes a name read for a whole voice from what is left of it", () => {
    const rest: NamesReview = {
      ...review,
      splits: [{ from: "s5", id: "s5-2", lines: [1000], rest: "Speaker 4" }],
    };
    expect(restName(rest, asRead, "s5")).toBe("Speaker 4");
    expect(restName(rest, keep(rest, asRead, "s5-2", false), "s5")).toBeUndefined();
    expect(restName(rest, asRead, "s2")).toBeUndefined();
    // But not the name the user typed since.
    const typed = upToDate(rest, { ...now, named: ["s5"] });
    expect(restName(typed, asRead, "s5")).toBeUndefined();
  });

  it("says what it suggests", () => {
    expect(reviewSummary(review)).toBe("2 names, 2 merges and 1 split");
    const one = { ...review, changes: review.changes.slice(0, 1), splits: undefined };
    expect(reviewSummary(one)).toBe("1 name");
  });
});
