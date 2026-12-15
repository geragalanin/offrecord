// @vitest-environment happy-dom
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { StorageSettings } from "./StorageSettings";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ convertFileSrc: (path: string) => path, invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));

/** The automatic rule, and how many recordings are older than a period. */
let rule: number | null;
let older: (days: number) => Promise<number>;

beforeEach(() => {
  rule = null;
  older = async (days) => (days >= 365 ? 0 : 12);
  invoke.mockReset().mockImplementation(async (command: string, args) => {
    if (command === "app_info") return { config: { auto_audio_only_days: rule ?? 365 } };
    if (command !== "storage_summary") return 0;
    return {
      library: "/library",
      usage: { total_bytes: 9, video_bytes: 8, meetings: 20, video_meetings: 20 },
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
