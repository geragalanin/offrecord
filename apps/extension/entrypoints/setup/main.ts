import "./style.css";
import { h } from "@/lib/dom";
import { toggleShortcut } from "@/lib/shortcut";

const app = document.getElementById("app") as HTMLElement;
let micState: PermissionState | "unknown" = "unknown";
let micError: string | null = null;
let shortcut: string | null = null;

async function allowMicrophone(): Promise<void> {
  micError = null;
  try {
    const stream = await navigator.mediaDevices.getUserMedia({ audio: true });
    for (const track of stream.getTracks()) track.stop();
    micState = "granted";
  } catch (e) {
    micError =
      e instanceof DOMException && e.name === "NotAllowedError"
        ? "Microphone access was blocked. Allow it in Chrome's site settings for this extension."
        : String(e);
  }
  render();
}

function render(): void {
  app.replaceChildren(
    h("h1", {}, "Set up Offrecord"),
    h(
      "p",
      { class: "lead" },
      "Offrecord records your Google Meet and Microsoft Teams calls to a folder on your computer. Nothing is uploaded unless you choose a transcription provider in the app.",
    ),
    h(
      "ol",
      {},
      h(
        "li",
        {},
        h("strong", {}, "1. Allow the microphone"),
        h(
          "p",
          {},
          "So your own voice is part of the recording. In Meet and Teams it is recorded only while you are unmuted.",
        ),
        micState === "granted"
          ? null
          : h(
              "p",
              {},
              "When Chrome asks, choose “Allow while visiting the site”. The site is Offrecord itself, so that covers every call, and Chrome won't ask again.",
            ),
        micState === "granted"
          ? h("div", { class: "ok" }, "Microphone allowed")
          : h(
              "button",
              { type: "button", onclick: () => void allowMicrophone() },
              "Allow microphone",
            ),
        micError ? h("div", { class: "error" }, micError) : null,
      ),
      h(
        "li",
        {},
        h("strong", {}, "2. Pin the extension"),
        h(
          "p",
          {},
          `Click the puzzle icon in Chrome's toolbar and pin Offrecord. Chrome lets it record a tab only after you click its icon there${shortcut ? ` or press ${shortcut}` : ""}.`,
        ),
      ),
      h(
        "li",
        {},
        h("strong", {}, "3. Open the Offrecord app"),
        h(
          "p",
          {},
          "Choose where recordings are saved and add your transcription key. The app finishes each recording after the call.",
        ),
      ),
    ),
  );
}

async function init(): Promise<void> {
  try {
    micState = (await navigator.permissions.query({ name: "microphone" as PermissionName })).state;
  } catch {
    micState = "unknown";
  }
  shortcut = await toggleShortcut();
  render();
}

void init();
