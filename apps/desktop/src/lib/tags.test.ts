import { describe, expect, it } from "vitest";
import {
  hasTag,
  MAX_TAG_LENGTH,
  normalizeTag,
  pickerRows,
  sameTag,
  tagCounts,
  uniqueTags,
} from "./tags";

describe("normalizeTag", () => {
  it("cleans up a tag as the backend does", () => {
    expect(normalizeTag("  Sales  ")).toBe("Sales");
    expect(normalizeTag("#hiring")).toBe("hiring");
    expect(normalizeTag("Q4   planning\tand\nbudget")).toBe("Q4 planning and budget");
    expect(normalizeTag("  # ")).toBe("");
  });

  it("splits on the white space Rust splits on", () => {
    // U+0085 is white space to Rust and not to JS `\s`; U+FEFF the reverse.
    expect(normalizeTag("a\u0085b")).toBe("a b");
    expect(normalizeTag("Sales\uFEFF")).toBe("Sales\uFEFF");
  });

  it("cuts long tags by characters", () => {
    expect(Array.from(normalizeTag("я".repeat(60)))).toHaveLength(MAX_TAG_LENGTH);
    expect(normalizeTag(`${"a".repeat(MAX_TAG_LENGTH - 1)} b`)).toBe(
      "a".repeat(MAX_TAG_LENGTH - 1),
    );
  });
});

describe("tag identity", () => {
  it("ignores case in any script", () => {
    expect(sameTag("Продажи", "продажи")).toBe(true);
    expect(sameTag("Sales", " sales ")).toBe(true);
    expect(sameTag("Sales", "Hiring")).toBe(false);
    expect(hasTag({ tags: ["ACME"] }, "acme")).toBe(true);
    expect(hasTag({}, "acme")).toBe(false);
  });

  it("counts each tag once per meeting, by name", () => {
    expect(
      tagCounts([
        { tags: ["Продажи", "Acme"] },
        { tags: ["продажи", "Продажи", "beta"] },
        { tags: [] },
        {},
      ]),
    ).toEqual([
      { name: "Acme", count: 1, spellings: 1 },
      { name: "beta", count: 1, spellings: 1 },
      { name: "Продажи", count: 2, spellings: 2 },
    ]);
  });

  it("names a tag by its smallest spelling, as the index does", () => {
    expect(tagCounts([{ tags: ["sales"] }, { tags: ["Sales"] }])).toEqual([
      { name: "Sales", count: 2, spellings: 2 },
    ]);
  });

  it("cleans up a meeting's own list", () => {
    expect(uniqueTags(["продажи ", "Продажи", "", "Acme", "Acme"])).toEqual(["продажи", "Acme"]);
  });
});

describe("the list under the tag field", () => {
  const library = ["Hiring", "Presales", "Sales call"].map((name) => ({
    name,
    count: 1,
    spellings: 1,
  }));
  const first = (query: string, current: string[] = [], tags = library) => {
    const row = pickerRows(tags, current, query)[0];
    return row && [row.kind, row.name];
  };

  it("offers first what Enter should take", () => {
    // A new tag that others contain, one of them on the meeting.
    expect(first("Sales", ["Sales call"])).toEqual(["new", "Sales"]);
    expect(first("Sales")).toEqual(["tag", "Sales call"]);
    expect(first("sales", [], [...library, { name: "Sales", count: 2, spellings: 1 }])).toEqual([
      "tag",
      "Sales",
    ]);
    // The tag itself, to take it off.
    expect(first("hiring", ["Hiring"])).toEqual(["tag", "Hiring"]);
    expect(first("ales")).toEqual(["new", "ales"]);
  });

  it("shows every match once", () => {
    const rows = pickerRows(library, ["Sales call"], "sales");
    expect(rows.map((r) => r.name)).toEqual(["sales", "Presales", "Sales call"]);
    expect(pickerRows(library, [], " ").map((r) => r.name)).toEqual(library.map((t) => t.name));
  });
});
