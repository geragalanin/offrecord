import { describe, expect, it } from "vitest";
import type { MeetingWork, NotesFrom, NotesVersion, Stage, Template } from "./api";
import { firstWords, foundText, notesKinds, notesView, outdated, usualKind } from "./notes";

const at = (hour: number) => `2026-12-22T${String(hour).padStart(2, "0")}:00:00.123456789Z`;
const by = { provider: "anthropic", model: "m" };

const general = (hour: number, over: Partial<NotesVersion> = {}): NotesVersion => ({
  ...by,
  at: at(hour),
  template: "general-notes",
  template_name: "General notes",
  markdown: `# General at ${hour}`,
  main: false,
  ...over,
});
const sales = (hour: number, over: Partial<NotesVersion> = {}) =>
  general(hour, {
    template: "sales",
    template_name: "Sales call",
    markdown: `# Sales at ${hour}`,
    ...over,
  });
const custom = (hour: number, instructions: string): NotesVersion => ({
  ...by,
  at: at(hour),
  instructions,
  markdown: `# ${instructions}`,
  main: false,
});

const template = (id: string, name: string, over: Partial<Template> = {}): Template => ({
  id,
  name,
  description: `About ${name}`,
  prompt: "…",
  builtin: true,
  ...over,
});
const info = {
  templates: [
    template("general-notes", "General notes"),
    template("key-takeaways", "Key takeaways"),
    template("mine", "My own", { description: "", prompt: "Say who won.", builtin: false }),
  ],
  config: { summary: { template: "key-takeaways" } },
};

function detail(
  notes: NotesVersion[],
  over: { work?: MeetingWork; summarize?: Stage; from?: NotesFrom } = {},
) {
  const summarize = over.summarize ?? { status: "done" as const };
  return {
    notes,
    work: over.work ?? null,
    meeting: { stages: { summarize, summarize_from: over.from } },
  };
}
const names = (...args: Parameters<typeof notesKinds>) => notesKinds(...args).map((k) => k.name);

describe("the kinds of a meeting", () => {
  it("are the templates, then the others it has notes of", () => {
    const notes = [sales(1, { template_name: "Sales" }), custom(2, "An email"), sales(3)];
    const kinds = notesKinds(detail([general(0), ...notes, general(4)]), info.templates);
    expect(kinds.map((k) => [k.name, k.versions.length])).toEqual([
      ["General notes", 2],
      ["Key takeaways", 0],
      ["My own", 0],
      // Deleted since: called as it was last.
      ["Sales call", 2],
      ["Custom notes", 1],
    ]);
    expect(kinds.map((k) => !!k.template)).toEqual([true, true, true, false, false]);
    expect(kinds[2]?.about).toBe("Say who won.");
    expect(kinds[4]?.about).toBe("An email");
  });

  it("have custom notes from when they are asked for", () => {
    const from = { instructions: "An email" };
    const has = (d: ReturnType<typeof detail>) => names(d, info.templates).includes("Custom notes");
    expect(has(detail([general(0)]))).toBe(false);
    expect(has(detail([general(0)], { work: { kind: "writing_notes", from } }))).toBe(true);
    expect(has(detail([], { summarize: { status: "running" }, from }))).toBe(true);
    expect(has(detail([], { summarize: { status: "failed" }, from }))).toBe(true);
    // Written, and then deleted.
    expect(has(detail([general(0)], { from }))).toBe(false);
  });

  it("know the usual one, as the backend does", () => {
    const usual = (notes: NotesVersion[], over = info) => usualKind({ notes }, over);
    expect(usual([])).toBe("key-takeaways");
    expect(usual([general(0, { main: true })])).toBe("general-notes");
    // Written once for this meeting, or from a template that is gone.
    expect(usual([{ ...custom(0, "An email"), main: true }])).toBe("key-takeaways");
    expect(usual([sales(0, { main: true })])).toBe("key-takeaways");
    const settings = { ...info, config: { summary: { template: "sales" } } };
    expect(usual([], settings)).toBe("general-notes");
  });
});

describe("the notes on the screen", () => {
  const notes = [general(1), sales(2), general(3), custom(4, "An email about pricing")];
  const view = (...[d, picked, found]: [ReturnType<typeof detail>, unknown?, string?]) => {
    const v = notesView(d, info, (picked ?? null) as Parameters<typeof notesView>[2], found);
    return [v.shown.name, v.version?.at ?? null, v.index];
  };

  it("are the last ones written until the user picks others", () => {
    expect(view(detail(notes))).toEqual(["Custom notes", at(4), 0]);
    expect(view(detail(notes), { kind: "general-notes" })).toEqual(["General notes", at(3), 1]);
    expect(view(detail(notes), { kind: "sales" })).toEqual(["Sales call", at(2), 0]);
    expect(view(detail(notes), { kind: null })).toEqual(["Custom notes", at(4), 0]);
  });

  it("are none for a kind that isn't written", () => {
    expect(view(detail(notes), { kind: "key-takeaways" })).toEqual(["Key takeaways", null, -1]);
  });

  it("can be an earlier version, and are the newest once that is gone", () => {
    const picked = { kind: "general-notes", at: at(1) };
    expect(view(detail(notes), picked)).toEqual(["General notes", at(1), 0]);
    expect(view(detail(notes.slice(1)), picked)).toEqual(["General notes", at(3), 0]);
  });

  it("are others when the picked kind has gone with its last notes", () => {
    const left = notes.filter((v) => v.template === "general-notes");
    expect(view(detail(left), { kind: null })).toEqual(["General notes", at(3), 1]);
    expect(view(detail(left), { kind: "sales" })).toEqual(["General notes", at(3), 1]);
  });

  it("are the usual kind in a meeting without notes, or the one that is on its way", () => {
    expect(view(detail([]))).toEqual(["Key takeaways", null, -1]);
    const running = { summarize: { status: "running" as const }, from: { template: "mine" } };
    expect(view(detail([], running))).toEqual(["My own", null, -1]);
  });

  it("are the ones that a search found", () => {
    expect(view(detail(notes), null, "General at 3")).toEqual(["General notes", at(3), 1]);
    // Only the newest versions are searched, and a pick comes first.
    expect(view(detail(notes), null, "General at 1")).toEqual(["Custom notes", at(4), 0]);
    expect(view(detail(notes), { kind: "sales" }, "General at 3")[0]).toBe("Sales call");
  });
});

it("takes the line with the match out of what a search shows", () => {
  const snippet = "…end of these.\n\n- The \ue000budget\ue001 is approved…";
  expect(foundText(snippet)).toBe("- The budget is approved");
  expect(foundText("…of the \ue000budget\ue001.\n# Other notes…")).toBe("of the budget.");
  // Found in the title.
  expect(foundText("# Weekly sync…")).toBeUndefined();
});

it("shortens instructions at a word", () => {
  expect(firstWords(" Write\nan  email. ")).toBe("Write an email.");
  expect(firstWords("Write a short email to the client", 20)).toBe("Write a short email…");
  expect(firstWords("Donaudampfschifffahrtsgesellschaft", 10)).toBe("Donaudampf…");
});

describe("outdated", () => {
  const said = (over: Parameters<typeof outdated>[1]) => outdated(general(5), over);
  const video = { s1: { name: "Anna", named_by: "video" as const } };

  it("says that names or a transcript came later", () => {
    const names = { naming: { ...by, at: at(6) }, speakers: video };
    expect(said(names)).toMatch(/^Speaker names were read/);
    expect(said({ ...names, transcription: { ...by, at: at(7) } })).toMatch(/transcribed again/);
  });

  it("says nothing when nothing changed", () => {
    const before = { ...by, at: at(4) };
    expect(said({ transcription: before, naming: before, speakers: video })).toBeNull();
    // The video had no names to give.
    expect(said({ naming: { ...by, at: at(6) }, speakers: { s1: { name: "Anna" } } })).toBeNull();
  });
});
