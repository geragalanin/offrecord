// @vitest-environment happy-dom
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import type { AppInfo } from "../lib/api";
import { newPlace } from "../lib/place";
import type { Router } from "../lib/route";
import { LibraryView } from "./Library";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ convertFileSrc: (path: string) => path, invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));
afterEach(cleanup);

const hit = (title: string) => ({
  meeting_id: title,
  title,
  started_at_ms: 0,
  start_ms: null,
  speaker: null,
  snippet: "…",
});

it("shows a search as it was left, and no hits of another one", async () => {
  invoke.mockImplementation(async (_: string, { query }: { query: string }) => [
    hit(`On ${query}`),
  ]);
  const client = new QueryClient();
  const go = vi.fn();
  const router = { place: newPlace(), go } as unknown as Router;
  const library = () =>
    render(
      <QueryClientProvider client={client}>
        <LibraryView
          router={router}
          meetings={[]}
          info={
            { failed_recordings: [], pending_recordings: [], ffmpeg_ok: true } as unknown as AppInfo
          }
          filter="all"
          onImportError={() => {}}
        />
      </QueryClientProvider>,
    );
  const { unmount } = library();
  const type = (value: string) =>
    fireEvent.change(screen.getByLabelText("Search"), { target: { value } });
  type("prices");
  fireEvent.click(await screen.findByText("On prices"));
  expect(go).toHaveBeenCalledOnce();

  // Back: at once, without asking again.
  unmount();
  library();
  expect((screen.getByLabelText("Search") as HTMLInputElement).value).toBe("prices");
  expect(screen.getByText("On prices")).toBeTruthy();

  invoke.mockReturnValue(new Promise(() => {}));
  type("");
  type("plans");
  await act(async () => {});
  expect(screen.queryByText("On prices")).toBeNull();
});
