import { describe, expect, it } from "vitest";
import {
  captureErrorMessage,
  hostErrorMessage,
  isTabInUse,
  NOT_SAVED_MESSAGE,
  notSavedMessage,
  stoppedMessage,
  TAB_IN_USE_MESSAGE,
} from "@/lib/errors";

describe("capture errors", () => {
  it("explains that another recorder holds the tab", () => {
    const chrome = "Cannot capture a tab with an active stream.";
    expect(isTabInUse(chrome)).toBe(true);
    expect(captureErrorMessage(chrome)).toBe(TAB_IN_USE_MESSAGE);
  });

  it("keeps other errors as they are", () => {
    expect(captureErrorMessage("The recorder did not start.")).toBe("The recorder did not start.");
  });
});

describe("the message after a recording ends", () => {
  it("gives plain causes for the host's errors, never its own text", () => {
    expect(hostErrorMessage("io")).toBe(
      "The Offrecord app can't save the recording, so it stopped.",
    );
    expect(hostErrorMessage("protocol_mismatch")).toBe(
      "The extension and the Offrecord app are different versions. Restart your browser, then record again.",
    );
    expect(hostErrorMessage("not_started")).toBe(
      "The recording stopped because of a problem in the Offrecord app.",
    );
  });

  it("says whether any of it was saved", () => {
    expect(notSavedMessage(hostErrorMessage("io"), true)).toBe(
      "The Offrecord app can't save the recording, so it stopped. Part of it may not have been saved.",
    );
    expect(notSavedMessage(hostErrorMessage("io"), false)).toBe(
      "The Offrecord app can't save the recording, so it stopped. Nothing was saved.",
    );
    expect(notSavedMessage(undefined, true)).toBe(NOT_SAVED_MESSAGE);
    expect(notSavedMessage(undefined, false)).toBe(
      "The recording wasn't saved. Check the Offrecord app.",
    );
  });

  it("keeps the message of a stopped recording as it is", () => {
    expect(stoppedMessage(true, "The call ended.")).toBe("The call ended.");
    expect(stoppedMessage(true)).toBeUndefined();
    expect(stoppedMessage(false, "Nothing was saved.")).toBe("Nothing was saved.");
    expect(stoppedMessage(false)).toBe(NOT_SAVED_MESSAGE);
  });
});
