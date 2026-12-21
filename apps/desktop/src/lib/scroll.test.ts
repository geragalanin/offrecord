// @vitest-environment happy-dom
import { expect, it } from "vitest";
import { showStart } from "./scroll";

/** An element whose upper edge is at `top` in a column that begins at 48. */
function column(top: number, scrolled: number) {
  document.body.innerHTML = `<div style="overflow-y: auto"><p><i></i></p></div>`;
  const box = document.querySelector("div") as HTMLElement;
  const el = document.querySelector("i") as HTMLElement;
  box.getBoundingClientRect = () => ({ top: 48 }) as DOMRect;
  el.getBoundingClientRect = () => ({ top }) as DOMRect;
  box.scrollTop = scrolled;
  showStart(el);
  return box.scrollTop;
}

it("scrolls up to the start, and never down", () => {
  expect(column(-352, 900)).toBe(500);
  expect(column(300, 100)).toBe(100);
  // Nothing scrolls, or the element is gone.
  document.body.innerHTML = "<i></i>";
  showStart(document.querySelector("i"));
  showStart(null);
});
