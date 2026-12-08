import { describe, expect, it } from "vitest";
import { captureErrorMessage, isTabInUse, TAB_IN_USE_MESSAGE } from "@/lib/errors";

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
