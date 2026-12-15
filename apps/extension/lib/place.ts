/** A rectangle in window coordinates, like a `DOMRect`. */
export interface Box {
  left: number;
  top: number;
  right: number;
  bottom: number;
}

/** Distances from the left and the bottom of the window. */
export interface Place {
  left: number;
  bottom: number;
}

/**
 * The same distance from both edges. It also puts the middle of the pill at
 * the height of Meet's call controls.
 */
const EDGE = 28;
/** Free space next to the page's own buttons. */
const GAP = 12;
const HEIGHT = 32;
/** The pill at its widest ("1:23:45", "mic off", Stop), so it doesn't jump when it grows. */
const WIDTH = 200;
/**
 * Above Meet's bar, and above the name in the corner of the tile there: the
 * pill is part of the recording, and names are read from the video.
 */
const RAISED = 132;

/**
 * Where the pill goes: the bottom left corner, or next to a button the page
 * has there, or above the bar when the window is too narrow for both.
 * `controls` are the boxes of the page's buttons.
 */
export function placePill(controls: Box[], windowWidth: number, windowHeight: number): Place {
  const isFree = ({ left, bottom }: Place) =>
    !controls.some(
      (c) =>
        c.left < left + WIDTH + GAP &&
        c.right > left - GAP &&
        c.top < windowHeight - bottom &&
        c.bottom > windowHeight - bottom - HEIGHT,
    );

  const corner = { left: EDGE, bottom: EDGE };
  if (isFree(corner)) return corner;

  for (const c of [...controls].sort((a, b) => a.right - b.right)) {
    const beside = {
      left: c.right + GAP,
      bottom: windowHeight - (c.top + c.bottom) / 2 - HEIGHT / 2,
    };
    const inBar = beside.bottom < RAISED && beside.left + WIDTH < windowWidth / 2;
    if (inBar && isFree(beside)) return beside;
  }
  return { left: EDGE, bottom: RAISED };
}
