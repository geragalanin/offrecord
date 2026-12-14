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
  reviewSummary,
} from "./review";

// s2 is Anna, s5 is Anna too except for some lines, which are Boris's, and
// nobody could tell s6.
const review: NamesReview = {
  info: { provider: "anthropic", model: "m", at: "2026-01-01T00:00:00Z" },
  frames_read: 20,
  changes: [
    { kind: "rename", speaker: "s2", name: "Anna", frames: [] },
    { kind: "merge", from: "s5", into: "s2", frames: [] },
    { kind: "rename", speaker: "s5-2", name: "Boris", frames: [] },
  ],
  splits: [{ from: "s5", id: "s5-2", lines: [1000] }],
  unclear: [{ speaker: "s6", why: "short", frames: [] }],
};
const ids = ["s1", "s2", "s5", "s5-2", "s6"];
const start = asRead(review);
const pick = (d: Decisions, id: string, as: string): Decisions => ({
  ...d,
  picks: { ...d.picks, [id]: as },
});

describe("a review of names from the video", () => {
  it("starts with everything it suggests", () => {
    expect(choiceOf(review, start, ids)).toEqual({
      changes: 3,
      choice: { merges: ["s5"], names: { s2: "Anna", "s5-2": "Boris" }, same: {}, me: false },
    });
    expect(left(review, start, ids)).toEqual(["s1", "s2", "s5-2", "s6"]);
  });

  it("leaves a part with its voice when the user turns it down", () => {
    const d = keep(review, start, "s5-2", false);
    expect(fateOf(review, d, "s5-2")).toEqual({ kind: "back", to: "s5" });
    // The voice itself is Anna's.
    expect(endsAs(review, d, "s5-2")).toBe("s2");
    expect(choiceOf(review, d, ids).choice.names).toEqual({ s2: "Anna" });
    expect(left(review, d, ids)).toEqual(["s1", "s2", "s6"]);
  });

  it("takes the user's word for a speaker the video doesn't settle", () => {
    const same = pick(start, "s6", "s5-2");
    expect(choiceOf(review, same, ids).choice.same).toEqual({ s6: "s5-2" });
    // There is nobody to match when that part stays with its voice.
    const back = keep(review, same, "s5-2", false);
    expect(choiceOf(review, back, ids).choice.same).toEqual({});
    // Whoever has the lines in the end.
    expect(choiceOf(review, pick(start, "s6", "s5"), ids).choice.same).toEqual({ s6: "s2" });
    // A name of their own counts once it is typed.
    const named = pick(start, "s6", "");
    expect(choiceOf(review, named, ids).changes).toBe(3);
    named.names.s6 = " Clara ";
    expect(choiceOf(review, named, ids)).toMatchObject({
      changes: 4,
      choice: { names: { s6: "Clara" } },
    });
  });

  it("puts the user's match before the suggested one", () => {
    const d = pick(keep(review, start, "s5", false), "s5", "s1");
    const { choice } = choiceOf(review, d, ids);
    expect(choice.merges).toEqual([]);
    expect(choice.same).toEqual({ s5: "s1" });
    // Until the box is ticked again.
    expect(choiceOf(review, keep(review, d, "s5", true), ids).choice.merges).toEqual(["s5"]);
  });

  it("never makes two speakers each other", () => {
    // s5 stays apart, and s2 is the same person as s5; then s5 is s2 again.
    const d = pick(keep(review, start, "s5", false), "s2", "s5");
    expect(left(review, d, ids)).toEqual(["s1", "s5", "s5-2", "s6"]);
    const again = keep(review, d, "s5", true);
    expect(again.picks).toEqual({});
    expect(left(review, again, ids)).toEqual(["s1", "s2", "s5-2", "s6"]);
  });

  it("says what it suggests", () => {
    expect(reviewSummary(review)).toBe("2 names, 1 merge and 1 split");
    const one = { ...review, changes: review.changes.slice(0, 1), splits: undefined };
    expect(reviewSummary(one)).toBe("1 name");
  });
});
