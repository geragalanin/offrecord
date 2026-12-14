import { h } from "@/lib/dom";
import { icon, logo } from "@/lib/icons";
import type { CallState, RecorderState, StartHint } from "@/lib/messages";

/** What the pill in the corner of the call page says. */
export type Pill =
  | { kind: "record" }
  | { kind: "recording"; startedAt: number; micOff: boolean }
  | { kind: "note"; text: string };

/** What stands above the pill: how to start the first time, or a problem. */
export type Card = { kind: "hint"; hint: StartHint } | { kind: "error"; text: string };

/** The pill for the page in tab `ownTabId`, or `null` when there is nothing to show. */
export function pillFor(
  call: Pick<CallState, "inCall" | "muted">,
  recorder: RecorderState,
  ownTabId: number | undefined,
  justSaved: boolean,
): Pill | null {
  if (recorder.status === "idle") {
    if (justSaved) return { kind: "note", text: "Saved" };
    return call.inCall ? { kind: "record" } : null;
  }
  // One recording at a time: with another tab recorded, there is nothing to press here.
  if (recorder.tabId !== ownTabId) return null;
  switch (recorder.status) {
    case "starting":
      return { kind: "note", text: "Starting…" };
    case "stopping":
      return { kind: "note", text: "Saving…" };
    case "recording":
      return {
        kind: "recording",
        startedAt: recorder.startedAt ?? Date.now(),
        micOff: !recorder.micCaptured || call.muted !== false,
      };
  }
}

/** The end of the browser's toolbar with the way to the extension's icon. */
function toolbarPicture(pinned: boolean): HTMLElement {
  const pointer = () => h("span", { class: "pointer" }, icon("mouse-pointer"));
  return h(
    "div",
    { class: "picture", "aria-hidden": "true" },
    h(
      "div",
      { class: "toolbar" },
      h("span", { class: "address" }, icon("star")),
      pinned ? h("span", { class: "tool target" }, logo(), pointer()) : null,
      h("span", { class: `tool${pinned ? "" : " open"}` }, icon("puzzle")),
      h("span", { class: "avatar" }),
      h("span", { class: "tool" }, icon("ellipsis-vertical")),
    ),
    pinned
      ? null
      : h(
          "div",
          { class: "menu" },
          h("span", { class: "menu-item" }, logo(), "Offrecord", icon("pin"), pointer()),
        ),
  );
}

export function cardView(card: Card, close: () => void): HTMLElement {
  if (card.kind === "error") {
    return h(
      "div",
      { class: "card error" },
      h("div", { class: "card-text", role: "alert" }, card.text),
      h(
        "button",
        { class: "close", type: "button", "aria-label": "Close", onclick: close },
        icon("x"),
      ),
    );
  }
  const { shortcut, pinned } = card.hint;
  const target = pinned
    ? "the Offrecord icon in the toolbar"
    : "the puzzle icon in the toolbar, then Offrecord";
  return h(
    "div",
    { class: "card", role: "status" },
    shortcut
      ? h("div", { class: "card-title" }, "Press ", h("kbd", {}, shortcut), " to record")
      : h("div", { class: "card-title" }, "Start from the toolbar"),
    h("div", { class: "card-text" }, `${shortcut ? "Or click" : "Click"} ${target}.`),
    toolbarPicture(pinned),
  );
}

export interface PillActions {
  record: () => void;
  stop: () => void;
}

/** `clock` is the element whose text follows the running time. */
export function pillView(
  pill: Pill,
  expanded: boolean,
  actions: PillActions,
): { el: HTMLElement; clock?: HTMLElement } {
  switch (pill.kind) {
    case "record":
      return {
        el: h(
          "button",
          {
            class: "pill",
            type: "button",
            "aria-expanded": String(expanded),
            onclick: actions.record,
          },
          h("span", { class: "dot" }),
          "Record",
        ),
      };
    case "note":
      return {
        el: h("div", { class: "pill", role: "status" }, h("span", { class: "dot" }), pill.text),
      };
    case "recording": {
      const clock = h("span", { class: "timer" });
      return {
        clock,
        el: h(
          "div",
          { class: "pill recording" },
          h("span", { class: "dot live" }),
          clock,
          pill.micOff
            ? h("span", { class: "muted-tag", title: "Your microphone is not recorded" }, "mic off")
            : null,
          h("button", { class: "stop", type: "button", onclick: actions.stop }, "Stop"),
        ),
      };
    }
  }
}
