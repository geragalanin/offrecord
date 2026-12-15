import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { fakeBrowser } from "wxt/testing/fake-browser";
import background from "@/entrypoints/background";
import type {
  BackgroundRequest,
  CallState,
  OffscreenCommand,
  PageMessage,
  RecorderState,
  RecordOptions,
  StartResult,
  StateReply,
} from "@/lib/messages";

const TAB = 7;
const MEET = "https://meet.google.com/abc-defg-hij";
const NOT_INVOKED =
  "Extension has not been invoked for the current page (see activeTab permission). Chrome pages cannot be captured.";
const picked: RecordOptions = { mode: "video", mic: true, language: null };
const call: CallState = {
  platform: "google-meet",
  inCall: true,
  muted: true,
  title: "Weekly sync",
  code: "abc-defg-hij",
  url: MEET,
};

const getMediaStreamId = vi.fn();
/** What the recorder in the offscreen document was told. */
let commands: OffscreenCommand[];
/** Runs while the recorder is starting. */
let whileStarting: () => unknown;
let host: Record<string, unknown>;
/** `null` once the tab is closed. */
let tabUrl: string | null;
let popupOpen: boolean;
/** What the call page answers when it is asked; `undefined` once the tab has left it. */
let page: CallState | undefined;
let pressShortcut: (command: string, tab: { id: number }) => Promise<void>;

/** Asks the way a page in `tabId` does, or the popup without one. */
function ask<T>(message: BackgroundRequest, tabId?: number): Promise<T> {
  const sender = tabId === undefined ? {} : { tab: { id: tabId } };
  return new Promise((resolve) => {
    void fakeBrowser.runtime.onMessage.trigger(message, sender as never, resolve as never);
  });
}

const state = async (): Promise<RecorderState> =>
  (await ask<StateReply>({ type: "get-state" })).state;
const started = () => commands.filter((c) => c.type === "start");

beforeEach(async () => {
  fakeBrowser.reset();
  commands = [];
  whileStarting = () => {};
  host = { library_configured: true };
  tabUrl = MEET;
  popupOpen = false;
  page = call;
  let offscreen = false;
  getMediaStreamId.mockReset().mockResolvedValue("stream");

  const event = () => ({ addListener: vi.fn() });
  Object.assign(fakeBrowser.runtime, {
    getManifest: () => ({ version: "1.0.0" }),
    onConnect: event(),
    ContextType: { POPUP: "POPUP", OFFSCREEN_DOCUMENT: "OFFSCREEN_DOCUMENT" },
    getContexts: async ({ contextTypes }: { contextTypes: string[] }) =>
      (contextTypes[0] === "POPUP" ? popupOpen : offscreen) ? [{}] : [],
    // The native host, as far as its answer to "status" goes.
    connectNative: () => {
      let answer: (message: unknown) => void = () => {};
      return {
        onMessage: { addListener: (listener: typeof answer) => (answer = listener) },
        onDisconnect: event(),
        disconnect: () => {},
        postMessage: () => queueMicrotask(() => answer({ type: "status", ...host })),
      };
    },
  });
  Object.assign(fakeBrowser, {
    tabCapture: { getMediaStreamId },
    action: { getUserSettings: async () => ({ isOnToolbar: false }) },
    commands: {
      getAll: async () => [{ name: "toggle-recording", shortcut: "⌥⇧R" }],
      onCommand: { addListener: (listener: typeof pressShortcut) => (pressShortcut = listener) },
    },
    offscreen: {
      Reason: { USER_MEDIA: "USER_MEDIA" },
      createDocument: async () => {
        offscreen = true;
      },
      closeDocument: async () => {
        offscreen = false;
      },
    },
  });
  Object.assign(fakeBrowser.tabs, {
    get: async (id: number) => {
      if (tabUrl === null) throw new Error(`No tab with id: ${id}.`);
      return { id, url: tabUrl, title: "A page" };
    },
    query: async () => [{ id: TAB }],
    sendMessage: async (_id: number, message: PageMessage) => {
      if (!page) throw new Error("Could not establish connection. Receiving end does not exist.");
      return message.type === "still-there" ? page : undefined;
    },
  });

  background.main();
  fakeBrowser.runtime.onMessage.addListener((message, _sender, sendResponse) => {
    if (message?.target !== "offscreen") return;
    commands.push(message);
    if (message.type !== "start") return;
    void Promise.resolve(whileStarting()).then(() =>
      sendResponse({ ok: true, startedAt: 1000, micCaptured: true }),
    );
    return true;
  });
});

describe("starting a recording", () => {
  it("tells the call page how to start while Chrome has not seen a click on the icon", async () => {
    getMediaStreamId.mockRejectedValue(new Error(NOT_INVOKED));
    expect(await ask<StartResult>({ type: "start" }, TAB)).toMatchObject({
      ok: false,
      code: "needs-invocation",
      hint: { shortcut: "⌥⇧R", pinned: false },
    });
    expect(await state()).toEqual({ status: "idle" });
  });

  it("uses the last choices and the service's mode where there is no picker", async () => {
    await fakeBrowser.storage.local.set({ options: { mode: "video", mic: false, language: "ru" } });
    host.modes = { "google-meet": "audio" };
    expect(await ask<StartResult>({ type: "start" }, TAB)).toEqual({ ok: true });
    expect(started()).toMatchObject([{ options: { mode: "audio", mic: false, language: "ru" } }]);
    expect(await state()).toMatchObject({ status: "recording", tabId: TAB, mode: "audio" });
  });

  it("uses what was picked in the popup", async () => {
    host.modes = { "google-meet": "audio" };
    await ask<StartResult>({ type: "start", tabId: TAB, options: picked });
    expect(started()).toMatchObject([{ options: picked }]);
  });

  it("makes one recording of a double click and an impatient key press", async () => {
    const results = await Promise.all([
      ask<StartResult>({ type: "start" }, TAB),
      ask<StartResult>({ type: "start" }, TAB),
      pressShortcut("toggle-recording", { id: TAB }),
    ]);
    expect(results.slice(0, 2)).toMatchObject([{ ok: true }, { ok: false, code: "busy" }]);
    expect(started()).toHaveLength(1);
    expect(await state()).toMatchObject({ status: "recording", tabId: TAB });
  });

  it("stops with the shortcut that started it", async () => {
    await pressShortcut("toggle-recording", { id: TAB });
    await pressShortcut("toggle-recording", { id: TAB });
    expect(commands.map((c) => c.type)).toEqual(["start", "stop"]);
  });

  it("does not believe a call page that was open in the tab before", async () => {
    void ask({ type: "call-state", state: call }, TAB);
    tabUrl = "https://example.com/webinar";
    await ask<StartResult>({ type: "start", tabId: TAB, options: picked });
    expect(started()).toMatchObject([{ platform: "browser-tab", meeting: { muted: false } }]);
  });

  it("takes the mute state and the title from the call page", async () => {
    void ask({ type: "call-state", state: call }, TAB);
    await ask<StartResult>({ type: "start", tabId: TAB, options: picked });
    expect(started()).toMatchObject([{ platform: "google-meet", meeting: call }]);
  });

  it("does not miss a mute or the end of the call while it starts", async () => {
    const report = async (change: Partial<CallState>) => {
      void ask({ type: "call-state", state: { ...call, muted: false, ...change } }, TAB);
      await new Promise((resolve) => setTimeout(resolve, 10));
    };
    await report({});
    whileStarting = () => report({ muted: true });
    await ask<StartResult>({ type: "start" }, TAB);
    expect(commands.slice(1)).toMatchObject([{ type: "mute", muted: true }]);

    await fakeBrowser.storage.session.remove("recorder");
    commands = [];
    await report({});
    whileStarting = () => report({ inCall: false });
    await ask<StartResult>({ type: "start" }, TAB);
    expect(commands.at(-1)).toMatchObject({ type: "stop", reason: "call-ended" });
  });

  it("goes on when the first report comes from the page before the call", async () => {
    whileStarting = async () => {
      void ask({ type: "call-state", state: { ...call, inCall: false, muted: false } }, TAB);
      await new Promise((resolve) => setTimeout(resolve, 10));
    };
    await ask<StartResult>({ type: "start" }, TAB);
    expect(commands.map((c) => c.type)).toEqual(["start", "mute"]);
  });
});

describe("a tab that leaves the call page", () => {
  const unmuted = { ...call, muted: false };
  /** Chrome says that something about the tab changed. */
  const changes = (status: "loading" | "complete" = "complete") =>
    void fakeBrowser.tabs.onUpdated.trigger(TAB, { status }, { id: TAB } as never);
  const told = () => commands.slice(1);

  beforeEach(async () => {
    vi.useFakeTimers();
    page = unmuted;
    void ask({ type: "call-state", state: unmuted }, TAB);
    await ask<StartResult>({ type: "start" }, TAB);
    commands.splice(1);
  });
  afterEach(() => {
    vi.useRealTimers();
  });

  it("silences the microphone at once and then ends the recording", async () => {
    page = undefined;
    changes();
    await vi.advanceTimersByTimeAsync(10);
    expect(told()).toMatchObject([{ type: "mute", muted: null }]);
    await vi.advanceTimersByTimeAsync(1_000);
    expect(told().slice(1)).toMatchObject([{ type: "stop", reason: "call-ended" }]);
  });

  it("is noticed when the page goes away only after a while", async () => {
    let status = "loading";
    fakeBrowser.tabs.get = async () => ({ id: TAB, status }) as never;
    changes("loading");
    await vi.advanceTimersByTimeAsync(3_000);
    expect(told()).toEqual([]);
    page = undefined;
    status = "complete";
    await vi.advanceTimersByTimeAsync(2_000);
    expect(told().at(-1)).toMatchObject({ type: "stop" });
  });

  it("waits for the page that leads into the call", async () => {
    const lobby = { ...unmuted, inCall: false };
    await fakeBrowser.storage.session.remove("recorder");
    commands = [];
    page = lobby;
    void ask({ type: "call-state", state: lobby }, TAB);
    await ask<StartResult>({ type: "start", tabId: TAB, options: picked });
    commands.splice(1);
    let status = "loading";
    fakeBrowser.tabs.get = async () => ({ id: TAB, status }) as never;
    page = undefined;
    changes("loading");
    await vi.advanceTimersByTimeAsync(6_000);
    // Loaded, but its script takes a moment more.
    status = "complete";
    await vi.advanceTimersByTimeAsync(1_000);
    expect(told()).toMatchObject([{ type: "mute", muted: null }]);
    page = lobby;
    await vi.advanceTimersByTimeAsync(1_000);
    expect(told().at(-1)).toMatchObject({ type: "mute", muted: false });

    // Another site has loaded, and doesn't answer either.
    page = undefined;
    changes();
    await vi.advanceTimersByTimeAsync(2_000);
    expect(told().at(-1)).toMatchObject({ type: "stop" });
  });

  it("is noticed when it happened while the recording was starting", async () => {
    await fakeBrowser.storage.session.remove("recorder");
    commands = [];
    whileStarting = () => {
      page = undefined;
    };
    await ask<StartResult>({ type: "start" }, TAB);
    await vi.advanceTimersByTimeAsync(2_000);
    expect(commands.at(-1)).toMatchObject({ type: "stop", reason: "call-ended" });
  });

  it("goes on while the page is there, whatever changes on it", async () => {
    changes();
    changes("loading");
    await vi.advanceTimersByTimeAsync(5_000);
    expect(told()).toEqual([]);
  });

  it("listens to the mute button again when the page comes back in the call", async () => {
    page = undefined;
    changes();
    await vi.advanceTimersByTimeAsync(10);
    page = unmuted;
    await vi.advanceTimersByTimeAsync(1_000);
    expect(told()).toMatchObject([
      { type: "mute", muted: null },
      { type: "mute", muted: false },
    ]);
  });

  it("means nothing when it is not a call that is recorded", async () => {
    await fakeBrowser.storage.session.remove("recorder");
    page = undefined;
    tabUrl = "https://example.com/webinar";
    await ask<StartResult>({ type: "start", tabId: TAB, options: picked });
    commands = [];
    changes();
    await vi.advanceTimersByTimeAsync(5_000);
    expect(commands).toEqual([]);
  });

  it("ends the recording also after Chrome restarted the worker", async () => {
    fakeBrowser.runtime.onMessage.removeAllListeners();
    background.main();
    fakeBrowser.runtime.onMessage.addListener((message) => {
      if (message?.target === "offscreen") commands.push(message);
    });
    void ask({ type: "call-state", state: { ...unmuted, inCall: false } }, TAB);
    await vi.advanceTimersByTimeAsync(10);
    expect(told().at(-1)).toMatchObject({ type: "stop", reason: "call-ended" });
  });
});

describe("an error", () => {
  beforeEach(() => {
    host.library_configured = false;
  });

  it("goes to the page it happened on", async () => {
    await pressShortcut("toggle-recording", { id: TAB });
    expect(await state()).toEqual({
      status: "idle",
      tabId: TAB,
      error: "Choose a library folder in the Offrecord app first.",
    });
  });

  it("stays in the popup when that is open", async () => {
    popupOpen = true;
    const result = await ask<StartResult>({ type: "start", tabId: TAB, options: picked });
    expect(result).toMatchObject({ ok: false, code: "host" });
    expect((await state()).tabId).toBeUndefined();
  });

  it("is not kept when the tab was closed meanwhile", async () => {
    getMediaStreamId.mockImplementation(async () => {
      tabUrl = null;
      return "stream";
    });
    await ask<StartResult>({ type: "start", tabId: TAB, options: picked });
    expect((await state()).error).toBeUndefined();
  });

  it("is not brought up again once it was seen", async () => {
    await ask<StartResult>({ type: "start" }, TAB);
    expect((await state()).error).toBeDefined();
    void ask({ type: "error-seen" }, TAB);
    await vi.waitFor(async () => expect((await state()).error).toBeUndefined());
  });
});
