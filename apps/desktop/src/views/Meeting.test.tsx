// @vitest-environment happy-dom
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { AppInfo, StageStatus } from "../lib/api";
import type { Router } from "../lib/route";
import { MeetingView } from "./Meeting";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ convertFileSrc: (path: string) => path, invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));

beforeEach(() => {
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      unobserve() {}
      disconnect() {}
    },
  );
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

/** The Notes tab of a call without notes, with these stages. */
function notes(transcribe: StageStatus, speakers: StageStatus, over: Partial<AppInfo> = {}) {
  const segments = [{ start_ms: 0, end_ms: 1_000, speaker: "s1", text: "Hello." }];
  const detail = {
    meeting: {
      id: "a",
      title: "Weekly sync",
      source: "recorded",
      started_at: "2026-12-08T09:00:00Z",
      stages: {
        finalize: { status: "done" },
        transcribe: { status: transcribe },
        speakers: { status: speakers },
        summarize: { status: "pending" },
      },
    },
    size: { total_bytes: 0, video_bytes: 0 },
    media_path: null,
    transcript: transcribe === "done" ? { provider: "xai", model: "m", segments } : null,
    busy: true,
    naming_queued: false,
  };
  invoke.mockImplementation(async (command: string) => (command === "get_meeting" ? detail : []));
  const info = {
    config: { auto_transcribe: true, auto_summarize: true, summary: { template: "general" } },
    providers: [],
    stt_chain: [],
    templates: [],
    ...over,
  } as unknown as AppInfo;
  render(
    <QueryClientProvider client={new QueryClient()}>
      <MeetingView id="a" router={{} as Router} info={info} tab="notes" onTab={() => {}} />
    </QueryClientProvider>,
  );
}

it("says what the notes wait for", async () => {
  notes("running", "pending");
  expect(await screen.findByText("Transcribing… Notes come after that.")).toBeTruthy();
});

it("promises no notes that nobody will write", async () => {
  notes("running", "pending", { over_budget: true });
  expect(await screen.findByText("Transcribing…")).toBeTruthy();
});

it("doesn't take reading names for the way to the notes", async () => {
  notes("done", "running");
  expect(await screen.findByText("Reading names from the video…")).toBeTruthy();
  expect(screen.getByText("Write notes").closest("button")?.disabled).toBe(true);
});
