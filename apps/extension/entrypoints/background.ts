import { HOST_NAME, HOST_NAME_DEV, type HostMessage, type StopReason } from "@offrecord/protocol";
import { captureErrorMessage, isTabInUse, stoppedMessage, TAB_IN_USE_MESSAGE } from "@/lib/errors";
import { newSessionId } from "@/lib/ids";
import {
  type BackgroundRequest,
  type CallState,
  DEFAULT_OPTIONS,
  defaultMode,
  type HostStatus,
  type OffscreenCommand,
  type OffscreenEvent,
  type PageMessage,
  type RecorderState,
  type RecordOptions,
  SAVED_NEWS_MS,
  type StartHint,
  type StartResult,
} from "@/lib/messages";
import { type CallPlatform, platformForUrl } from "@/lib/platforms";
import { selfUpdater } from "@/lib/self-update";
import { TOGGLE_COMMAND, toggleShortcut } from "@/lib/shortcut";

const HOST = import.meta.env.MODE === "development" ? HOST_NAME_DEV : HOST_NAME;
const STATE_KEY = "recorder";
const OPTIONS_KEY = "options";
const CALL_PREFIX = "call:";
const LOADING_PREFIX = "loading:";
const PAGE_KEY = "call-page";
const MIN_FREE_BYTES = 1024 * 1024 * 1024;
/** How often a call page that may be going away is asked for an answer. */
const PAGE_CHECK_MS = 1000;
/** A page that doesn't answer in this time is frozen, not without our script. */
const PAGE_ANSWER_MS = 2000;
/** A page that loads for longer is stuck, or never ends, like a camera's picture. */
const PAGE_LOAD_MS = 30_000;

/** The call page that the recording follows; none when another tab is recorded. */
interface CallPage {
  /** It has shown the call, so leaving that ends the recording. */
  sawInCall: boolean;
}

export default defineBackground(() => {
  const manifest = browser.runtime.getManifest();
  const version = manifest.version_name ?? manifest.version;
  const client = `offrecord-extension/${version}`;
  // A start takes a second or two. Another click or key press in that time
  // must not begin a second one, whose failure would end the first.
  let starting = false;
  let checkingPage = false;

  // In the session storage, not in memory: Chrome may restart the worker in
  // the middle of a call, and the page reports only changes.
  async function callPage(): Promise<CallPage | null> {
    const stored = await browser.storage.session.get(PAGE_KEY);
    return (stored[PAGE_KEY] as CallPage | null | undefined) ?? null;
  }

  async function setCallPage(page: CallPage | null): Promise<void> {
    await browser.storage.session.set({ [PAGE_KEY]: page });
  }

  async function getState(): Promise<RecorderState> {
    const stored = await browser.storage.session.get(STATE_KEY);
    return (stored[STATE_KEY] as RecorderState | undefined) ?? { status: "idle" };
  }

  async function setState(state: RecorderState): Promise<void> {
    await browser.storage.session.set({ [STATE_KEY]: state });
    const message: PageMessage = { type: "state", state };
    browser.runtime.sendMessage(message).catch(() => {});
    // To every tab: Chrome tells the address only of those where the user
    // clicked the extension, so call pages can't be picked out.
    for (const tab of await browser.tabs.query({})) {
      if (tab.id !== undefined) browser.tabs.sendMessage(tab.id, message).catch(() => {});
    }
  }

  /**
   * Nothing is recorded any more. The page in `tabId` says how it ended, unless
   * the popup is open and shows an error itself.
   */
  async function setIdle(
    tabId: number | undefined,
    result: Pick<RecorderState, "error" | "lastSavedAt">,
  ): Promise<void> {
    const popups = await browser.runtime.getContexts({
      contextTypes: [browser.runtime.ContextType.POPUP],
    });
    const inPopup = result.error !== undefined && popups.length > 0;
    await setState({ status: "idle", tabId: inPopup ? undefined : tabId, ...result });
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

  async function startHint(): Promise<StartHint> {
    const { isOnToolbar } = await browser.action.getUserSettings();
    return { shortcut: await toggleShortcut(), pinned: isOnToolbar };
  }

  /** What in the app keeps a recording from being saved. */
  function hostProblem(host: HostStatus): string | null {
    if (!host.ok) {
      return "Can't reach the Offrecord app. Install it and open it once, then try again.";
    }
    if (!host.libraryConfigured) return "Choose a library folder in the Offrecord app first.";
    if (typeof host.freeBytes === "number" && host.freeBytes < MIN_FREE_BYTES) {
      return "Less than 1 GB of disk space is free.";
    }
    return null;
  }

  /**
   * Records the tab. Without `requested` there was no picker (the button on a
   * call page, the keyboard shortcut): the last microphone and language apply,
   * and video or audio comes from the app's choice for the service.
   */
  async function start(tabId: number, requested?: RecordOptions): Promise<StartResult> {
    const busy = { ok: false, code: "busy", message: "Offrecord is already recording." } as const;
    if (starting) return busy;
    starting = true;
    try {
      if ((await getState()).status !== "idle") return busy;
      return await capture(tabId, requested);
    } finally {
      starting = false;
    }
  }

  /** Ends a start with an error, for whoever asked and for the page or the popup to show. */
  async function fail(
    tabId: number,
    code: "tab-in-use" | "host" | "error",
    message: string,
  ): Promise<StartResult> {
    // Nothing to tell if the tab was closed meanwhile.
    const isOpen = await browser.tabs.get(tabId).then(Boolean, () => false);
    await setIdle(tabId, isOpen ? { error: message } : {});
    return { ok: false, code, message };
  }

  async function capture(tabId: number, requested?: RecordOptions): Promise<StartResult> {
    // Ask Chrome first, while the click that invoked the extension still counts;
    // the stream id stays valid for a few seconds.
    let streamId: string;
    try {
      streamId = await browser.tabCapture.getMediaStreamId({ targetTabId: tabId });
    } catch (e) {
      const message = e instanceof Error ? e.message : String(e);
      if (isTabInUse(message)) return fail(tabId, "tab-in-use", TAB_IN_USE_MESSAGE);
      if (/invoked|activeTab|permission/i.test(message)) {
        // Also from the popup: with the tab gone to another site since the
        // click, that click doesn't count any more.
        return {
          ok: false,
          code: "needs-invocation",
          message: "Chrome needs one more click on the Offrecord icon to record this page.",
          hint: await startHint(),
        };
      }
      return fail(tabId, "error", message);
    }

    const sessionId = newSessionId();
    try {
      // Shown at once: asking the app alone can take seconds.
      await setState({ status: "starting", tabId, sessionId });
      const host = await hostStatus();
      const problem = hostProblem(host);
      if (problem) return fail(tabId, "host", problem);

      const tab = await browser.tabs.get(tabId);
      const platform = platformForUrl(tab.url);
      const reported = await reportedCall(tabId, platform);
      // Call pages report the mute state; until they do, the microphone stays
      // out. Other tabs have no mute button to follow, so the microphone is
      // recorded the whole time (the popup says so).
      const meeting: CallState = reported ?? {
        platform: platform?.id ?? "browser-tab",
        inCall: true,
        muted: platform ? null : false,
        title: tab.title ?? null,
        code: null,
        url: tab.url ?? "",
      };
      const last = await getOptions();
      const options = requested ?? {
        ...last,
        mode: defaultMode(host, meeting.platform, last.mode),
      };
      await setCallPage(reported ? { sawInCall: reported.inCall } : null);
      await browser.storage.local.set({ [OPTIONS_KEY]: options });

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
      // What the page reported while the recorder was starting went past it,
      // and it reports only changes: a mute must not be missed.
      const latest = await reportedCall(tabId, platform);
      if (latest) await followCall(tabId, latest);
      // The tab may have left the page in that time, too.
      void checkPage(tabId);
      return { ok: true };
    } catch (e) {
      await closeOffscreen();
      return fail(tabId, "error", captureErrorMessage(e instanceof Error ? e.message : String(e)));
    }
  }

  async function stop(reason: StopReason): Promise<void> {
    const state = await getState();
    if (state.status !== "recording" && state.status !== "starting") return;
    if (!(await hasOffscreen())) {
      // A start under way finds out by itself that its tab is gone.
      if (!starting) await setIdle(state.tabId, { error: "The recording was interrupted." });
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
        await setIdle(state.tabId, {
          lastSavedAt: event.saved ? Date.now() : state.lastSavedAt,
          error: stoppedMessage(event.saved, event.error),
        });
        break;
      case "recording-error":
        await setState({ ...state, error: event.message });
        break;
      case "recording-started":
        break;
    }
  }

  /** The last report of the call page in the tab, not of one that was open there earlier. */
  async function reportedCall(
    tabId: number,
    platform: CallPlatform | null,
  ): Promise<CallState | undefined> {
    const key = `${CALL_PREFIX}${tabId}`;
    const call = (await browser.storage.session.get(key))[key] as CallState | undefined;
    return call?.platform === platform?.id ? call : undefined;
  }

  async function onCallState(tabId: number, call: CallState): Promise<void> {
    await browser.storage.session.set({ [`${CALL_PREFIX}${tabId}`]: call });
    await followCall(tabId, call);
  }

  /** The microphone follows the mute button, and the recording ends with the call. */
  async function followCall(tabId: number, call: CallState): Promise<void> {
    const state = await getState();
    if (state.tabId !== tabId || state.status !== "recording") return;
    await toOffscreen({ target: "offscreen", type: "mute", muted: call.muted }).catch(() => {});
    const sawInCall = (await callPage())?.sawInCall ?? false;
    if (!call.inCall && sawInCall) await stop("call-ended");
    else await setCallPage({ sawInCall: sawInCall || call.inCall });
  }

  function askPage(tabId: number): Promise<CallState | undefined> {
    const message: PageMessage = { type: "still-there" };
    return browser.tabs.sendMessage(tabId, message).catch(() => undefined);
  }

  /**
   * Ends the recording when its tab has left the call page. Chrome captures
   * whatever opens there next, and with the page the mute button is gone.
   */
  async function checkPage(tabId: number): Promise<void> {
    if (checkingPage) return;
    checkingPage = true;
    try {
      const { sessionId } = await getState();
      let missed = false;
      let wasLoaded = false;
      for (;;) {
        const state = await getState();
        const recorded = state.tabId === tabId && state.status === "recording";
        const page = await callPage();
        if (!recorded || state.sessionId !== sessionId || !page) return;
        const call = await askPage(tabId);
        const tab = await browser.tabs.get(tabId).catch(() => null);
        const isLoaded = tab?.status !== "loading";
        if (call) {
          // Reloaded: the new page may have told the mute state before the
          // microphone was silenced here.
          if (missed) await followCall(tabId, call);
          missed = false;
          // It answers until the next page replaces it.
          if (isLoaded) return;
        } else if (missed) {
          // Before the call the next page may be the one that leads into it
          // (a reload, "Continue on this browser"), and answers soon after it
          // has loaded.
          if (page.sawInCall || (isLoaded && wasLoaded)) return await stop("call-ended");
        } else {
          missed = true;
          await toOffscreen({ target: "offscreen", type: "mute", muted: null }).catch(() => {});
        }
        wasLoaded = isLoaded;
        await new Promise((resolve) => setTimeout(resolve, PAGE_CHECK_MS));
      }
    } finally {
      checkingPage = false;
    }
  }

  /**
   * The tab has not been loading for long. Chrome tells that a page loads only
   * once its server has answered, so a tab still waiting for that counts from
   * when it is first seen here. In the session storage, or a page that never
   * ends would start anew with every worker.
   */
  async function loadsNow(tabId = -1): Promise<boolean> {
    const key = `${LOADING_PREFIX}${tabId}`;
    const since = (await browser.storage.session.get(key))[key] as number | undefined;
    if (since === undefined) await browser.storage.session.set({ [key]: Date.now() });
    return since === undefined || Date.now() - since < PAGE_LOAD_MS;
  }

  /**
   * Reloading the extension now would be noticed. It ends a recording, closes
   * the popup and the setup page, forgets an error the user may not have seen
   * and the news of a saved recording, and leaves open call pages without a
   * working button until they are reloaded.
   */
  async function inUse(): Promise<boolean> {
    const tabs = await browser.tabs.query({});
    // May become a call page any moment.
    const loading = tabs.filter((tab) => tab.status === "loading").map((tab) => loadsNow(tab.id));
    if ((await Promise.all(loading)).includes(true)) return true;
    const answers = Promise.all(tabs.map((tab) => tab.id !== undefined && askPage(tab.id)));
    const silence = new Promise<true[]>((resolve) =>
      setTimeout(() => resolve([true]), PAGE_ANSWER_MS),
    );
    if ((await Promise.race([answers, silence])).some(Boolean)) return true;
    const { ContextType } = browser.runtime;
    const open = await browser.runtime.getContexts({
      contextTypes: [ContextType.POPUP, ContextType.TAB],
    });
    if (open.length > 0) return true;
    const state = await getState();
    const savedNow = Date.now() - (state.lastSavedAt ?? 0) < SAVED_NEWS_MS;
    return starting || state.status !== "idle" || state.error !== undefined || savedNow;
  }

  const updateSelf = selfUpdater({
    running: version,
    appVersion: async () => (await hostStatus()).hostVersion,
    inUse,
  });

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
        return respond(start(target, msg.options));
      }
      case "stop":
        return respond(stop(msg.reason));
      case "error-seen":
        void getState().then((state) => {
          // A start under way clears it, and has a state of its own by now.
          if (state.error && !starting) void setState({ ...state, error: undefined });
        });
        return;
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
    if (command !== TOGGLE_COMMAND) return;
    const state = await getState();
    if (state.status === "recording") return stop("user");
    // The key press gives access to the tab. Chrome refuses only a tab that is
    // loading another site by now, where nothing could show it, and the next
    // click on the icon, which a message would ask for, gives access anyway.
    if (tab?.id !== undefined) await start(tab.id);
  });

  browser.tabs.onUpdated.addListener((tabId, change) => {
    void checkPage(tabId);
    const key = `${LOADING_PREFIX}${tabId}`;
    if (change.status === "loading") void browser.storage.session.set({ [key]: Date.now() });
    if (change.status === "complete") {
      void browser.storage.session.remove(key);
      void updateSelf();
    }
  });

  browser.tabs.onRemoved.addListener(async (tabId) => {
    await browser.storage.session.remove([`${CALL_PREFIX}${tabId}`, `${LOADING_PREFIX}${tabId}`]);
    const state = await getState();
    if (state.tabId === tabId) await stop("tab-closed");
    void updateSelf();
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
      await setIdle(state.tabId, { error: "The recording was interrupted." });
    }
    void updateSelf();
  })();
});
