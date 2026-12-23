// @vitest-environment happy-dom
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { LeftVideo, RemovedVideos } from "../lib/api";
import { StorageSettings } from "./StorageSettings";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ convertFileSrc: (path: string) => path, invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));

/** The automatic rule, and how many recordings are older than a period. */
let rule: number | null;
let older: (days: number) => Promise<number>;
/** Videos the Trash didn't take, and what the commands for them answer. */
let left: LeftVideo[];
let answers: Record<string, RemovedVideos>;

beforeEach(() => {
  rule = null;
  older = async (days) => (days >= 365 ? 0 : 12);
  left = [];
  answers = {};
  invoke.mockReset().mockImplementation(async (command: string, args) => {
    if (answers[command]) return answers[command];
    if (command === "app_info") return { config: { auto_audio_only_days: rule ?? 365 } };
    if (command !== "storage_summary") return 0;
    return {
      library: "/library",
      usage: {
        total_bytes: 9,
        video_bytes: 8,
        meetings: 20,
        video_meetings: 20,
        left_videos: left,
      },
      older_count: await older(args.olderThanDays),
      older_bytes: 5,
      auto_days: rule,
      running: false,
    };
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

const saved = () => invoke.mock.calls.filter(([command]) => command === "set_auto_audio_only");
const settle = () => act(() => new Promise((resolve) => setTimeout(resolve, 30)));

async function show(): Promise<void> {
  render(
    <QueryClientProvider client={new QueryClient()}>
      <StorageSettings />
    </QueryClientProvider>,
  );
  await screen.findByLabelText("Age of recordings");
}
async function choose(period: RegExp): Promise<void> {
  const select = screen.getByLabelText("Age of recordings");
  fireEvent.keyDown(select, { key: "Enter" });
  const option = await screen.findByRole("option", { name: period });
  fireEvent.keyDown(option, { key: "Enter" });
  await settle();
}

it("asks before a shorter period of the automatic rule reaches any video", async () => {
  rule = 365;
  await show();
  await choose(/30 days/);
  expect(await screen.findByRole("dialog")).toBeTruthy();
  expect(saved()).toEqual([]);

  fireEvent.click(screen.getByText("Cancel"));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(saved()).toEqual([]);
  expect(screen.getByLabelText("Age of recordings").textContent).toContain("year");
});

it("just saves a period that reaches none", async () => {
  rule = 365;
  older = async () => 0;
  await show();
  await choose(/30 days/);
  await waitFor(() => expect(saved()).toHaveLength(1));
  expect(saved()[0]?.[1]).toEqual({ days: 30, runNow: false });
  expect(screen.queryByRole("dialog")).toBeNull();
});

it("can't be turned on until the recordings of the new period are counted", async () => {
  await show();
  let count: (n: number) => void = () => {};
  older = () => new Promise((resolve) => (count = resolve));
  await choose(/30 days/);
  const rule = screen.getByRole("switch") as HTMLButtonElement;
  expect(rule.disabled).toBe(true);
  count(12);
  await waitFor(() => expect(rule.disabled).toBe(false));
  fireEvent.click(rule);
  expect(await screen.findByRole("dialog")).toBeTruthy();
  expect(saved()).toEqual([]);
});

const MB = 1_000_000;
const permanently = () => screen.getByRole<HTMLButtonElement>("button", { name: /permanently/ });
const dialog = () => screen.queryByRole("dialog")?.textContent;
const press = async (button: string) => {
  fireEvent.click(screen.getByRole("button", { name: button }));
  await settle();
};

it("says nothing about leftover videos when there are none", async () => {
  await show();
  expect(screen.queryByText("Leftover videos")).toBeNull();
});

it("deletes only the leftover videos it asked about", async () => {
  left = ["a", "b", "c"].map((id) => ({ id, bytes: 100 * MB }));
  answers.trash_left_videos = {
    removed: 1,
    removed_bytes: 100 * MB,
    gone: 0,
    refused: [
      { id: "b", why: "no_trash" },
      { id: "c", why: "no_trash" },
    ],
    failed: 0,
    error: null,
  };
  await show();
  await press("Delete videos…");
  expect(dialog()).toContain("Move 3 videos to the Trash?");
  expect(dialog()).toContain("300 MB");
  // The automatic rule leaves another one meanwhile.
  left = [...left, { id: "d", bytes: 100 * MB }];
  await press("Move to Trash");
  expect(dialog()).toContain("Delete 2 videos permanently?");
  expect(dialog()).toContain("1 video went to the Trash");
  expect(dialog()).toContain("200 MB");
  expect(permanently().disabled).toBe(true);
  await waitFor(() => expect(permanently().disabled).toBe(false), { timeout: 5_000 });
  const deleted = () =>
    invoke.mock.calls.filter(([command]) => command === "delete_left_videos_permanently");
  expect(deleted()).toEqual([]);

  answers.delete_left_videos_permanently = {
    removed: 1,
    removed_bytes: 100 * MB,
    gone: 0,
    refused: [],
    failed: 1,
    error: "It is in use.",
  };
  left = left.slice(2);
  await press("Delete permanently");
  expect(deleted().map(([, args]) => args)).toEqual([{ ids: ["b", "c"] }]);
  expect(dialog()).toBeUndefined();
  const said = await screen.findByText(/Deleted 1 video \(100 MB\)\./);
  expect(said.textContent).toContain("1 video could not be deleted (It is in use) and is still");
  await waitFor(() => expect(screen.getByText(/^2 videos \(200 MB\) are still/)).toBeTruthy());
});

it("says what happened to the others when the user keeps the last one", async () => {
  left = ["a", "b", "c", "d"].map((id) => ({ id, bytes: 100 * MB }));
  answers.trash_left_videos = {
    removed: 1,
    removed_bytes: 100 * MB,
    gone: 1,
    refused: [{ id: "c", why: "does_not_fit" }],
    failed: 1,
    error: "It is in use.",
  };
  await show();
  await press("Delete videos…");
  await press("Move to Trash");
  expect(dialog()).toContain("Delete this video permanently?");
  await press("Cancel");
  expect(dialog()).toBeUndefined();
  const said = screen.getByText(/1 video went to the Trash/).textContent;
  expect(said).toContain("1 video was already gone.");
  expect(said).toContain("1 video could not be moved to the Trash (It is in use) and is still");
});

it("is content when the video is gone already", async () => {
  left = [{ id: "a", bytes: 100 * MB }];
  const nothing = { removed: 0, removed_bytes: 0, refused: [], failed: 0, error: null };
  answers.trash_left_videos = { ...nothing, gone: 1 };
  await show();
  await press("Delete video…");
  await press("Move to Trash");
  expect(dialog()).toBeUndefined();
  expect(screen.getByText("1 video was already gone.")).toBeTruthy();
});

it("looks again for leftover videos each time it opens", async () => {
  const client = new QueryClient({ defaultOptions: { queries: { staleTime: 30_000 } } });
  const page = (
    <QueryClientProvider client={client}>
      <StorageSettings />
    </QueryClientProvider>
  );
  left = [{ id: "a", bytes: 100 * MB }];
  render(page);
  await screen.findByText("Leftover videos");
  cleanup();
  // Deleted on the meeting's page.
  left = [];
  render(page);
  await waitFor(() => expect(screen.queryByText("Leftover videos")).toBeNull());
  await screen.findByLabelText("Age of recordings");
});
