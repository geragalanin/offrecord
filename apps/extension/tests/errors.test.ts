import { describe, expect, it } from "vitest";
import { captureErrorMessage, isTabInUse, stoppedMessage, TAB_IN_USE_MESSAGE } from "@/lib/errors";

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
  it("gives the reason when part may be missing", () => {
    expect(stoppedMessage(false, "Permission denied (os error 13)")).toBe(
      "Part of the recording may not have been saved (Permission denied (os error 13)). Check the Offrecord app.",
    );
    expect(stoppedMessage(false, "The disk is full.")).toBe(
      "Part of the recording may not have been saved (The disk is full). Check the Offrecord app.",
    );
    expect(stoppedMessage(false)).toBe(
      "Part of the recording may not have been saved. Check the Offrecord app.",
    );
  });

  it("keeps the error of a saved recording as it is", () => {
    expect(stoppedMessage(true, "The call ended.")).toBe("The call ended.");
    expect(stoppedMessage(true)).toBeUndefined();
  });
});
