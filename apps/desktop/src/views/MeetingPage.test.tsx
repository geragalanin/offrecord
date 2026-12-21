// @vitest-environment happy-dom
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { AppInfo, Config, MeetingCard, PendingRecording } from "../lib/api";
import type { Router } from "../lib/route";
import { MeetingPage } from "./MeetingPage";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ convertFileSrc: (path: string) => path, invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));
// The page of a meeting in the library has its own needs (a player, a layout).
vi.mock("./Meeting", () => ({
  MeetingView: ({ id, tab }: { id: string; tab: string }) => `The meeting ${id}, ${tab}`,
}));

const recording: PendingRecording = {
  id: "a",
  title: "Weekly sync",
  platform: "zoom",
  started_at: "2026-12-08T09:00:00Z",
  duration_ms: null,
  media_kind: "video",
  state: "recording",
};
const processing: PendingRecording = { ...recording, state: "processing", duration_ms: 60_000 };
const info = (over: Partial<AppInfo>) =>
  ({
    config: { auto_transcribe: true, auto_summarize: true },
    ffmpeg_ok: true,
    stt_error: null,
    llm_error: null,
    pending_recordings: [],
    failed_recordings: [],
    ...over,
  }) as unknown as AppInfo;
const off = (name: "auto_transcribe" | "auto_summarize") =>
  ({ auto_transcribe: true, auto_summarize: true, [name]: false }) as unknown as Config;
const saved = [{ id: "a" }] as MeetingCard[];

let loaded: (meeting: unknown) => void;
beforeEach(() => {
  invoke.mockReset().mockImplementation(() => new Promise((resolve) => (loaded = resolve)));
});
afterEach(cleanup);

let client: QueryClient;
function open(first: AppInfo) {
  client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const page = (now: AppInfo, meetings: MeetingCard[]) => (
    <QueryClientProvider client={client}>
      <MeetingPage id="a" router={{} as Router} info={now} meetings={meetings} />
    </QueryClientProvider>
  );
  const { rerender } = render(page(first, []));
  return (now: AppInfo, meetings: MeetingCard[] = []) => rerender(page(now, meetings));
}
const asked = (command: string) => invoke.mock.calls.filter(([c]) => c === command).length;

it("follows a recording into the library", async () => {
  const show = open(info({ pending_recordings: [recording] }));
  expect(screen.getByText("Weekly sync")).toBeTruthy();
  expect(screen.getByText("Recording")).toBeTruthy();
  expect(screen.getByText(/will be here after the call/)).toBeTruthy();
  fireEvent.click(screen.getByText("Transcript"));

  show(info({ pending_recordings: [processing] }));
  expect(screen.getByText("Processing…")).toBeTruthy();
  expect(asked("get_meeting")).toBe(0);

  // Saved: what was there stays until the meeting is loaded.
  show(info({}), saved);
  expect(asked("get_meeting")).toBe(1);
  expect(screen.getByText("Processing…")).toBeTruthy();
  await act(async () => loaded({}));
  expect(await screen.findByText("The meeting a, transcript")).toBeTruthy();
});

it("shows the meeting when the list of recordings on their way is behind", async () => {
  const show = open(info({ pending_recordings: [processing] }));
  show(info({ pending_recordings: [processing] }), saved);
  await act(async () => loaded({}));
  expect(await screen.findByText("The meeting a, notes")).toBeTruthy();
});

it.each([
  ["no provider", { stt_error: "Add an API key." }, "Then you can transcribe it."],
  ["the budget spent", { over_budget: true }, "Then you can transcribe it."],
  ["transcripts off", { config: off("auto_transcribe") }, "Then you can transcribe it."],
  ["notes off", { config: off("auto_summarize") }, "The transcript will follow."],
  ["no provider for notes", { llm_error: "Add an API key." }, "The transcript will follow."],
  ["everything set up", {}, "The transcript and notes will follow."],
])("promises only what gets done by itself: %s", (_, over, promise) => {
  open(info({ pending_recordings: [processing], ...over }));
  expect(screen.getByText(`Saving the recording. ${promise}`)).toBeTruthy();
});

it("says so when nothing was recorded", async () => {
  invoke.mockRejectedValue("This meeting no longer exists.");
  const show = open(info({ pending_recordings: [recording] }));
  show(info({}));
  expect(await screen.findByText("Nothing was recorded.")).toBeTruthy();
  expect(screen.getByText("Weekly sync")).toBeTruthy();

  // Something else changed in the library, and the page asks again.
  invoke.mockReturnValue(new Promise(() => {}));
  await act(async () => {
    void client.invalidateQueries({ queryKey: ["meeting"] });
    // The page hears of it in a task of its own.
    await new Promise((resolve) => setTimeout(resolve, 20));
  });
  expect(asked("get_meeting")).toBe(2);
  expect(screen.getByText("Nothing was recorded.")).toBeTruthy();
});

it("offers another try when the recording could not be saved", () => {
  const show = open(info({ pending_recordings: [processing] }));
  show(info({ failed_recordings: ["a"] }));
  expect(screen.getByText("Weekly sync")).toBeTruthy();
  expect(asked("get_meeting")).toBe(0);
  fireEvent.click(screen.getByText("Try again"));
  expect(asked("retry_failed_recordings")).toBe(1);
  show(info({ pending_recordings: [processing] }));
  expect(screen.getByText("Processing…")).toBeTruthy();
});
