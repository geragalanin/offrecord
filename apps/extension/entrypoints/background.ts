import { HOST_NAME, HOST_NAME_DEV, type HostMessage, type StopReason } from "@offrecord/protocol";
import { captureErrorMessage, isTabInUse, TAB_IN_USE_MESSAGE } from "@/lib/errors";
import { newSessionId } from "@/lib/ids";
import {
  type BackgroundRequest,
  type CallState,
  DEFAULT_OPTIONS,
  defaultMode,
  type HostStatus,
  type OffscreenCommand,
  type OffscreenEvent,
  type RecorderState,
  type RecordOptions,
  type StartResult,
} from "@/lib/messages";
import { CALL_PAGE_MATCHES, platformForUrl } from "@/lib/platforms";

const HOST = import.meta.env.MODE === "development" ? HOST_NAME_DEV : HOST_NAME;
const STATE_KEY = "recorder";
const OPTIONS_KEY = "options";
const CALL_PREFIX = "call:";
const MIN_FREE_BYTES = 1024 * 1024 * 1024;

export default defineBackground(() => {
  const manifest = browser.runtime.getManifest();
  const client = `offrecord-extension/${manifest.version_name ?? manifest.version}`;
  // Tracks whether the recorded tab was seen inside a call, so leaving the
  // call can stop the recording.
  let sawInCall = false;

  async function getState(): Promise<RecorderState> {
    const stored = await browser.storage.session.get(STATE_KEY);
    return (stored[STATE_KEY] as RecorderState | undefined) ?? { status: "idle" };
  }

  async function setState(state: RecorderState): Promise<void> {
    await browser.storage.session.set({ [STATE_KEY]: state });
    const message = { type: "state", state };
    browser.runtime.sendMessage(message).catch(() => {});
    const tabs = await browser.tabs.query({ url: CALL_PAGE_MATCHES });
    for (const tab of tabs) {
      if (tab.id !== undefined) browser.tabs.sendMessage(tab.id, message).catch(() => {});
    }
  }

  async function getOptions(): Promise<RecordOptions> {
    const stored = await browser.storage.local.get(OPTIONS_KEY);
    return { ...DEFAULT_OPTIONS, ...(stored[OPTIONS_KEY] as Partial<RecordOptions> | undefined) };
  }

  function hostStatus(): Promise<HostStatus> {
    return new Promise((resolve) => {
      let port: Browser.runtime.Port;
      try {
        port = browser.runtime.connectNative(HOST);
      } catch (e) {
        resolve({ ok: false, error: String(e) });
        return;
      }
      const timer = setTimeout(() => {
        port.disconnect();
        resolve({ ok: false, error: "The Offrecord helper did not respond." });
      }, 3000);
      port.onMessage.addListener((msg: HostMessage) => {
        if (msg.type !== "status") return;
        clearTimeout(timer);
        port.disconnect();
        const free = [msg.staging_free_bytes, msg.library_free_bytes].filter(
          (b): b is number => typeof b === "number",
        );
        resolve({
          ok: true,
          libraryConfigured: msg.library_configured,
          freeBytes: free.length ? Math.min(...free) : null,
          hostVersion: msg.host_version,
          modes: msg.modes,
        });
      });
      port.onDisconnect.addListener(() => {
        clearTimeout(timer);
        resolve({
          ok: false,
          error:
            browser.runtime.lastError?.message ??
            "The Offrecord helper is not installed. Open the Offrecord app once.",
        });
      });
      port.postMessage({ type: "status" });
    });
  }

  async function hasOffscreen(): Promise<boolean> {
    const contexts = await browser.runtime.getContexts({
      contextTypes: [browser.runtime.ContextType.OFFSCREEN_DOCUMENT],
    });
    return contexts.length > 0;
  }

  async function ensureOffscreen(): Promise<void> {
    if (await hasOffscreen()) return;
    await browser.offscreen.createDocument({
      url: "offscreen.html",
      reasons: [browser.offscreen.Reason.USER_MEDIA],
      justification: "Record the meeting tab and the microphone.",
    });
  }

  async function closeOffscreen(): Promise<void> {
    if (await hasOffscreen()) await browser.offscreen.closeDocument();
  }

  function toOffscreen<T = unknown>(command: OffscreenCommand): Promise<T> {
    return browser.runtime.sendMessage(command) as Promise<T>;
  }

  /**
   * Records the tab. `serviceDefault`: no picker was shown (the keyboard
   * shortcut), so video or audio comes from the app's choice for the service.
   */
  async function start(
    tabId: number,
    requested: RecordOptions,
    serviceDefault = false,
  ): Promise<StartResult> {
    const current = await getState();
    if (current.status !== "idle") {
      return { ok: false, code: "busy", message: "Offrecord is already recording." };
    }
    // Ask Chrome first, while the click that invoked the extension still counts;
    // the stream id stays valid for a few seconds.
    let streamId: string;
    try {
      streamId = await browser.tabCapture.getMediaStreamId({ targetTabId: tabId });
    } catch (e) {
      const message = e instanceof Error ? e.message : String(e);
      if (isTabInUse(message)) {
        return { ok: false, code: "tab-in-use", message: TAB_IN_USE_MESSAGE };
      }
      if (/invoked|activeTab|permission/i.test(message)) {
        return {
          ok: false,
          code: "needs-invocation",
          message:
            "Chrome needs one click on the Offrecord icon in the toolbar before it can record this tab.",
        };
      }
      return { ok: false, code: "error", message };
    }

    const host = await hostStatus();
    if (!host.ok) {
      return {
        ok: false,
        code: "host",
        message: "Can't reach the Offrecord app. Install it and open it once, then try again.",
      };
    }
    if (!host.libraryConfigured) {
      return {
        ok: false,
        code: "host",
        message: "Choose a library folder in the Offrecord app first.",
      };
    }
    if (typeof host.freeBytes === "number" && host.freeBytes < MIN_FREE_BYTES) {
      return { ok: false, code: "host", message: "Less than 1 GB of disk space is free." };
    }

    const tab = await browser.tabs.get(tabId);
    const stored = await browser.storage.session.get(`${CALL_PREFIX}${tabId}`);
    const platform = platformForUrl(tab.url);
    // Call pages report the mute state; until they do, the microphone stays
    // out. Other tabs have no mute button to follow, so the microphone is
    // recorded the whole time (the popup says so).
    const meeting: CallState = (stored[`${CALL_PREFIX}${tabId}`] as CallState | undefined) ?? {
      platform: platform?.id ?? "browser-tab",
      inCall: true,
      muted: platform ? null : false,
      title: tab.title ?? null,
      code: null,
      url: tab.url ?? "",
    };
    const options: RecordOptions = serviceDefault
      ? { ...requested, mode: defaultMode(host, meeting.platform, requested.mode) }
      : requested;
    const sessionId = newSessionId();
    sawInCall = meeting.inCall;
    await setState({ status: "starting", tabId, sessionId, mode: options.mode });
    await browser.storage.local.set({ [OPTIONS_KEY]: options });

    try {
      await ensureOffscreen();
      const reply = await toOffscreen<
        { ok: true; startedAt: number; micCaptured: boolean } | { ok: false; error: string }
      >({
        target: "offscreen",
        type: "start",
        sessionId,
        streamId,
        options,
        meeting,
        platform: meeting.platform,
        hostName: HOST,
        client,
      });
      if (!reply?.ok) throw new Error(reply?.error ?? "The recorder did not start.");
      await setState({
        status: "recording",
        tabId,
        sessionId,
        mode: options.mode,
        startedAt: reply.startedAt,
        micCaptured: reply.micCaptured,
      });
      return { ok: true };
    } catch (e) {
      const message = captureErrorMessage(e instanceof Error ? e.message : String(e));
      await closeOffscreen();
      await setState({ status: "idle", error: message });
      return { ok: false, code: "error", message };
    }
  }

  async function stop(reason: StopReason): Promise<void> {
    const state = await getState();
    if (state.status !== "recording" && state.status !== "starting") return;
    if (!(await hasOffscreen())) {
      await setState({ status: "idle", error: "The recording was interrupted." });
      return;
    }
    await setState({ ...state, status: "stopping" });
    await toOffscreen({ target: "offscreen", type: "stop", reason });
  }

  async function onOffscreenEvent(event: OffscreenEvent): Promise<void> {
    const state = await getState();
    switch (event.type) {
      case "recording-stopped":
        await closeOffscreen();
        await setState({
          status: "idle",
          lastSavedAt: event.saved ? Date.now() : state.lastSavedAt,
          error: event.saved
            ? event.error
            : "Part of the recording may not have been saved. Check the Offrecord app.",
        });
        break;
      case "recording-error":
        await setState({ ...state, error: event.message });
        break;
      case "recording-started":
        break;
    }
  }

  async function onCallState(tabId: number, call: CallState): Promise<void> {
    await browser.storage.session.set({ [`${CALL_PREFIX}${tabId}`]: call });
    const state = await getState();
    if (state.tabId !== tabId || state.status !== "recording") return;
    await toOffscreen({ target: "offscreen", type: "mute", muted: call.muted }).catch(() => {});
    if (call.inCall) sawInCall = true;
    else if (sawInCall) await stop("call-ended");
  }

  browser.runtime.onMessage.addListener((raw, sender, sendResponse) => {
    if (raw?.target === "offscreen") return;
    if (raw?.target === "background") {
      void onOffscreenEvent(raw as OffscreenEvent);
      return;
    }
    const msg = raw as BackgroundRequest;
    const tabId = sender.tab?.id;
    const respond = (p: Promise<unknown>) => {
      p.then(sendResponse, (e) => sendResponse({ ok: false, code: "error", message: String(e) }));
      return true;
    };
    switch (msg.type) {
      case "get-state":
        // Content scripts cannot read their own tab id; return it with the state.
        return respond(getState().then((state) => ({ state, tabId })));
      case "host-status":
        return respond(hostStatus());
      case "start": {
        const target = msg.tabId ?? tabId;
        if (target === undefined) {
          sendResponse({ ok: false, code: "error", message: "No tab to record." });
          return;
        }
        return respond(
          start(target, msg.options).then(async (result) => {
            // From the page button: open the popup so one click there grants access.
            if (!result.ok && result.code === "needs-invocation" && msg.tabId === undefined) {
              await browser.action.openPopup().catch(() => {});
            }
            return result;
          }),
        );
      }
      case "stop":
        return respond(stop(msg.reason));
      case "call-state":
        if (tabId !== undefined) void onCallState(tabId, msg.state);
        return;
      case "hint":
        void getState().then((state) => {
          if (state.status === "recording" && state.tabId === tabId) {
            toOffscreen({ target: "offscreen", type: "hint", event: msg.event }).catch(() => {});
          }
        });
        return;
      case "open-setup":
        void browser.tabs.create({ url: browser.runtime.getURL("/setup.html") });
        return;
    }
  });

  // The offscreen recorder talks to the native host through this relay:
  // the service worker can always use connectNative, and the steady flow of
  // messages keeps it alive while recording.
  browser.runtime.onConnect.addListener((port) => {
    const prefix = "native-relay:";
    if (!port.name.startsWith(prefix)) return;
    const host = port.name.slice(prefix.length);
    if (host !== HOST) {
      port.disconnect();
      return;
    }
    let native: Browser.runtime.Port;
    try {
      native = browser.runtime.connectNative(host);
    } catch {
      port.disconnect();
      return;
    }
    native.onMessage.addListener((m) => port.postMessage(m));
    native.onDisconnect.addListener(() => {
      try {
        port.disconnect();
      } catch {}
    });
    port.onMessage.addListener((m) => native.postMessage(m));
    port.onDisconnect.addListener(() => native.disconnect());
  });

  browser.commands.onCommand.addListener(async (command, tab) => {
    if (command !== "toggle-recording") return;
    const state = await getState();
    if (state.status === "recording") {
      await stop("user");
    } else if (tab?.id !== undefined) {
      const result = await start(tab.id, await getOptions(), true);
      if (!result.ok) await setState({ status: "idle", error: result.message });
    }
  });

  browser.tabs.onRemoved.addListener(async (tabId) => {
    await browser.storage.session.remove(`${CALL_PREFIX}${tabId}`);
    const state = await getState();
    if (state.tabId === tabId) await stop("tab-closed");
  });

  browser.runtime.onInstalled.addListener((details) => {
    if (details.reason === "install") {
      void browser.tabs.create({ url: browser.runtime.getURL("/setup.html") });
    }
  });

  // If the service worker restarted mid-recording and the recorder is gone,
  // don't leave the UI stuck in "recording".
  void (async () => {
    const state = await getState();
    if (state.status !== "idle" && !(await hasOffscreen())) {
      await setState({ status: "idle", error: "The recording was interrupted." });
    }
  })();
});
