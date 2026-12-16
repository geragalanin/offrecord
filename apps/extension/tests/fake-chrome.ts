import { vi } from "vitest";
import type { OffscreenCommand } from "@/lib/messages";

type Respond = (answer?: unknown) => void;
type Listener = (message: unknown, sender: { tab?: { id: number } }, respond: Respond) => unknown;

/** A place our code runs in. */
interface Context {
  kind: "worker" | "page" | "popup" | "recorder" | "setup";
  tabId?: number;
  listeners: Listener[];
}

interface Tab {
  id: number;
  url: string;
  status: "loading" | "complete";
}

/** The version Chrome runs. */
export const VERSION = "1.0.0-rc.1";

const NOT_INVOKED =
  "Extension has not been invoked for the current page (see activeTab permission). Chrome pages cannot be captured.";

const copy = <T>(value: T): T => (value === undefined ? value : JSON.parse(JSON.stringify(value)));
const event = () => ({ addListener: vi.fn() });

/**
 * As much of Chrome as it takes to run the service worker, a call page and the
 * popup together with their real entrypoints. The recorder and the app are
 * made up.
 */
export class FakeChrome {
  /** Tabs where the user clicked the icon or pressed the shortcut. */
  readonly invoked = new Set<number>();
  readonly tabs = new Map<number, Tab>();
  activeTab = 0;
  /** What the app answers about itself, and after how long. */
  app = { library_configured: true, host_version: VERSION, delay: 0 };
  /** The version in the extension's folder; `null` while the app is being replaced. */
  onDisk: string | null = VERSION;
  /** The oldest Chrome that the version in the folder works with. */
  minimumChrome = "126";
  /** The extension has reloaded itself. */
  readonly reload = vi.fn();
  /** What the recorder was told. */
  readonly commands: OffscreenCommand[] = [];
  private contexts: Context[] = [];
  private updated: ((id: number, change: Partial<Tab>) => void)[] = [];
  private removed: ((id: number) => void)[] = [];
  private shortcut: (command: string, tab: Tab | undefined) => unknown = () => {};

  async startWorker(): Promise<void> {
    vi.stubGlobal("fetch", async () => {
      if (this.onDisk === null) throw new TypeError("Failed to fetch");
      return {
        json: async () => ({
          version: "1.0.0",
          version_name: this.onDisk,
          minimum_chrome_version: this.minimumChrome,
        }),
      };
    });
    const { default: worker } = await this.load(
      this.open("worker"),
      () => import("@/entrypoints/background"),
    );
    worker.main();
  }

  /** Runs the content script in a tab; the test's document is its page. */
  async openPage(tabId: number): Promise<void> {
    const { default: page } = await this.load(
      this.open("page", tabId),
      () => import("@/entrypoints/calls.content/index"),
    );
    await page.main({
      options: { cssInjectionMode: "manual" },
      onInvalidated: () => () => {},
      addEventListener: (
        target: EventTarget,
        ...args: Parameters<EventTarget["addEventListener"]>
      ) => target.addEventListener(...args),
      setInterval: (handler: () => void, ms: number) => setInterval(handler, ms),
    } as never);
  }

  /** A click on the icon in the toolbar, over the active tab. */
  async clickIcon(): Promise<void> {
    this.invoked.add(this.activeTab);
    const app = document.createElement("main");
    app.id = "app";
    document.body.append(app);
    window.close = () => this.closePopup();
    await this.load(this.open("popup"), () => import("@/entrypoints/popup/main"));
  }

  /** A page starts to load in the tab, or has loaded. */
  pageStatus(tabId: number, status: Tab["status"]): void {
    const tab = this.tabs.get(tabId);
    if (tab) tab.status = status;
    for (const listener of this.updated) listener(tabId, { status });
  }

  closeTab(tabId: number): void {
    this.tabs.delete(tabId);
    this.contexts = this.contexts.filter((c) => c.tabId !== tabId);
    for (const listener of this.removed) listener(tabId);
  }

  /** Chrome has frozen the page in the tab: it gets messages and doesn't answer. */
  freeze(tabId: number): void {
    this.open("page", tabId).listeners.push(() => true);
  }

  /** The page about the microphone, in a tab of its own. */
  openSetup(): void {
    this.open("setup");
  }

  closeSetup(): void {
    this.contexts = this.contexts.filter((c) => c.kind !== "setup");
  }

  closePopup(): void {
    this.contexts = this.contexts.filter((c) => c.kind !== "popup");
    document.getElementById("app")?.remove();
  }

  get popupOpen(): boolean {
    return this.contexts.some((c) => c.kind === "popup");
  }

  /** Gives access to the tab, as Chrome does, unless it is `refused` (a tab moving to another site). */
  pressShortcut({ refused = false } = {}): void {
    if (!refused) this.invoked.add(this.activeTab);
    void this.shortcut("toggle-recording", this.tabs.get(this.activeTab));
  }

  private open(kind: Context["kind"], tabId?: number): Context {
    const context: Context = { kind, tabId, listeners: [] };
    this.contexts.push(context);
    return context;
  }

  /** Each context has its own modules and its own `browser`, as in Chrome. */
  private load<T>(context: Context, importer: () => Promise<T>): Promise<T> {
    const browser = this.browserFor(context);
    vi.resetModules();
    vi.doMock("wxt/browser", () => ({ browser, default: browser }));
    return importer();
  }

  private deliver(message: unknown, from: Context, to: Context[]): Promise<unknown> {
    const listeners = to.filter((c) => this.contexts.includes(c)).flatMap((c) => c.listeners);
    if (!this.contexts.includes(from) || listeners.length === 0) {
      return Promise.reject(new Error("Could not establish connection."));
    }
    const sender = from.tabId === undefined ? {} : { tab: { id: from.tabId } };
    return new Promise((resolve) => {
      const answers = listeners.map((l) => l(copy(message), sender, (a) => resolve(copy(a))));
      if (!answers.includes(true)) resolve(undefined);
    });
  }

  private startRecorder(): void {
    const recorder = this.open("recorder");
    recorder.listeners.push((raw, _sender, respond) => {
      const command = raw as OffscreenCommand;
      if (command.target !== "offscreen") return;
      this.commands.push(command);
      respond({ ok: true, startedAt: Date.now(), micCaptured: true });
      if (command.type !== "stop") return;
      void this.deliver(
        { target: "background", type: "recording-stopped", reason: command.reason, saved: true },
        recorder,
        this.contexts.filter((c) => c.kind === "worker"),
      );
    });
  }

  /** Chrome hides the address of tabs where the extension was not invoked. */
  private visible(tab: Tab): Partial<Tab> {
    return this.invoked.has(tab.id) ? { ...tab } : { id: tab.id, status: tab.status };
  }

  private readonly stores = { session: {}, local: {} } as Record<string, Record<string, unknown>>;

  private storage(area: "session" | "local") {
    const store = this.stores[area] as Record<string, unknown>;
    return {
      get: async (key: string) => (key in store ? { [key]: copy(store[key]) } : {}),
      set: async (values: Record<string, unknown>) => void Object.assign(store, copy(values)),
      remove: async (keys: string | string[]) => {
        for (const key of [keys].flat()) delete store[key];
      },
    };
  }

  private browserFor(context: Context) {
    return {
      runtime: {
        id: "offrecord",
        ContextType: { POPUP: "popup", TAB: "setup", OFFSCREEN_DOCUMENT: "recorder" },
        getManifest: () => ({ version: "1.0.0", version_name: VERSION }),
        getURL: (path: string) => `chrome-extension://offrecord${path}`,
        reload: this.reload,
        getContexts: async ({ contextTypes }: { contextTypes: string[] }) =>
          this.contexts.filter((c) => contextTypes.includes(c.kind)),
        onMessage: { addListener: (listener: Listener) => context.listeners.push(listener) },
        sendMessage: (message: unknown) =>
          this.deliver(
            message,
            context,
            this.contexts.filter((c) => c !== context && c.kind !== "page"),
          ),
        onConnect: event(),
        onInstalled: event(),
        connectNative: () => {
          let answer: (message: unknown) => void = () => {};
          return {
            onMessage: { addListener: (listener: typeof answer) => (answer = listener) },
            onDisconnect: event(),
            disconnect: () => {},
            postMessage: () =>
              setTimeout(() => answer({ type: "status", ...this.app }), this.app.delay),
          };
        },
      },
      storage: { session: this.storage("session"), local: this.storage("local") },
      tabs: {
        get: async (id: number) => {
          const tab = this.tabs.get(id);
          if (!tab) throw new Error(`No tab with id: ${id}.`);
          return this.visible(tab);
        },
        query: async ({ active, url }: { active?: boolean; url?: string[] }) =>
          [...this.tabs.values()]
            .filter((tab) => !active || tab.id === this.activeTab)
            .map((tab) => this.visible(tab))
            .filter((tab) => !url || tab.url),
        sendMessage: (id: number, message: unknown) =>
          this.deliver(
            message,
            context,
            this.contexts.filter((c) => c.kind === "page" && c.tabId === id),
          ),
        onRemoved: { addListener: (l: (id: number) => void) => this.removed.push(l) },
        onUpdated: {
          addListener: (l: (id: number, change: Partial<Tab>) => void) => this.updated.push(l),
        },
      },
      commands: {
        getAll: async () => [{ name: "toggle-recording", shortcut: "⌥⇧R" }],
        onCommand: { addListener: (l: typeof this.shortcut) => (this.shortcut = l) },
      },
      action: { getUserSettings: async () => ({ isOnToolbar: false }) },
      tabCapture: {
        getMediaStreamId: async ({ targetTabId }: { targetTabId: number }) => {
          if (!this.invoked.has(targetTabId)) throw new Error(NOT_INVOKED);
          return "stream";
        },
      },
      offscreen: {
        Reason: { USER_MEDIA: "USER_MEDIA" },
        createDocument: async () => this.startRecorder(),
        closeDocument: async () => {
          this.contexts = this.contexts.filter((c) => c.kind !== "recorder");
        },
      },
    };
  }
}
