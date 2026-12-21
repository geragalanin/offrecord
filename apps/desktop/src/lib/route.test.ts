// @vitest-environment happy-dom
import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { useRouter } from "./route";

let navigate: (event: { payload: unknown }) => void = () => {};
vi.mock("@tauri-apps/api/event", () => ({
  listen: async (_: string, heard: typeof navigate) => {
    navigate = heard;
    return () => {};
  },
}));
afterEach(cleanup);

const router = () => renderHook(() => useRouter()).result;

it("goes back to the library as it was left", () => {
  const r = router();
  const { place } = r.current;
  place.top = 640;
  act(() => r.current.go({ view: "meeting", id: "a" }));
  expect(r.current.place).not.toBe(place);
  act(() => r.current.back());
  expect(r.current.route).toEqual({ view: "library", filter: "all" });
  expect(r.current.place).toBe(place);
});

it("opens the library from the top when it is chosen again", () => {
  const r = router();
  r.current.place.top = 640;
  act(() => r.current.go({ view: "meeting", id: "a" }));
  act(() => r.current.go({ view: "library", filter: "all" }));
  expect(r.current.place.top).toBe(0);
});

it("keeps the place of a page that shows something else, such as a renamed tag", () => {
  const r = router();
  r.current.place.top = 640;
  act(() => r.current.replace({ view: "library", filter: { tag: "Clients" } }));
  expect(r.current.place.top).toBe(640);
});

it("keeps one page for a recording that is opened twice", () => {
  const r = router();
  act(() => r.current.go({ view: "meeting", id: "a" }));
  // Open in the "Saved" message, with the page already there.
  act(() => navigate({ payload: { view: "meeting", id: "a" } }));
  expect(r.current.route).toEqual({ view: "meeting", id: "a" });
  act(() => r.current.back());
  expect(r.current.route).toEqual({ view: "library", filter: "all" });
});
