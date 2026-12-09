/** A vertical range in viewport pixels: the visible part of a scroller, or a line. */
export interface Band {
  top: number;
  bottom: number;
}

/**
 * `column`: the transcript scrolls on its own, so the line can be kept at a
 * reading position. `page`: the transcript scrolls with the page (narrow
 * window), so it only moves when the line leaves the view, which keeps the
 * player in sight for as long as possible.
 */
export type FollowMode = "column" | "page";

const MARGIN = 8;

/** Whether any part of the line is on screen. */
export function isVisible(view: Band, line: Band): boolean {
  return line.bottom > view.top && line.top < view.bottom;
}

/**
 * How many pixels to scroll so the line being played stays in view (positive
 * scrolls down), or 0 to stay put. In a column the line may drift between 10%
 * and 60% of the height before it is brought back to 30%: the text holds still
 * while it is read, and there is always context above and below.
 */
export function followDelta(view: Band, line: Band, mode: FollowMode): number {
  const height = view.bottom - view.top;
  if (height <= 0) return 0;
  if (mode === "column") {
    const offset = line.top - view.top;
    if (offset >= height * 0.1 && offset <= height * 0.6) return 0;
    return Math.round(offset - height * 0.3);
  }
  if (line.top < view.top) return Math.round(line.top - view.top - MARGIN);
  if (line.bottom > view.bottom) {
    // A line taller than the view shows its start.
    return Math.round(Math.min(line.bottom - view.bottom + MARGIN, line.top - view.top - MARGIN));
  }
  return 0;
}
