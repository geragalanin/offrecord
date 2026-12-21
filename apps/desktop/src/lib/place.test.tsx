// @vitest-environment happy-dom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { newPlace, type Place, useKeptScroll } from "./place";

/** Every card is this high here, one below the other. */
const CARD_H = 100;

function List({ place, ids, ready = true }: { place: Place; ids: string[]; ready?: boolean }) {
  const { ref, onScroll, leaveFor } = useKeptScroll(place, ready);
  return (
    <div ref={ref} onScroll={onScroll} data-testid="box">
      {ids.map((id) => (
        <button key={id} type="button" data-recording={id} onClick={() => leaveFor(id)}>
          {id}
        </button>
      ))}
    </div>
  );
}

// There is no layout here: cards are placed by their order and the scroll.
beforeEach(() => {
  vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
    const box = this.closest("[data-testid=box]");
    if (!box || box === this) return new DOMRect(0, 50, 800, 300);
    const n = [...box.children].indexOf(this);
    return new DOMRect(0, 50 + n * CARD_H - box.scrollTop, 800, CARD_H);
  });
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

const box = () => screen.getByTestId("box");
const scrollTo = (top: number) => {
  box().scrollTop = top;
  fireEvent.scroll(box());
};
const ids = (n: number) => Array.from({ length: n }, (_, i) => `r${i}`);

it("comes back to where the user left", () => {
  const place = newPlace();
  const { unmount } = render(<List place={place} ids={ids(20)} />);
  scrollTo(640);
  unmount();
  render(<List place={place} ids={ids(20)} />);
  expect(box().scrollTop).toBe(640);
});

it("keeps the opened recording in place when others came above it", () => {
  const place = newPlace();
  const { unmount } = render(<List place={place} ids={ids(20)} />);
  scrollTo(640);
  fireEvent.click(screen.getByText("r8"));
  unmount();
  render(<List place={place} ids={["new", ...ids(20)]} />);
  expect(box().scrollTop).toBe(740);

  // Left by another way the next time: the opened one no longer counts.
  scrollTo(200);
  cleanup();
  render(<List place={place} ids={["new", ...ids(20)]} />);
  expect(box().scrollTop).toBe(200);
});

it("falls back to the scroll position when the opened recording was deleted", () => {
  const place = newPlace();
  const { unmount } = render(<List place={place} ids={ids(20)} />);
  scrollTo(640);
  fireEvent.click(screen.getByText("r8"));
  unmount();
  render(<List place={place} ids={ids(20).filter((id) => id !== "r8")} />);
  expect(box().scrollTop).toBe(640);
});

it("waits for search results that are loaded again", () => {
  const place = { ...newPlace(), top: 640 };
  const { rerender } = render(<List place={place} ids={[]} ready={false} />);
  fireEvent.scroll(box());
  expect(box().scrollTop).toBe(0);
  rerender(<List place={place} ids={ids(20)} />);
  expect(box().scrollTop).toBe(640);
});

it("starts a newly opened page at the top", () => {
  const { rerender } = render(<List place={newPlace()} ids={ids(20)} />);
  scrollTo(640);
  rerender(<List place={newPlace()} ids={ids(12)} />);
  expect(box().scrollTop).toBe(0);
});
