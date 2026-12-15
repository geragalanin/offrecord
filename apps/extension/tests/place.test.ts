import { describe, expect, it } from "vitest";
import { type Box, placePill } from "@/lib/place";

const HEIGHT = 702;
const CORNER = { left: 28, bottom: 28 };
const ABOVE_THE_BAR = { left: 28, bottom: 132 };

/** A button of Meet's bar: `width` wide, its middle `middle` above the window's bottom. */
function button(left: number, width: number, middle = 44, height = 48): Box {
  const top = HEIGHT - middle - height / 2;
  return { left, right: left + width, top, bottom: top + height };
}

/** Meet's call controls: centered, 592 px from the microphone to Leave (December 2026). */
function callControls(width: number): Box[] {
  const start = width / 2 - 296;
  return [
    button(start, 88),
    button(start + 100, 88),
    ...[200, 268, 336, 404].map((x) => button(start + x, 56)),
    button(start + 472, 36),
    button(start + 520, 72),
  ];
}

/** Meet's Gemini button, in the corner of calls that have Gemini. */
const gemini = button(12, 40, 40, 40);

describe("placePill", () => {
  it("takes the corner, at the same distance from both edges", () => {
    for (const width of [1100, 1280, 1440, 1920]) {
      expect(placePill(callControls(width), width, HEIGHT)).toEqual(CORNER);
    }
    expect(placePill([], 1440, HEIGHT)).toEqual(CORNER);
  });

  it("goes above the bar, and the name there, when the call controls are too close", () => {
    for (const width of [500, 720, 1000]) {
      expect(placePill(callControls(width), width, HEIGHT)).toEqual(ABOVE_THE_BAR);
    }
  });

  it("sits next to a button in the corner, in line with it", () => {
    const beside = { left: 64, bottom: 24 };
    expect(placePill([gemini, ...callControls(1440)], 1440, HEIGHT)).toEqual(beside);
    expect(placePill([gemini, ...callControls(1100)], 1100, HEIGHT)).toEqual(ABOVE_THE_BAR);
  });

  it("passes several buttons, as in Meet's mirrored layout for right-to-left languages", () => {
    const meeting = [button(16, 48), button(64, 48), button(112, 48)];
    expect(placePill([...callControls(1440), ...meeting], 1440, HEIGHT)).toEqual({
      left: 172,
      bottom: 28,
    });
  });

  it("does not mind buttons elsewhere on the page", () => {
    const top = { left: 24, right: 72, top: 12, bottom: 60 };
    const onTile = { left: 100, right: 148, top: 300, bottom: 348 };
    expect(placePill([top, onTile, ...callControls(1440)], 1440, HEIGHT)).toEqual(CORNER);
  });
});
