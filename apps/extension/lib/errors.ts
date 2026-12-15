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

/** Chrome's recorder doesn't work any more, also when it is started again. */
export const RECORDER_FAILED_MESSAGE = "Chrome stopped recording the tab.";

/** Why the app stopped taking the recording while it was still going. */
export const NOT_RECEIVING_MESSAGE = "The Offrecord app stopped receiving the recording.";

/** The app saved a recording after it went silent, and more came later. */
export const SAVED_WITHOUT_END_MESSAGE =
  "The Offrecord app saved this recording when the connection was lost. The rest couldn't be added.";

/**
 * Why a recording stopped, for a fatal error from the app's native host.
 * Only the cause: what was saved is added when the recording has stopped
 * ([`notSavedMessage`]). The host's own text is for the log: it can be a
 * file system or parser error ("EOF while parsing a value at line 1
 * column 0") that tells the user nothing.
 */
export function hostErrorMessage(code: ErrorCode): string {
  switch (code) {
    case "io":
      return "Saving failed in the Offrecord app, so the recording stopped.";
    case "low_disk_space":
      return "The disk is almost full, so the recording stopped. Free up space to record again.";
    case "protocol_mismatch":
      // The extension updates with the app, but the browser runs the old
      // one until it restarts.
      return "The extension and the Offrecord app are different versions. Restart your browser, then record again.";
    default:
      return "The recording stopped because of a problem in the Offrecord app.";
  }
}

/**
 * Puts `sentence` after the cause's first sentence, before what to do. The
 * causes above have ". " only between sentences: no abbreviations.
 */
function afterCause(cause: string, sentence: string): string {
  const end = cause.indexOf(". ");
  return end < 0
    ? `${cause} ${sentence}`
    : `${cause.slice(0, end + 1)} ${sentence}${cause.slice(end + 1)}`;
}

/**
 * The message for a recording that may not have been saved in full: the
 * cause, if any, and whether the app had received any of it.
 */
export function notSavedMessage(cause: string | undefined, received: boolean): string {
  if (!cause) {
    return received ? NOT_SAVED_MESSAGE : "The recording wasn't saved. Check the Offrecord app.";
  }
  return afterCause(
    cause,
    received ? "Part of the recording may not have been saved." : "Nothing was saved.",
  );
}

/** The message for a recording that was saved although it stopped on an error. */
export function savedMessage(cause: string): string {
  return cause === SAVED_WITHOUT_END_MESSAGE
    ? cause
    : afterCause(cause, "What was recorded until then was saved.");
}

/** What the popup shows after a recording ended. */
export function stoppedMessage(saved: boolean, error?: string): string | undefined {
  return saved ? error : (error ?? NOT_SAVED_MESSAGE);
}
