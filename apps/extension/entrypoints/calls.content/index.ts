import "./style.css";
import type { Participant } from "@offrecord/protocol";
import { h } from "@/lib/dom";
import { formatDuration, LANGUAGES } from "@/lib/media";
import {
  type BackgroundRequest,
  type CallState,
  DEFAULT_OPTIONS,
  defaultMode,
  type HostStatus,
  type RecorderState,
  type RecordOptions,
  type StartResult,
  type StateReply,
} from "@/lib/messages";
import { CALL_PAGE_MATCHES, platformForUrl } from "@/lib/platforms";

const POLL_MS = 1000;
const PARTICIPANTS_EVERY_MS = 5000;

function send<T>(msg: BackgroundRequest): Promise<T> {
  return browser.runtime.sendMessage(msg) as Promise<T>;
}

export default defineContentScript({
  matches: CALL_PAGE_MATCHES,
  cssInjectionMode: "ui",
  async main(ctx) {
    const found = platformForUrl(location.href);
    if (!found) return;
    const platform = found;
    let call: CallState = platform.readState();
    const initial = await send<StateReply>({ type: "get-state" });
    let recorder: RecorderState = initial?.state ?? { status: "idle" };
    const ownTabId = initial?.tabId;
    let myTabRecording = false;
    let options: RecordOptions = DEFAULT_OPTIONS;
    /** The user picked video or audio on this page; the app's default no longer applies. */
    let modeChosen = false;
    let defaultAsked = false;
    let popoverOpen = false;
    let notice: string | null = null;
    let busy = false;
    let lastParticipants = "";

    const stored = await browser.storage.local.get("options");
    options = { ...DEFAULT_OPTIONS, ...(stored.options as Partial<RecordOptions> | undefined) };

    const ui = await createShadowRootUi(ctx, {
      name: "offrecord-recorder",
      position: "inline",
      anchor: "body",
      append: "last",
      onMount(container) {
        const root = h("div", { class: "root", "data-platform": platform.id });
        container.append(root);
        return root;
      },
    });
    ui.mount();
    const root = ui.mounted as HTMLDivElement;

    /** Preselects the app's choice for this service (Settings → Calls). */
    async function loadDefaultMode(): Promise<void> {
      const host = await send<HostStatus>({ type: "host-status" }).catch(() => null);
      if (modeChosen || !host) return;
      const mode = defaultMode(host, platform.id, options.mode);
      if (mode !== options.mode) {
        options = { ...options, mode };
        render();
      }
    }

    async function startRecording(): Promise<void> {
      busy = true;
      notice = null;
      render();
      await browser.storage.local.set({ options });
      const result = await send<StartResult>({ type: "start", options });
      busy = false;
      if (result.ok) {
        popoverOpen = false;
      } else {
        notice =
          result.code === "needs-invocation"
            ? `${result.message} Click it, then press Start (or press ⌥⇧R to start at once).`
            : result.message;
      }
      render();
    }

    function renderPopover(): HTMLElement {
      const segment = (mode: RecordOptions["mode"], label: string) =>
        h(
          "button",
          {
            class: `segment${options.mode === mode ? " active" : ""}`,
            type: "button",
            onclick: () => {
              options = { ...options, mode };
              modeChosen = true;
              render();
            },
          },
          label,
        );
      const language = h(
        "select",
        {
          class: "select",
          "aria-label": "Transcription language",
          onchange: (e) => {
            const v = (e.target as HTMLSelectElement).value;
            options = { ...options, language: v === "auto" ? null : v };
          },
        },
        ...LANGUAGES.map(([code, label]) =>
          h("option", { value: code, selected: (options.language ?? "auto") === code }, label),
        ),
      );
      const mic = h("input", {
        type: "checkbox",
        checked: options.mic,
        onchange: (e) => {
          options = { ...options, mic: (e.target as HTMLInputElement).checked };
        },
      });
      return h(
        "div",
        { class: "popover", role: "dialog", "aria-label": "Record this call" },
        h("div", { class: "popover-title" }, "Record this call"),
        h(
          "div",
          { class: "segments" },
          segment("video", "Video + audio"),
          segment("audio", "Audio only"),
        ),
        h("label", { class: "check" }, mic, "Include my microphone"),
        h("div", { class: "hint" }, `Recorded only while you're unmuted in ${platform.short}.`),
        h("label", { class: "field" }, h("span", {}, "Language"), language),
        notice ? h("div", { class: "notice" }, notice) : null,
        h(
          "button",
          {
            class: "primary",
            type: "button",
            disabled: busy,
            onclick: () => void startRecording(),
          },
          busy ? "Starting…" : "Start recording",
        ),
        h("div", { class: "footer" }, "Saved to your Offrecord library on this computer."),
      );
    }

    function render(): void {
      myTabRecording = recorder.status !== "idle" && recorder.tabId === ownTabId;
      const otherTab = recorder.status !== "idle" && !myTabRecording;
      const visible = (call.inCall || myTabRecording) && !otherTab;
      root.replaceChildren();
      root.hidden = !visible;
      if (!visible) return;

      if (myTabRecording && recorder.status === "recording") {
        const elapsed = formatDuration(Date.now() - (recorder.startedAt ?? Date.now()));
        root.append(
          h(
            "div",
            { class: "pill recording", role: "status" },
            h("span", { class: "dot live" }),
            h("span", { class: "timer" }, elapsed),
            call.muted !== false && recorder.micCaptured
              ? h(
                  "span",
                  { class: "muted-tag", title: "Your microphone is not recorded" },
                  "mic off",
                )
              : null,
            h(
              "button",
              {
                class: "stop",
                type: "button",
                onclick: () => void send({ type: "stop", reason: "user" }),
              },
              "Stop",
            ),
          ),
        );
        return;
      }
      if (myTabRecording) {
        root.append(
          h(
            "div",
            { class: "pill" },
            h("span", { class: "dot" }),
            recorder.status === "stopping" ? "Saving…" : "Starting…",
          ),
        );
        return;
      }
      if (popoverOpen) root.append(renderPopover());
      root.append(
        h(
          "button",
          {
            class: "pill",
            type: "button",
            "aria-expanded": popoverOpen ? "true" : "false",
            onclick: () => {
              popoverOpen = !popoverOpen;
              notice = recorder.error ?? null;
              // Settings may have changed since the page loaded.
              if (popoverOpen) void loadDefaultMode();
              render();
            },
          },
          h("span", { class: "dot" }),
          "Record",
        ),
      );
    }

    browser.runtime.onMessage.addListener((msg) => {
      if (msg?.type === "state") {
        recorder = msg.state as RecorderState;
        render();
      }
    });

    let lastCall = "";
    let lastParticipantsAt = 0;
    const tick = () => {
      call = platform.readState();
      if (call.inCall && !defaultAsked) {
        defaultAsked = true;
        void loadDefaultMode();
      }
      const serialized = JSON.stringify(call);
      if (serialized !== lastCall) {
        lastCall = serialized;
        void send({ type: "call-state", state: call });
      }
      const now = Date.now();
      if (myTabRecording && now - lastParticipantsAt >= PARTICIPANTS_EVERY_MS) {
        lastParticipantsAt = now;
        const participants: Participant[] = platform.readParticipants();
        const key = JSON.stringify(participants);
        if (participants.length && key !== lastParticipants) {
          lastParticipants = key;
          void send({ type: "hint", event: { kind: "participants", t: now, participants } });
        }
      }
      render();
    };
    tick();
    ctx.setInterval(tick, POLL_MS);
  },
});
