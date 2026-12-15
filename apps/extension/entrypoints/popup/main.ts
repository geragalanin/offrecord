import "./style.css";
import { h } from "@/lib/dom";
import { type IconName, icon } from "@/lib/icons";
import { formatDuration, LANGUAGES } from "@/lib/media";
import {
  type BackgroundRequest,
  DEFAULT_OPTIONS,
  defaultMode,
  type HostStatus,
  type PageMessage,
  type RecorderState,
  type RecordOptions,
  type StartResult,
  type StateReply,
} from "@/lib/messages";
import { platformForUrl } from "@/lib/platforms";
import { toggleShortcut } from "@/lib/shortcut";

const app = document.getElementById("app") as HTMLElement;

function send<T>(msg: BackgroundRequest): Promise<T> {
  return browser.runtime.sendMessage(msg) as Promise<T>;
}

let state: RecorderState = { status: "idle" };
let host: HostStatus | null = null;
let micPermission: PermissionState | "unknown" = "unknown";
let options: RecordOptions = DEFAULT_OPTIONS;
/** The user picked video or audio here; the app's default no longer applies. */
let modeChosen = false;
let tab: Browser.tabs.Tab | undefined;
let shortcut: string | null = null;
/** The call page answers, so it shows the recording itself. */
let onPage = false;
/** It doesn't: Offrecord was installed or updated after the page was opened. */
let pageSilent = false;
let error: string | null = null;
let asking = false;

/** "Last recording saved" is news for this long, about what processing a call takes. */
const SAVED_NEWS_MS = 2 * 60_000;

function saveOptions(changes: Partial<RecordOptions>): void {
  options = { ...options, ...changes };
  // The button on the call page and the shortcut use them without asking.
  void browser.storage.local.set({ options });
}

function statusLine(): HTMLElement {
  if (!host) return h("div", { class: "status" }, h("span", { class: "dot" }), "Checking…");
  if (!host.ok) {
    return h("div", { class: "status bad" }, h("span", { class: "dot" }), "App not connected");
  }
  return h("div", { class: "status ok" }, h("span", { class: "dot" }), "Connected");
}

function recordingCard(): HTMLElement {
  const elapsed = formatDuration(Date.now() - (state.startedAt ?? Date.now()));
  const label =
    state.status === "stopping"
      ? "Saving…"
      : state.tabId === tab?.id
        ? "Recording"
        : "Recording another tab";
  return h(
    "section",
    { class: "start" },
    h(
      "div",
      { class: "settings" },
      h(
        "div",
        { class: "row recording" },
        h("span", { class: `rec-dot${state.status === "recording" ? " live" : ""}` }),
        h("span", { class: "row-text" }, h("span", { class: "row-label" }, label)),
        state.status === "recording" ? h("span", { class: "timer" }, elapsed) : null,
      ),
      state.micCaptured === false
        ? h(
            "div",
            { class: "row" },
            icon("mic-off"),
            h("span", { class: "row-hint" }, "Your microphone is not part of this recording."),
          )
        : null,
    ),
    h(
      "button",
      {
        class: "primary",
        type: "button",
        disabled: state.status !== "recording",
        onclick: () => void send({ type: "stop", reason: "user" }),
      },
      h("span", { class: "stop-glyph" }),
      "Stop recording",
    ),
  );
}

async function start(): Promise<void> {
  if (tab?.id === undefined) return;
  asking = true;
  error = null;
  render();
  const result = await send<StartResult>({ type: "start", tabId: tab.id, options });
  asking = false;
  if (result.ok && onPage) window.close();
  if (!result.ok) showError(result.message);
  render();
}

/** Shows the last error once: the next time the popup opens it is old news. */
function showError(message: string): void {
  error = message;
  void send({ type: "error-seen" });
}

function startCard(): HTMLElement {
  const platform = platformForUrl(tab?.url);
  const segment = (mode: RecordOptions["mode"], glyph: IconName, label: string) =>
    h(
      "button",
      {
        class: `segment${options.mode === mode ? " active" : ""}`,
        type: "button",
        "aria-pressed": String(options.mode === mode),
        onclick: () => {
          options = { ...options, mode };
          modeChosen = true;
          render();
        },
      },
      icon(glyph),
      label,
    );
  const starting = asking || state.status === "starting";
  const canStart = Boolean(host?.ok && host.libraryConfigured) && !starting;
  return h(
    "section",
    { class: "start" },
    h(
      "p",
      { class: "intro" },
      platform ? `Record this ${platform.name} call.` : "Record the audio and video of this tab.",
    ),
    h(
      "div",
      { class: "segments", role: "group", "aria-label": "What to record" },
      segment("video", "video", "Video + audio"),
      segment("audio", "audio-lines", "Audio only"),
    ),
    h(
      "div",
      { class: "settings" },
      h(
        "label",
        { class: "row" },
        icon("mic"),
        h(
          "span",
          { class: "row-text" },
          h("span", { class: "row-label" }, "Include my microphone"),
          options.mic
            ? h(
                "span",
                { class: "row-hint" },
                platform
                  ? `Recorded only while you're unmuted in ${platform.short}.`
                  : "Recorded the whole time: Offrecord can't see this site's mute button.",
              )
            : null,
        ),
        h("input", {
          class: "switch",
          type: "checkbox",
          role: "switch",
          checked: options.mic,
          onchange: (e) => {
            saveOptions({ mic: (e.target as HTMLInputElement).checked });
            render();
          },
        }),
      ),
      h(
        "label",
        { class: "row" },
        icon("languages"),
        h("span", { class: "row-text" }, h("span", { class: "row-label" }, "Language")),
        h(
          "span",
          { class: "select" },
          h(
            "select",
            {
              onchange: (e) => {
                const v = (e.target as HTMLSelectElement).value;
                saveOptions({ language: v === "auto" ? null : v });
              },
            },
            ...LANGUAGES.map(([code, label]) =>
              h("option", { value: code, selected: (options.language ?? "auto") === code }, label),
            ),
          ),
          icon("chevron-down"),
        ),
      ),
    ),
    h(
      "button",
      { class: "primary", type: "button", disabled: !canStart, onclick: () => void start() },
      h("span", { class: "rec-dot" }),
      starting ? "Starting…" : "Start recording",
      // The shortcut records what is set for the service, not what was picked here.
      shortcut && !starting && !modeChosen ? h("kbd", {}, shortcut) : null,
    ),
  );
}

function setupNotices(): (HTMLElement | null)[] {
  const out: (HTMLElement | null)[] = [];
  if (host && !host.ok) {
    out.push(
      h(
        "div",
        { class: "notice error" },
        "Can't reach the Offrecord app. Install it and open it once, then reopen this popup.",
      ),
    );
  } else if (host?.ok && !host.libraryConfigured) {
    out.push(h("div", { class: "notice error" }, "Choose a library folder in the Offrecord app."));
  }
  if (pageSilent && state.status === "idle") {
    out.push(
      h(
        "div",
        { class: "notice" },
        "Reload the call page first. Offrecord can't read it yet, so it would miss your voice and the end of the call.",
      ),
    );
  }
  if (options.mic && micPermission !== "granted" && micPermission !== "unknown") {
    out.push(
      h(
        "div",
        { class: "notice" },
        "Microphone access is needed to record your voice. ",
        h("a", { href: "#", onclick: () => void send({ type: "open-setup" }) }, "Allow microphone"),
      ),
    );
  }
  return out;
}

function render(): void {
  const recording = state.status === "recording" || state.status === "stopping";
  const savedNow = Date.now() - (state.lastSavedAt ?? 0) < SAVED_NEWS_MS;
  const children: (HTMLElement | null)[] = [
    h("div", { class: "header" }, h("div", { class: "brand" }, "Offrecord"), statusLine()),
    ...setupNotices(),
    error ? h("div", { class: "notice error" }, error) : null,
    !recording && !error && savedNow
      ? h("div", { class: "notice" }, "Last recording saved. The Offrecord app is processing it.")
      : null,
    recording ? recordingCard() : startCard(),
  ];
  app.replaceChildren(...children.filter((c): c is HTMLElement => c !== null));
}

function setState(next: RecorderState): void {
  state = next;
  if (state.status !== "idle") error = null;
  else if (state.error) showError(state.error);
}

browser.runtime.onMessage.addListener((msg: PageMessage) => {
  if (msg?.type === "state") {
    setState(msg.state);
    render();
  }
});

/** Tells the call page that its hint on how to get here has done its job. */
async function greetPage(tabId: number): Promise<void> {
  const message: PageMessage = { type: "popup-opened" };
  onPage = await browser.tabs.sendMessage(tabId, message).then(Boolean, () => false);
}

async function init(): Promise<void> {
  [tab] = await browser.tabs.query({ active: true, currentWindow: true });
  const callTab = platformForUrl(tab?.url) ? tab?.id : undefined;
  const greeted = callTab === undefined ? undefined : greetPage(callTab);
  const stored = await browser.storage.local.get("options");
  options = { ...DEFAULT_OPTIONS, ...(stored.options as Partial<RecordOptions> | undefined) };
  shortcut = await toggleShortcut();
  setState((await send<StateReply>({ type: "get-state" })).state);
  render();
  try {
    micPermission = (await navigator.permissions.query({ name: "microphone" as PermissionName }))
      .state;
  } catch {
    micPermission = "unknown";
  }
  host = await send<HostStatus>({ type: "host-status" });
  if (!modeChosen) {
    const service = platformForUrl(tab?.url)?.id ?? "browser-tab";
    options = { ...options, mode: defaultMode(host, service, options.mode) };
  }
  render();
  // Only the timer needs ticking; re-rendering an idle popup would close an
  // open language list every second.
  setInterval(() => {
    if (state.status === "recording") render();
  }, 1000);
  await greeted;
  // A page that is still loading answers later, one without our script never.
  while (callTab !== undefined && !onPage) {
    await new Promise((resolve) => setTimeout(resolve, 1000));
    await greetPage(callTab);
    const silent = !onPage && (await browser.tabs.get(callTab)).status === "complete";
    if (silent === pageSilent) continue;
    pageSilent = silent;
    render();
  }
}

void init();
