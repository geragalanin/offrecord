import { describe, expect, it } from "vitest";
import {
  captureErrorMessage,
  hostErrorMessage,
  isTabInUse,
  NOT_SAVED_MESSAGE,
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
  it("is plain text for the host's errors, never its own", () => {
    expect(hostErrorMessage("io")).toBe(
      "The Offrecord app can't write the recording to disk. It may not have been saved in full.",
    );
    expect(hostErrorMessage("protocol_mismatch")).toMatch(/^The extension and the Offrecord app/);
    expect(hostErrorMessage("not_started")).toBe(NOT_SAVED_MESSAGE);
  });

  it("says when part may be missing", () => {
    expect(stoppedMessage(false, hostErrorMessage("io"))).toBe(hostErrorMessage("io"));
    expect(stoppedMessage(false)).toBe(NOT_SAVED_MESSAGE);
  });

  it("keeps the error of a saved recording as it is", () => {
    expect(stoppedMessage(true, "The call ended.")).toBe("The call ended.");
    expect(stoppedMessage(true)).toBeUndefined();
  });
});
