import { describe, expect, it } from "vitest";
import {
  captureErrorMessage,
  hostErrorMessage,
  isTabInUse,
  NOT_SAVED_MESSAGE,
  notSavedMessage,
  SAVED_WITHOUT_END_MESSAGE,
  savedMessage,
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
      "Saving failed in the Offrecord app, so the recording stopped.",
    );
    expect(hostErrorMessage("protocol_mismatch")).toBe(
      "The extension and the Offrecord app are different versions. Restart your browser, then record again.",
    );
    expect(hostErrorMessage("not_started")).toBe(
      "The recording stopped because of a problem in the Offrecord app.",
    );
  });

  it("says whether any of it was saved, before what to do", () => {
    expect(notSavedMessage(hostErrorMessage("io"), true)).toBe(
      "Saving failed in the Offrecord app, so the recording stopped. Part of the recording may not have been saved.",
    );
    expect(notSavedMessage(hostErrorMessage("protocol_mismatch"), true)).toBe(
      "The extension and the Offrecord app are different versions. Part of the recording may not have been saved. Restart your browser, then record again.",
    );
    expect(notSavedMessage(hostErrorMessage("protocol_mismatch"), false)).toBe(
      "The extension and the Offrecord app are different versions. Nothing was saved. Restart your browser, then record again.",
    );
    expect(notSavedMessage(undefined, true)).toBe(NOT_SAVED_MESSAGE);
    expect(notSavedMessage(undefined, false)).toBe(
      "The recording wasn't saved. Check the Offrecord app.",
    );
  });

  it("says a recording that stopped on an error was saved", () => {
    expect(savedMessage(hostErrorMessage("low_disk_space"))).toBe(
      "The disk is almost full, so the recording stopped. What was recorded until then was saved. Free up space to record again.",
    );
    expect(savedMessage(hostErrorMessage("io"))).toBe(
      "Saving failed in the Offrecord app, so the recording stopped. What was recorded until then was saved.",
    );
    expect(savedMessage(SAVED_WITHOUT_END_MESSAGE)).toBe(SAVED_WITHOUT_END_MESSAGE);
  });

  it("keeps the message of a stopped recording as it is", () => {
    expect(stoppedMessage(true, "The call ended.")).toBe("The call ended.");
    expect(stoppedMessage(true)).toBeUndefined();
    expect(stoppedMessage(false, "Nothing was saved.")).toBe("Nothing was saved.");
    expect(stoppedMessage(false)).toBe(NOT_SAVED_MESSAGE);
  });
});
