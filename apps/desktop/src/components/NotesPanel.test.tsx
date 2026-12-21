// @vitest-environment happy-dom
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { useState } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { AppInfo, MeetingDetail, NotesVersion, Template } from "../lib/api";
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

const detail = (notes: NotesVersion[], over: Partial<MeetingDetail> = {}) =>
  ({
    meeting: { id: "m", stages: { transcribe: { status: "done" }, summarize: { status: "done" } } },
    transcript: { segments: [] },
    work: null,
    notes,
    ...over,
  }) as unknown as MeetingDetail;

beforeEach(() => {
  invoke.mockReset().mockResolvedValue(undefined);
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

function Page({ detail }: { detail: MeetingDetail }) {
  const [picked, setPicked] = useState<Picked | null>(null);
  return (
    <NotesPanel detail={detail} info={info} picked={picked} onPick={setPicked} onSeek={() => {}} />
  );
}
/** The panel as the page has it; returns a way to show it with other notes. */
function open(first: MeetingDetail) {
  const client = new QueryClient();
  const page = (now: MeetingDetail) => (
    <QueryClientProvider client={client}>
      <Page detail={now} />
    </QueryClientProvider>
  );
  const { rerender } = render(page(first));
  return (now: MeetingDetail) => rerender(page(now));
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

it("offers to write a kind that isn't there, and goes back to the one that is", async () => {
  open(detail([general(1, "What we decided")]));
  expect(screen.getByText("What we decided")).toBeTruthy();
  await choose(/^Key takeaways/);
  expect(screen.queryByText("What we decided")).toBeNull();
  expect(screen.getByText("Not written for this meeting yet")).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Regenerate" })).toBeNull();
  fireEvent.click(button("Write notes"));
  await settle();
  expect(sent("summarize")).toEqual([{ id: "m", from: { template: "key-takeaways" } }]);

  await choose(/^General notes/);
  expect(screen.getByText("What we decided")).toBeTruthy();
  fireEvent.click(button("Regenerate"));
  await settle();
  expect(sent("summarize").at(-1)).toEqual({ id: "m", from: { template: "general-notes" } });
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
  expect(sent("delete_notes")).toEqual([]);
  fireEvent.click(screen.getByText("Cancel"));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(screen.getByText("First try")).toBeTruthy();

  const confirm = async () => {
    fireEvent.click(button(/^Delete/));
    const dialog = await screen.findByRole("dialog");
    fireEvent.click([...dialog.querySelectorAll("button")].at(-1) as HTMLButtonElement);
    await settle();
    expect(screen.queryByRole("dialog")).toBeNull();
  };
  await confirm();
  expect(sent("delete_notes")).toEqual([{ id: "m", at: at(1) }]);
  show(detail(notes.slice(1)));
  expect(screen.getByText("Second try")).toBeTruthy();
  expect(screen.queryByText(/^Version/)).toBeNull();
  await confirm();
  expect(sent("delete_notes").at(-1)).toEqual({ id: "m", at: at(2) });
  show(detail([]));
  expect(screen.getByText("Not written for this meeting yet")).toBeTruthy();
});

it("writes by the user's own instructions, for once or as a template", async () => {
  invoke.mockImplementation(async (command) => (command === "save_template" ? "mine" : undefined));
  open(detail([general(1, "What we decided")]));
  await choose(/^Custom notes…/);
  const field = () => screen.getByLabelText("What to write") as HTMLTextAreaElement;
  expect(document.activeElement).toBe(field());
  expect(button("Write notes").disabled).toBe(true);
  fireEvent.change(field(), { target: { value: " Write an email. " } });
  // Closed by accident: it is still there.
  fireEvent.click(screen.getByText("Cancel"));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  await choose(/^Custom notes…/);
  expect(field().value).toBe(" Write an email. ");
  fireEvent.click(button("Write notes"));
  await settle();
  expect(sent("summarize")).toEqual([{ id: "m", from: { instructions: email } }]);
  expect(sent("save_template")).toEqual([]);

  await choose(/^Custom notes…/);
  expect(field().value).toBe("");
  fireEvent.change(field(), { target: { value: email } });
  fireEvent.click(screen.getByRole("checkbox"));
  expect(button("Write notes").disabled).toBe(true);
  fireEvent.change(screen.getByLabelText("Template name"), { target: { value: "Email" } });
  fireEvent.click(button("Write notes"));
  await settle();
  const saved = { id: "", name: "Email", description: "", prompt: email };
  expect(sent("save_template")).toEqual([saved]);
  expect(sent("summarize").at(-1)).toEqual({ id: "m", from: { template: "mine" } });
});

it("shows what custom notes were asked for, to change it or to keep it", async () => {
  open(detail([general(1, "What we decided", true), custom]));
  expect(screen.getByText("Dear Anna,")).toBeTruthy();
  expect(screen.getByText(email)).toBeTruthy();
  fireEvent.click(button("Change"));
  const field = (await screen.findByLabelText("What to write")) as HTMLTextAreaElement;
  expect(field.value).toBe(email);
  fireEvent.change(field, { target: { value: "Write a short email." } });
  fireEvent.click(button("Write notes"));
  await settle();
  const from = { instructions: "Write a short email." };
  expect(sent("summarize")).toEqual([{ id: "m", from }]);

  fireEvent.click(button("Save as a template"));
  fireEvent.change(await screen.findByLabelText("Template name"), { target: { value: "Email" } });
  fireEvent.click(button("Save"));
  await settle();
  expect(sent("save_instructions")).toEqual([{ id: "m", instructions: email, name: "Email" }]);
});

it("keeps the notes on the screen while others are written", async () => {
  const from = { template: "key-takeaways" };
  open(detail([general(1, "What we decided")], { work: { kind: "writing_notes", from } }));
  expect(screen.getByText("What we decided")).toBeTruthy();
  expect(screen.getByText("Writing “Key takeaways”…")).toBeTruthy();
  expect(button("Regenerate").disabled).toBe(true);
  await choose(/^Key takeaways/);
  expect(screen.getByText("Writing notes…")).toBeTruthy();
  expect(screen.queryByText("Not written for this meeting yet")).toBeNull();
});
