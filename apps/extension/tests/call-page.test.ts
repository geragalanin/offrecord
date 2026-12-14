import { describe, expect, it, vi } from "vitest";
import { cardView, pillFor, pillView } from "@/entrypoints/calls.content/view";
import type { RecorderState, StartHint } from "@/lib/messages";

const TAB = 7;
const inCall = { inCall: true, muted: false };
const left = { inCall: false, muted: null };
const recording: RecorderState = {
  status: "recording",
  tabId: TAB,
  startedAt: 1000,
  micCaptured: true,
};

describe("the pill on a call page", () => {
  it("offers to record only in a call", () => {
    expect(pillFor(inCall, { status: "idle" }, TAB, false)).toEqual({ kind: "record" });
    expect(pillFor(left, { status: "idle" }, TAB, false)).toBeNull();
  });

  it("follows a recording from the first moment to Saved, also after the call", () => {
    const at = (status: RecorderState["status"]) => ({ ...recording, status });
    expect(pillFor(inCall, at("starting"), TAB, false)).toEqual({
      kind: "note",
      text: "Starting…",
    });
    expect(pillFor(inCall, recording, TAB, false)).toEqual({
      kind: "recording",
      startedAt: 1000,
      micOff: false,
    });
    expect(pillFor(left, at("stopping"), TAB, false)).toEqual({ kind: "note", text: "Saving…" });
    expect(pillFor(left, { status: "idle" }, TAB, true)).toEqual({ kind: "note", text: "Saved" });
  });

  it("says when the user's voice is not recorded, whatever the reason", () => {
    const micOff = (call: typeof inCall | typeof left, state: RecorderState) =>
      pillFor(call, state, TAB, false);
    expect(micOff({ inCall: true, muted: true }, recording)).toMatchObject({ micOff: true });
    expect(micOff({ inCall: true, muted: null }, recording)).toMatchObject({ micOff: true });
    expect(micOff(inCall, { ...recording, micCaptured: false })).toMatchObject({ micOff: true });
  });

  it("stays away while another tab is recorded", () => {
    expect(pillFor(inCall, { ...recording, tabId: 8 }, TAB, false)).toBeNull();
  });

  it("starts and stops", () => {
    const actions = { record: vi.fn(), stop: vi.fn() };
    pillView({ kind: "record" }, false, actions).el.click();
    expect(actions.record).toHaveBeenCalledOnce();
    const { el, clock } = pillView(
      { kind: "recording", startedAt: 0, micOff: false },
      false,
      actions,
    );
    el.querySelector("button")?.click();
    expect(actions.stop).toHaveBeenCalledOnce();
    expect(el.contains(clock ?? null)).toBe(true);
  });
});

describe("the card above the pill", () => {
  const text = (hint: StartHint) => {
    const el = cardView({ kind: "hint", hint }, () => {});
    return [".card-title", ".card-text"].map((part) => el.querySelector(part)?.textContent);
  };

  it("tells how to start from outside the page", () => {
    expect(text({ shortcut: "⌥⇧R", pinned: true })).toEqual([
      "Press ⌥⇧R to record",
      "Or click the Offrecord icon in the toolbar.",
    ]);
    expect(text({ shortcut: "Alt+Shift+R", pinned: false })).toEqual([
      "Press Alt+Shift+R to record",
      "Or click the puzzle icon in the toolbar, then Offrecord.",
    ]);
  });

  it("leaves the shortcut out when there is none", () => {
    expect(text({ shortcut: null, pinned: true })).toEqual([
      "Start from the toolbar",
      "Click the Offrecord icon in the toolbar.",
    ]);
  });

  it("has a button to close an error", () => {
    const close = vi.fn();
    const el = cardView({ kind: "error", text: "The recording was interrupted." }, close);
    expect(el.textContent).toBe("The recording was interrupted.");
    el.querySelector("button")?.click();
    expect(close).toHaveBeenCalledOnce();
  });
});
