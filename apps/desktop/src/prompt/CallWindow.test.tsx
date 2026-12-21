// @vitest-environment happy-dom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { CallAppView } from "../lib/calls";
import { CallWindow } from "./CallWindow";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ convertFileSrc: (path: string) => path, invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));
beforeEach(() => {
  invoke.mockReset().mockResolvedValue(null);
});
afterEach(cleanup);

const zoom: CallAppView = {
  id: "zoom",
  name: "Zoom",
  short_name: "Zoom",
  call_noun: "meeting",
  icon: null,
};

// `call_close` would give the focus back to the call app, over the page.
it("opens the recording that was saved, and nothing else", () => {
  render(<CallWindow ui={{ mode: "saved", app: zoom, id: "a", needs_key: false }} />);
  fireEvent.click(screen.getByText("Open"));
  expect(invoke.mock.calls).toEqual([["calls_open_app", { page: { view: "meeting", id: "a" } }]]);
});

it("leads to the keys when there is none to transcribe it with", () => {
  render(<CallWindow ui={{ mode: "saved", app: zoom, id: "a", needs_key: true }} />);
  fireEvent.click(screen.getByText("Add key"));
  expect(invoke.mock.calls).toEqual([
    ["calls_open_app", { page: { view: "settings", section: "keys" } }],
  ]);
});
