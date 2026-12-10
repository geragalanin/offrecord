import { describe, expect, it } from "vitest";
import { followDelta, isVisible } from "./follow";

const view = { top: 100, bottom: 1100 }; // 1000 px tall

describe("isVisible", () => {
  it("counts a partly shown line as visible", () => {
    expect(isVisible(view, { top: 80, bottom: 120 })).toBe(true);
    expect(isVisible(view, { top: 1080, bottom: 1120 })).toBe(true);
  });

  it("hides lines above and below the view", () => {
    expect(isVisible(view, { top: 40, bottom: 100 })).toBe(false);
    expect(isVisible(view, { top: 1100, bottom: 1140 })).toBe(false);
  });
});

describe("followDelta in a column", () => {
  it("leaves a line in the reading band alone", () => {
    expect(followDelta(view, { top: 200, bottom: 240 }, "column")).toBe(0);
    expect(followDelta(view, { top: 700, bottom: 740 }, "column")).toBe(0);
  });

  it("brings a line that drifted low back to 30%", () => {
    expect(followDelta(view, { top: 750, bottom: 790 }, "column")).toBe(350);
  });

  it("brings a line near the top down to 30%", () => {
    expect(followDelta(view, { top: 120, bottom: 160 }, "column")).toBe(-280);
  });

  it("reaches lines far outside the view", () => {
    expect(followDelta(view, { top: 5100, bottom: 5140 }, "column")).toBe(4700);
    expect(followDelta(view, { top: -3000, bottom: -2960 }, "column")).toBe(-3400);
  });

  it("does nothing without a view", () => {
    expect(followDelta({ top: 0, bottom: 0 }, { top: 50, bottom: 90 }, "column")).toBe(0);
  });
});

describe("followDelta on a page", () => {
  it("stays put while the line is fully visible", () => {
    expect(followDelta(view, { top: 1000, bottom: 1060 }, "page")).toBe(0);
  });

  it("scrolls just enough to show a line below", () => {
    expect(followDelta(view, { top: 1080, bottom: 1140 }, "page")).toBe(48);
  });

  it("scrolls just enough to show a line above", () => {
    expect(followDelta(view, { top: 60, bottom: 100 }, "page")).toBe(-48);
  });

  it("shows the start of a line taller than the view", () => {
    expect(followDelta(view, { top: 1200, bottom: 2400 }, "page")).toBe(1092);
  });
});
