// @vitest-environment happy-dom
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { AppInfo, MeetingDetail, NotesFrom, NotesVersion, Template } from "../lib/api";
import { keys } from "../lib/data";
import type { Router } from "../lib/route";
import { MeetingView } from "./Meeting";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ convertFileSrc: (path: string) => path, invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));
vi.mock("@tauri-apps/plugin-dialog", () => ({ save: vi.fn(), open: vi.fn() }));
vi.mock("../components/MediaPlayer", () => ({ MediaPlayer: () => null, useSpans: () => [] }));

const at = (hour: number) => `2026-12-22T0${hour}:00:00Z`;
const by = { provider: "anthropic", model: "m" };
const written = (hour: number, template: string, markdown: string, main = false): NotesVersion => ({
  ...by,
  at: at(hour),
  template,
  markdown,
  main,
});
const template = (id: string, name: string): Template => ({
  id,
  name,
  description: "",
  prompt: "…",
  builtin: true,
  customized: false,
});
const info = {
  config: { summary: { template: "general-notes" } },
  providers: [],
  llm_error: null,
  stt_chain: [],
  templates: [
    template("general-notes", "General notes"),
    template("key-takeaways", "Key takeaways"),
  ],
} as unknown as AppInfo;

const meeting = (notes: NotesVersion[], facts: object = {}, again?: NotesFrom) =>
  ({
    meeting: {
      id: "m",
      title: "Sync",
      source: "recorded",
      started_at: at(1),
      stages: Object.fromEntries(
        ["finalize", "transcribe", "speakers", "summarize"].map((s) => [s, { status: "done" }]),
      ),
      media: { kind: "video", file: "v.mp4" },
      ...facts,
    },
    dir: "",
    size: { total_bytes: 1, video_bytes: 0 },
    transcript: {
      segments: [{ speaker: "s1", start_ms: 0, end_ms: 9_000, text: "Hi" }],
    },
    notes,
    usual_notes: { template: "general-notes" },
    notes_again: again ?? { template: "general-notes" },
    work: null,
    labels_speakers: true,
  }) as unknown as MeetingDetail;

let answer: MeetingDetail;
beforeEach(() => {
  invoke.mockReset().mockImplementation(async (command: string) => {
    if (command === "list_meetings") return [];
    if (command !== "get_meeting") return undefined;
    await new Promise((resolve) => setTimeout(resolve, 20));
    return answer;
  });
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
/** Several turns of the event loop: what is waited for may take a few, however slow each is. */
const settle = () =>
  act(async () => {
    for (let i = 0; i < 6; i++) await new Promise((resolve) => setTimeout(resolve, 4));
  });

/** Opens the page as it is `now`, after it was open `before`. */
async function open(now: MeetingDetail, before?: MeetingDetail, found?: string) {
  const client = new QueryClient({ defaultOptions: { queries: { staleTime: 30_000 } } });
  if (before) {
    client.setQueryData(keys.meeting("m"), before);
    // What `library-changed` does while the page isn't open.
    await client.invalidateQueries({ queryKey: keys.meeting("m") });
  }
  answer = now;
  const back = vi.fn();
  render(
    <QueryClientProvider client={client}>
      <MeetingView
        id="m"
        found={found}
        router={{ go() {}, back } as unknown as Router}
        info={info}
        tab="notes"
        onTab={() => {}}
      />
    </QueryClientProvider>,
  );
  await waitFor(() => expect(client.isFetching()).toBe(0));
  await settle();
  return { back };
}
const kind = () => screen.getByLabelText("Kind of notes").textContent;

it("opens with the present notes, also when the page was open before", async () => {
  const old = [written(1, "general-notes", "What we decided", true)];
  const now = [...old, written(3, "key-takeaways", "- The budget is approved")];
  await open(meeting(now), meeting(old));
  expect(kind()).toBe("Key takeaways");
  cleanup();
  // What a search found in notes that came since.
  const later = [...now, written(4, "general-notes", "Again", true)];
  await open(meeting(later), meeting(old), "- The budget is approved");
  expect(kind()).toBe("Key takeaways");
});

it("gives the focus back to the menu that a dialog came from", async () => {
  await open(meeting([]));
  const more = screen.getByLabelText("More");
  more.focus();
  fireEvent.keyDown(more, { key: "Enter" });
  await settle();
  const item = screen.getByRole("menuitem", { name: /Move to Trash/ });
  item.focus();
  fireEvent.keyDown(item, { key: "Enter" });
  await settle();
  expect(screen.getByRole("dialog").textContent).toContain("Trash");
  fireEvent.click(screen.getByText("Cancel"));
  await settle();
  expect(document.activeElement).toBe(more);
});

const choose = async (item: RegExp) => {
  fireEvent.keyDown(screen.getByLabelText("More"), { key: "Enter" });
  await settle();
  fireEvent.click(screen.getByRole("menuitem", { name: item }));
  await settle();
};
const press = async (button: string) => {
  fireEvent.click(screen.getByRole("button", { name: button }));
  await settle();
};
const called = (command: string) => invoke.mock.calls.filter(([c]) => c === command).length;

/** Answers `command` with what `results` has for it at that moment. */
const answerWith = (results: Record<string, () => unknown>) => {
  const usual = invoke.getMockImplementation();
  invoke.mockImplementation(async (command: string) =>
    results[command] ? results[command]() : usual?.(command),
  );
};
const dialog = () => screen.queryByRole("dialog")?.textContent;
const permanently = () => screen.getByRole<HTMLButtonElement>("button", { name: /permanently/ });

it("moves a meeting to the Trash and leaves its page", async () => {
  answerWith({ delete_meeting: () => "in_trash" });
  const { back } = await open(meeting([]));
  await choose(/Move to Trash/);
  await press("Move to Trash");
  expect(dialog()).toBeUndefined();
  expect(back).toHaveBeenCalledTimes(1);
  expect(called("delete_meeting_permanently")).toBe(0);
});

it("offers to delete permanently what the Trash can't take", async () => {
  const results: Record<string, () => unknown> = {
    delete_meeting: () => "does_not_fit",
    delete_meeting_permanently: () => {
      throw "Could not delete the meeting: in use";
    },
  };
  answerWith(results);
  const { back } = await open(meeting([]));
  await choose(/Move to Trash/);
  await press("Move to Trash");
  expect(dialog()).toContain("doesn't fit in the Trash");
  // The second click of a double click lands on the button's place.
  expect(permanently().disabled).toBe(true);
  expect(document.activeElement?.textContent).toBe("Cancel");
  await press("Cancel");
  expect(dialog()).toBeUndefined();

  // Asks anew the next time.
  results.delete_meeting = () => "no_trash";
  await choose(/Move to Trash/);
  expect(dialog()).toContain("You can restore it");
  await press("Move to Trash");
  expect(dialog()).toContain("has no Trash");
  await waitFor(() => expect(permanently().disabled).toBe(false), { timeout: 5_000 });
  expect(called("delete_meeting_permanently")).toBe(0);
  await press("Delete permanently");
  expect(dialog()).toContain("in use");
  expect(back).not.toHaveBeenCalled();

  results.delete_meeting_permanently = () => null;
  await press("Delete permanently");
  expect(dialog()).toBeUndefined();
  expect(back).toHaveBeenCalledTimes(1);
});

it("stays on another page that opened while the meeting was being deleted", async () => {
  let finish = (_: string) => {};
  answerWith({
    delete_meeting: () =>
      new Promise((resolve) => {
        finish = resolve;
      }),
  });
  const { back } = await open(meeting([]));
  await choose(/Move to Trash/);
  await press("Move to Trash");
  cleanup();
  finish("in_trash");
  await settle();
  expect(back).not.toHaveBeenCalled();
});

it("names the notes that are written again with the new names", async () => {
  const review = {
    speakers: { s1: { name: "Speaker 1" } },
    names_review: {
      info: { ...by, at: at(2) },
      frames_read: 1,
      changes: [{ kind: "rename", id: "s1", name: "Anna", frames: [] }],
    },
  };
  const line = async (notes: NotesVersion[], again: NotesFrom) => {
    await open(meeting(notes, review, again));
    fireEvent.click(screen.getAllByText("Review")[0] as HTMLElement);
    await settle();
    const text = screen.getByRole("dialog").textContent;
    cleanup();
    return /Write .*? the new names/.exec(text ?? "")?.[0];
  };
  const general = { template: "general-notes" };
  const main = written(1, "general-notes", "What we decided", true);
  expect(await line([main], general)).toBe("Write the notes again with the new names");
  const others = [main, written(2, "key-takeaways", "- The budget")];
  expect(await line(others, general)).toBe("Write “General notes” again with the new names");
  // The template of the main ones is gone: others come in their place.
  const gone = [written(1, "sales", "Who buys what", true)];
  expect(await line(gone, general)).toBe("Write “General notes” with the new names");
});
