import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { MeetingTitle } from "./MeetingTitle";

const { renameMeeting } = vi.hoisted(() => ({
  renameMeeting: vi.fn((_id: string, _title: string) => Promise.resolve()),
}));
vi.mock("../lib/api", () => ({
  api: { renameMeeting },
  errorText: (e: unknown) => String(e),
}));

const onError = vi.fn();
const view = (title: string) => <MeetingTitle meetingId="m1" title={title} onError={onError} />;
const shown = () => screen.getByTitle("Rename");
const field = () => screen.getByRole("textbox", { name: "Title" }) as HTMLTextAreaElement;
/** A mouse click by default; `detail: 0` is a click from Enter or Space. */
const open = (detail = 1) => fireEvent.click(shown(), { detail });
const type = (value: string) => fireEvent.change(field(), { target: { value } });

beforeEach(() => {
  renameMeeting.mockClear();
  onError.mockClear();
  vi.spyOn(document, "hasFocus").mockReturnValue(true);
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe("MeetingTitle", () => {
  it("opens on the same text, all of it selected", () => {
    render(view("Weekly sync"));
    open();
    expect(field().value).toBe("Weekly sync");
    expect(document.activeElement).toBe(field());
    expect([field().selectionStart, field().selectionEnd]).toEqual([0, 11]);
  });

  it("saves a change on Enter and shows it at once", () => {
    render(view("Weekly sync"));
    open();
    type("  Sync with Acme ");
    fireEvent.keyDown(field(), { key: "Enter" });
    expect(renameMeeting).toHaveBeenCalledExactlyOnceWith("m1", "Sync with Acme");
    expect(shown().textContent).toBe("Sync with Acme");
  });

  it("keeps the title on Escape, when nothing changed or when emptied", () => {
    render(view("Weekly sync"));
    open();
    type("Something else");
    fireEvent.keyDown(field(), { key: "Escape" });
    open();
    fireEvent.keyDown(field(), { key: "Enter" });
    open();
    type("   ");
    fireEvent.keyDown(field(), { key: "Enter" });
    expect(renameMeeting).not.toHaveBeenCalled();
    expect(shown().textContent).toBe("Weekly sync");
  });

  it("leaves the Enter that ends a composition to the input method", () => {
    render(view("Weekly sync"));
    open();
    type("会議");
    fireEvent.keyDown(field(), { key: "Enter", isComposing: true });
    // Safari: after compositionend, with keyCode 229.
    fireEvent.keyDown(field(), { key: "Enter", keyCode: 229 });
    expect(field().value).toBe("会議");
    expect(renameMeeting).not.toHaveBeenCalled();
  });

  it("saves on blur, but stays open while another app is in front", () => {
    render(view("Weekly sync"));
    open();
    type("Sync with Acme");
    vi.mocked(document.hasFocus).mockReturnValue(false);
    fireEvent.blur(field());
    expect(field().value).toBe("Sync with Acme");
    vi.mocked(document.hasFocus).mockReturnValue(true);
    fireEvent.blur(field());
    expect(renameMeeting).toHaveBeenCalledExactlyOnceWith("m1", "Sync with Acme");
  });

  it("leaves alone a title that changed while the field was open untouched", () => {
    const { rerender } = render(view("Microsoft Teams call"));
    open();
    rerender(view("Onboarding review"));
    fireEvent.blur(field());
    expect(renameMeeting).not.toHaveBeenCalled();
    expect(shown().textContent).toBe("Onboarding review");
  });

  it("saves what was typed when the page goes away without a blur", () => {
    const { unmount } = render(view("Weekly sync"));
    open();
    type("Sync with Acme");
    unmount();
    expect(renameMeeting).toHaveBeenCalledExactlyOnceWith("m1", "Sync with Acme");
  });

  it("gives focus back to the title only when the keyboard opened it", () => {
    render(view("Weekly sync"));
    open(0);
    fireEvent.keyDown(field(), { key: "Escape" });
    expect(document.activeElement).toBe(shown());
    open(1);
    fireEvent.keyDown(field(), { key: "Escape" });
    expect(document.activeElement).not.toBe(shown());
  });

  it("shows the saved title until the meeting reloads, then follows the meeting", () => {
    const { rerender } = render(view("Weekly sync"));
    open();
    type("Sync with Acme");
    fireEvent.keyDown(field(), { key: "Enter" });
    rerender(view("Sync with Acme"));
    expect(shown().textContent).toBe("Sync with Acme");
    rerender(view("Weekly sync"));
    expect(shown().textContent).toBe("Weekly sync");
  });

  it("brings the old title back when saving fails", async () => {
    renameMeeting.mockRejectedValueOnce("No space left on device");
    render(view("Weekly sync"));
    open();
    type("Sync with Acme");
    fireEvent.keyDown(field(), { key: "Enter" });
    await act(async () => {});
    expect(onError).toHaveBeenCalledWith("No space left on device");
    expect(shown().textContent).toBe("Weekly sync");
  });

  it("turns pasted line breaks into spaces and keeps the caret after the paste", () => {
    render(view("Weekly sync"));
    open();
    const el = field();
    // As a paste leaves the field: the text in, the caret after the pasted part.
    Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")?.set?.call(
      el,
      "Weekly big\nteam sync",
    );
    el.setSelectionRange(15, 15);
    fireEvent.input(el);
    expect(el.value).toBe("Weekly big team sync");
    expect(el.selectionStart).toBe(15);
  });
});
