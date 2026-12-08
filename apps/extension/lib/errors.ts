/** Shown when another extension or app is already capturing the tab. */
export const TAB_IN_USE_MESSAGE =
  "Another recorder (for example, Bluedot) is already recording this tab. Stop it there, then try again.";

/**
 * Chrome lets only one capture use a tab at a time; a second request fails
 * with "Cannot capture a tab with an active stream."
 */
export function isTabInUse(message: string): boolean {
  return /active stream/i.test(message);
}

/** Replaces Chrome's capture errors with messages people can act on. */
export function captureErrorMessage(message: string): string {
  return isTabInUse(message) ? TAB_IN_USE_MESSAGE : message;
}
