import type { KeyboardEvent } from "react";

/**
 * Whether a key press belongs to an input method, which picks text with it
 * (Japanese, Chinese), and not to the field. Safari sends the last Enter after
 * the composition has ended, with keyCode 229.
 */
export function isComposing(e: KeyboardEvent): boolean {
  return e.nativeEvent.isComposing || e.keyCode === 229;
}

/** Enter that confirms a field. */
export function isEnter(e: KeyboardEvent): boolean {
  return e.key === "Enter" && !isComposing(e);
}
