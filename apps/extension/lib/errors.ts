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

/**
 * What the popup shows after a recording ended. A recording that may have
 * lost data says so, with the reason when there is one: the error alone
 * would leave out what it means, and the notice alone what to fix.
 */
export function stoppedMessage(saved: boolean, error?: string): string | undefined {
  if (saved) return error;
  const why = error ? ` (${error.replace(/\.$/, "")})` : "";
  return `Part of the recording may not have been saved${why}. Check the Offrecord app.`;
}
