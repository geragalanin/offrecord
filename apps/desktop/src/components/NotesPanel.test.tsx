// @vitest-environment happy-dom
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { useState } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { AppInfo, MeetingDetail, NotesFrom, NotesVersion, Template } from "../lib/api";
import type { Picked } from "../lib/notes";
import { NotesPanel } from "./NotesPanel";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ convertFileSrc: (path: string) => path, invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));

const by = { provider: "anthropic", model: "m" };
const at = (hour: number) => `2026-12-22T0${hour}:00:00Z`;
const general = (hour: number, markdown: string, main = false): NotesVersion => ({
  ...by,
  at: at(hour),
  template: "general-notes",
  markdown,
  main,
});
const email = "Write an email.";
const custom: NotesVersion = {
  ...by,
  at: at(3),
  instructions: email,
  markdown: "Dear Anna,",
  main: false,
};

const template = (id: string, name: string): Template => ({
  id,
  name,
  description: `About ${name}`,
  prompt: "…",
  builtin: true,
  customized: false,
});
const info = {
  config: { summary: { template: "general-notes" } },
  providers: [],
  llm_error: null,
  templates: [
    template("general-notes", "General notes"),
    template("key-takeaways", "Key takeaways"),
  ],
} as unknown as AppInfo;

/** The meeting: another one in every test, because its drafts stay. */
let id = "";
let tests = 0;
const detail = (notes: NotesVersion[], over: Partial<MeetingDetail> = {}, facts: object = {}) =>
  ({
    meeting: {
      id,
      stages: { transcribe: { status: "done" }, summarize: { status: "done" } },
      ...facts,
    },
    transcript: { segments: [] },
    work: null,
    notes,
    ...over,
  }) as unknown as MeetingDetail;
/** The meeting after its last notes failed, at that hour. */
const failed = (notes: NotesVersion[], from: NotesFrom, hour: number) => {
  const summarize = { status: "failed", error: "HTTP 402", updated_at: at(hour) };
  const stages = { transcribe: { status: "done" }, summarize, summarize_from: from };
  return detail(notes, {}, { stages });
};

beforeEach(() => {
  tests += 1;
  id = `m${tests}`;
  invoke.mockReset().mockResolvedValue(undefined);
  onSeek.mockReset();
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      unobserve() {}
      disconnect() {}
    },
  );
  Object.assign(Element.prototype, { scrollIntoView() {}, hasPointerCapture: () => false });
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

/** The page was opened at five. */
const since = Date.parse(at(5));
const onSeek = vi.fn();
function Page({ detail, info }: { detail: MeetingDetail; info: AppInfo }) {
  const [picked, setPicked] = useState<Picked | null>(null);
  const props = { detail, info, picked, since, onSeek };
  return <NotesPanel {...props} onPick={setPicked} />;
}
/** The panel as the page has it; returns a way to show it with other notes. */
function open(first: MeetingDetail, settings = info) {
  const client = new QueryClient();
  const page = (now: MeetingDetail, info: AppInfo) => (
    <QueryClientProvider client={client}>
      <Page detail={now} info={info} />
    </QueryClientProvider>
  );
  const { rerender } = render(page(first, settings));
  return (now: MeetingDetail, info = settings) => rerender(page(now, info));
}
const settle = () => act(() => new Promise((resolve) => setTimeout(resolve, 20)));
async function options() {
  fireEvent.keyDown(screen.getByLabelText("Kind of notes"), { key: "Enter" });
  return screen.findAllByRole("option");
}
async function choose(name: RegExp) {
  const option = (await options()).find((o) => name.test(o.textContent ?? ""));
  if (!option) throw new Error(`no ${name}`);
  fireEvent.keyDown(option, { key: "Enter" });
  await settle();
}
const sent = (command: string) =>
  invoke.mock.calls.filter(([c]) => c === command).map(([, args]) => args);
const button = (name: string | RegExp) => screen.getByRole("button", { name }) as HTMLButtonElement;
const words = () => screen.getByLabelText("What to write") as HTMLTextAreaElement;
const type = (field: HTMLElement, value: string) => fireEvent.change(field, { target: { value } });
const isClosed = () => waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());

it("offers to write a kind that isn't there, and goes back to the one that is", async () => {
  open(detail([general(1, "What we decided")]));
  expect(screen.getByText("What we decided")).toBeTruthy();
  await choose(/^Key takeaways/);
  expect(screen.queryByText("What we decided")).toBeNull();
  expect(screen.getByText("Not written for this meeting yet")).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Regenerate" })).toBeNull();
  fireEvent.click(button("Write notes"));
  await settle();
  expect(sent("summarize")).toEqual([{ id, from: { template: "key-takeaways" } }]);

  await choose(/^General notes/);
  expect(screen.getByText("What we decided")).toBeTruthy();
  fireEvent.click(button("Regenerate"));
  await settle();
  expect(sent("summarize").at(-1)).toEqual({ id, from: { template: "general-notes" } });
});

it("lists what there is of each kind", async () => {
  open(detail([general(1, "One"), general(2, "Two", true), custom]));
  const texts = (await options()).map((o) => o.textContent);
  expect(texts[0]).toMatch(/^General notes2 versions/);
  expect(texts[1]).toBe("Key takeawaysAbout Key takeaways");
  expect(texts[2]).toMatch(/^Custom notesWritten/);
  expect(texts[3]).toMatch(/^New custom notes…/);
});

it("goes through the versions, and shows a new one once it is written", async () => {
  const notes = [general(1, "First try"), general(2, "Second try", true)];
  const show = open(detail(notes));
  expect(screen.getByText("Version 2 of 2")).toBeTruthy();
  expect(button("Later version").disabled).toBe(true);
  fireEvent.click(button("Earlier version"));
  expect(screen.getByText("First try")).toBeTruthy();
  expect(screen.getByText("Version 1 of 2")).toBeTruthy();

  fireEvent.click(button("Regenerate"));
  await settle();
  show(detail([...notes, general(4, "Third try", true)]));
  expect(screen.getByText("Third try")).toBeTruthy();
  expect(screen.getByText("Version 3 of 3")).toBeTruthy();
});

it("deletes a version, also the only one, after asking", async () => {
  const notes = [general(1, "First try"), general(2, "Second try", true)];
  const show = open(detail(notes));
  fireEvent.click(button("Earlier version"));
  fireEvent.click(button(/^Delete/));
  expect(await screen.findByText("Delete version 1 of “General notes”?")).toBeTruthy();
  expect(screen.getByText(/deleted for good; the other version stays\.$/)).toBeTruthy();
  expect(sent("delete_notes")).toEqual([]);
  fireEvent.click(screen.getByText("Cancel"));
  await isClosed();
  expect(screen.getByText("First try")).toBeTruthy();

  const confirm = async () => {
    fireEvent.click(button(/^Delete/));
    const dialog = await screen.findByRole("dialog");
    fireEvent.click([...dialog.querySelectorAll("button")].at(-1) as HTMLButtonElement);
    await settle();
    expect(screen.queryByRole("dialog")).toBeNull();
  };
  await confirm();
  expect(sent("delete_notes")).toEqual([{ id, at: at(1) }]);
  show(detail(notes.slice(1)));
  expect(screen.getByText("Second try")).toBeTruthy();
  expect(screen.queryByText(/^Version/)).toBeNull();
  await confirm();
  expect(sent("delete_notes").at(-1)).toEqual({ id, at: at(2) });
  show(detail([]));
  expect(screen.getByText("Not written for this meeting yet")).toBeTruthy();
});

it("writes by the user's own instructions, for once or as a template", async () => {
  invoke.mockImplementation(async (command) => (command === "save_template" ? "mine" : undefined));
  const notes = [general(1, "What we decided")];
  const show = open(detail(notes));
  await choose(/^Custom notes…/);
  expect(document.activeElement).toBe(words());
  expect(button("Write notes").disabled).toBe(true);
  type(words(), ` ${email} `);
  fireEvent.click(button("Write notes"));
  await isClosed();
  expect(sent("summarize")).toEqual([{ id, from: { instructions: email } }]);
  expect(sent("save_template")).toEqual([]);
  show(detail([...notes, custom]));
  expect(screen.getByText("Dear Anna,")).toBeTruthy();

  await choose(/^New custom notes…/);
  expect(words().value).toBe("");
  type(words(), "Write a post.");
  fireEvent.click(screen.getByRole("checkbox"));
  expect(button("Write notes").disabled).toBe(true);
  type(screen.getByLabelText("Template name"), "Post");
  fireEvent.click(button("Write notes"));
  await isClosed();
  const saved = { id: "", name: "Post", description: "", prompt: "Write a post." };
  expect(sent("save_template")).toEqual([saved]);
  expect(sent("summarize").at(-1)).toEqual({ id, from: { template: "mine" } });
});

it("keeps what was typed when the dialog is closed by accident", async () => {
  open(detail([general(1, "What we decided")]));
  await choose(/^Custom notes…/);
  type(words(), "A long and careful text");
  fireEvent.keyDown(words(), { key: "Escape" });
  await isClosed();
  // The focus is where it was, not lost.
  expect(document.activeElement).toBe(screen.getByLabelText("Kind of notes"));
  await choose(/^Custom notes…/);
  expect(words().value).toBe("A long and careful text");
  expect(words().selectionStart).toBe("A long and careful text".length);
  fireEvent.click(screen.getByText("Cancel"));
  await isClosed();
  await choose(/^Custom notes…/);
  expect(words().value).toBe("");
});

it("makes one template, however many times writing from it is tried", async () => {
  let tries = 0;
  invoke.mockImplementation(async (command) => {
    if (command === "save_template") return "mine";
    tries += 1;
    if (tries === 1) throw "The library folder isn't there.";
  });
  open(detail([general(1, "What we decided")]));
  await choose(/^Custom notes…/);
  type(words(), email);
  fireEvent.click(screen.getByRole("checkbox"));
  type(screen.getByLabelText("Template name"), "Email");
  fireEvent.click(button("Write notes"));
  expect(await screen.findByText("The library folder isn't there.")).toBeTruthy();
  fireEvent.click(button("Write notes"));
  await isClosed();
  expect(sent("save_template").map((t) => t.id)).toEqual(["", "mine"]);
  expect(sent("summarize")).toHaveLength(2);
});

it("shows what custom notes were asked for, to change it or to keep it", async () => {
  invoke.mockImplementation(async (command) =>
    command === "save_instructions" ? "mine" : undefined,
  );
  const notes = [general(1, "What we decided", true), custom];
  const show = open(detail(notes));
  expect(screen.getByText("Dear Anna,")).toBeTruthy();
  expect(screen.getByText(email)).toBeTruthy();
  fireEvent.click(button("Change"));
  await screen.findByRole("dialog");
  expect(words().value).toBe(email);
  type(words(), "Write a short email.");
  fireEvent.click(button("Write notes"));
  await isClosed();
  const from = { instructions: "Write a short email." };
  expect(sent("summarize")).toEqual([{ id, from }]);

  fireEvent.click(button("Save as a template"));
  type(await screen.findByLabelText("Template name"), "Follow-up");
  fireEvent.click(button("Save"));
  await isClosed();
  expect(sent("save_instructions")).toEqual([{ id, instructions: email, name: "Follow-up" }]);
  // The notes are of that template now, and still on the screen.
  const { instructions: _, ...rest } = custom;
  const moved = { ...rest, template: "mine", template_name: "Follow-up" };
  const templates = [...info.templates, template("mine", "Follow-up")];
  show(detail([...notes.slice(0, 1), moved]), { ...info, templates });
  expect(screen.getByLabelText("Kind of notes").textContent).toBe("Follow-up");
  expect(screen.getByText("Dear Anna,")).toBeTruthy();
});

it("says that notes failed, and keeps the words they were asked for with", async () => {
  const notes = [general(1, "What we decided", true), custom];
  const from = { instructions: "Write a post." };
  open(failed(notes, from, 6));
  // The error is where its notes are, with their words and a way to try again.
  expect(screen.getByText("HTTP 402")).toBeTruthy();
  expect(screen.getByText("Write a post.")).toBeTruthy();
  expect(screen.getByText("Not written yet")).toBeTruthy();
  fireEvent.click(button("Try again"));
  await settle();
  expect(sent("summarize")).toEqual([{ id, from }]);
  // The earlier ones are a step away.
  fireEvent.click(button("Earlier version"));
  expect(screen.getByText("Dear Anna,")).toBeTruthy();
  expect(screen.getByText("Version 1 of 1")).toBeTruthy();

  await choose(/^General notes/);
  expect(screen.queryByText("HTTP 402")).toBeNull();
  expect(screen.getByText(/^“Custom notes” couldn't be written/)).toBeTruthy();
  const states = (await options()).map((o) => /Failed|Written/.exec(o.textContent ?? "")?.[0]);
  expect(states).toEqual(["Written", undefined, "Failed", undefined]);
});

it("says that others failed only while the page is open", async () => {
  const notes = [general(1, "What we decided", true)];
  const from = { template: "key-takeaways" };
  const show = open(failed(notes, from, 4));
  expect(screen.getByText("What we decided")).toBeTruthy();
  expect(screen.queryByText(/couldn't be written/)).toBeNull();
  show(failed(notes, from, 6));
  expect(screen.getByText("What we decided")).toBeTruthy();
  fireEvent.click(button("Show why"));
  expect(screen.getByText("HTTP 402")).toBeTruthy();
  expect(button("Try again")).toBeTruthy();
});

it("can't write notes again without their template", () => {
  const gone = { ...general(1, "Who buys what"), template: "sales", template_name: "Sales" };
  open(detail([gone]));
  expect(screen.getByLabelText("Kind of notes").textContent).toBe("Sales");
  expect(screen.getByText("Who buys what")).toBeTruthy();
  expect(screen.getByText("Its template isn't on this computer")).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Regenerate" })).toBeNull();
});

it("says in the dialog why nothing can be written", async () => {
  open(detail([general(1, "What we decided")]), { ...info, llm_error: "Add an API key." });
  await choose(/^Custom notes…/);
  type(words(), email);
  expect(screen.getByRole("dialog").textContent).toContain("Add an API key.");
  expect(button("Write notes").disabled).toBe(true);
});

it("offers to write notes again that are older than the transcript", async () => {
  const transcription = { ...by, at: at(4) };
  const notes = [general(1, "First try"), general(2, "Second try", true)];
  open(detail(notes, {}, { transcription }));
  expect(screen.getByText(/transcribed again after these notes/)).toBeTruthy();
  fireEvent.click(button("Write them again"));
  await settle();
  expect(sent("summarize")).toEqual([{ id, from: { template: "general-notes" } }]);
  // Earlier versions are older anyway.
  fireEvent.click(button("Earlier version"));
  expect(screen.queryByText(/transcribed again after these notes/)).toBeNull();
});

it("asks once for a double click", async () => {
  let done = () => {};
  invoke.mockImplementation(() => new Promise<void>((resolve) => (done = resolve)));
  open(detail([general(1, "What we decided")]));
  fireEvent.click(button("Regenerate"));
  fireEvent.click(button("Regenerate"));
  await settle();
  expect(sent("summarize")).toHaveLength(1);
  expect(button("Regenerate").disabled).toBe(true);
  done();
  await settle();
  expect(button("Regenerate").disabled).toBe(false);
});

it("doesn't replace what the user reads with notes that came from elsewhere", () => {
  const notes = [general(1, "What we decided", true)];
  const show = open(detail(notes));
  show(detail([...notes, custom]));
  expect(screen.getByText("What we decided")).toBeTruthy();
  // A newer version of the same is what they would look for.
  show(detail([...notes, custom, general(4, "Second try", true)]));
  expect(screen.getByText("Second try")).toBeTruthy();
});

it("plays a moment that the notes name, wherever it stands", () => {
  open(detail([general(1, "- **Budget [00:09]:** agreed [1:02:05]")]));
  fireEvent.click(button("00:09"));
  fireEvent.click(button("1:02:05"));
  expect(onSeek.mock.calls).toEqual([[9_000], [3_725_000]]);
});

it("keeps the notes on the screen while others are written", async () => {
  const notes = [general(1, "What we decided")];
  const from = { template: "key-takeaways" };
  const writing = detail(notes, { work: { kind: "writing_notes", from } });
  const show = open(detail(notes));
  show(writing);
  expect(screen.getByText("What we decided")).toBeTruthy();
  expect(screen.getByText("Writing “Key takeaways”…")).toBeTruthy();
  expect(button("Regenerate").disabled).toBe(true);
  await choose(/^Key takeaways/);
  expect(screen.getByText("Writing notes…")).toBeTruthy();
  expect(screen.queryByText("Not written for this meeting yet")).toBeNull();

  // Who comes back to the page meanwhile sees what they asked for.
  cleanup();
  open(writing);
  expect(screen.getByLabelText("Kind of notes").textContent).toBe("Key takeaways");
  expect(screen.getByText("Writing notes…")).toBeTruthy();
});
