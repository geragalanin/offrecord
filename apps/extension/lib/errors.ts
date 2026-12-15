import type { ErrorCode } from "@offrecord/protocol";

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

/** Shown when a recording may have lost data and there is nothing better to say. */
export const NOT_SAVED_MESSAGE =
  "Part of the recording may not have been saved. Check the Offrecord app.";

/** Shown when the app stops taking the recording while it is still going. */
export const NOT_RECEIVING_MESSAGE =
  "The Offrecord app is not receiving the recording. It may not have been saved in full.";

/**
 * Plain text for a fatal error from the app's native host. The host's own
 * text is for the log: it can be a file system or parser error ("EOF while
 * parsing a value at line 1 column 0") that tells the user nothing.
 */
export function hostErrorMessage(code: ErrorCode): string {
  switch (code) {
    case "io":
      return "The Offrecord app can't write the recording to disk. It may not have been saved in full.";
    case "low_disk_space":
      return "Less than 500 MB of disk space is left, so the recording stopped. Free up space to record again.";
    case "protocol_mismatch":
      return "The extension and the Offrecord app don't match. Update both, then record again.";
    default:
      return NOT_SAVED_MESSAGE;
  }
}

/** What the popup shows after a recording ended. */
export function stoppedMessage(saved: boolean, error?: string): string | undefined {
  return saved ? error : (error ?? NOT_SAVED_MESSAGE);
}
