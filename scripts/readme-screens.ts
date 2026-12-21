/**
 * Takes the pictures of the app for the README, in light and dark, into
 * docs/assets/screens/.
 *
 *   bun run --cwd apps/desktop dev      # in another terminal
 *   bun scripts/readme-screens.ts [name…]
 *
 * The app runs in headless Chrome on the made-up data of
 * apps/desktop/src/dev/demo.ts, the extension's popup on the few answers
 * below, so nothing of a real library can get into a picture. The script draws
 * only what the system draws around a window: rounded corners, a border and
 * the window buttons.
 */
import { execFileSync, spawn } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { extname, join, normalize } from "node:path";
import process from "node:process";

const ROOT = join(import.meta.dirname, "..");
const OUT = join(ROOT, "docs/assets/screens");
const POPUP = join(ROOT, "apps/extension/.output/chrome-mv3");
const APP = "http://localhost:1420";
const CHROME = process.env.CHROME ?? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
/** The pictures always show the same moment, whenever they are taken. */
const NOW = "2026-12-16T11:12:00Z";

type Look = "window" | "card" | "popup";

interface Shot {
  name: string;
  url: string;
  look: Look;
  width: number;
  height: number;
  /** A page of the app to open (src/lib/route.ts). */
  route?: object;
}

const shots: Shot[] = [
  {
    name: "meeting",
    url: `${APP}/?demo`,
    look: "window",
    width: 1180,
    height: 752,
    route: { view: "meeting", id: "m1" },
  },
  {
    name: "library",
    url: `${APP}/?demo=recording`,
    look: "window",
    width: 1180,
    height: 716,
  },
  {
    name: "agents",
    url: `${APP}/?demo`,
    look: "window",
    width: 1180,
    height: 640,
    route: { view: "settings", section: "agents" },
  },
  {
    name: "usage",
    url: `${APP}/?demo`,
    look: "window",
    width: 1180,
    height: 624,
    route: { view: "usage" },
  },
  // The size of the call window: apps/desktop/src-tauri/src/calls.rs.
  { name: "prompt", url: `${APP}/prompt.html?demo`, look: "card", width: 360, height: 128 },
  { name: "popup", url: "popup.html", look: "popup", width: 320, height: 600 },
];

/** What the popup asks Chrome and the extension's background for. */
const POPUP_CHROME = `
  const answers = {
    "get-state": { state: { status: "idle" } },
    "host-status": { ok: true, libraryConfigured: true, modes: {} },
  };
  const listener = { addListener() {}, removeListener() {} };
  globalThis.chrome = {
    runtime: { id: "demo", onMessage: listener, sendMessage: async (m) => answers[m.type] },
    tabs: {
      query: async () => [{ id: 1, url: "https://meet.google.com/abc-defg-hij" }],
      sendMessage: async () => true,
    },
    storage: { local: { get: async () => ({}), set: async () => {} } },
    commands: { getAll: async () => [{ name: "toggle-recording", shortcut: "⌥⇧R" }] },
  };
  navigator.permissions.query = async () => ({ state: "granted" });
`;

/** Stops the page's clock at NOW. */
const CLOCK = `{
  const RealDate = Date;
  const now = RealDate.parse("${NOW}");
  globalThis.Date = class extends RealDate {
    constructor(...args) {
      if (args.length) super(...args);
      else super(now);
    }
    static now() {
      return now;
    }
  };
}`;

const STILL = "*, *::before, *::after { animation: none !important; transition: none !important; }";

const FRAME: Record<Look, string> = {
  window: `
    html, body { background: transparent !important; }
    #root { box-sizing: border-box; height: 100vh; overflow: hidden; border-radius: 12px;
      background: var(--bg); position: relative; }
    #root::after { content: ""; position: absolute; inset: 0; border-radius: 12px; z-index: 99;
      pointer-events: none; box-shadow: inset 0 0 0 1px var(--border-strong); }
    #root::before { content: ""; position: absolute; left: 16px; top: 18px; width: 12px;
      height: 12px; border-radius: 50%; z-index: 99; background: #ff5f57;
      box-shadow: 20px 0 #febc2e, 40px 0 #28c840; }
    ::-webkit-scrollbar { display: none; }`,
  card: "html, body { background: transparent !important; }",
  popup: `
    html { background: transparent !important; }
    body { border-radius: 12px; border: 1px solid #a1a1aa66; overflow: hidden; }`,
};

/** A connection to one page of the browser (Chrome DevTools Protocol). */
class Page {
  private id = 0;
  private waiting = new Map<
    number,
    (r: { result?: unknown; error?: { message: string } }) => void
  >();

  private constructor(private socket: WebSocket) {
    socket.addEventListener("message", (e) => {
      const message = JSON.parse(String(e.data));
      this.waiting.get(message.id)?.(message);
      this.waiting.delete(message.id);
    });
  }

  static async open(port: number): Promise<Page> {
    const target = (await (
      await fetch(`http://127.0.0.1:${port}/json/new?about:blank`, { method: "PUT" })
    ).json()) as { webSocketDebuggerUrl: string };
    const socket = new WebSocket(target.webSocketDebuggerUrl);
    await new Promise((resolve, reject) => {
      socket.addEventListener("open", resolve);
      socket.addEventListener("error", reject);
    });
    return new Page(socket);
  }

  async send<T>(method: string, params: object = {}): Promise<T> {
    const id = ++this.id;
    this.socket.send(JSON.stringify({ id, method, params }));
    const reply = await new Promise<{ result?: unknown; error?: { message: string } }>((resolve) =>
      this.waiting.set(id, resolve),
    );
    if (reply.error) throw new Error(`${method}: ${reply.error.message}`);
    return reply.result as T;
  }

  async run<T>(expression: string): Promise<T> {
    const { result, exceptionDetails } = await this.send<{
      result: { value: T };
      exceptionDetails?: { text: string };
    }>("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true });
    if (exceptionDetails) throw new Error(exceptionDetails.text);
    return result.value;
  }

  close() {
    this.socket.close();
  }
}

const sleep = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

async function until(what: string, check: () => Promise<boolean>) {
  for (let i = 0; i < 100; i++) {
    if (await check().catch(() => false)) return;
    await sleep(100);
  }
  throw new Error(`Waited too long for ${what}.`);
}

async function take(page: Page, popup: string, shot: Shot, theme: "light" | "dark") {
  await page.send("Page.enable");
  await page.send("Emulation.setDeviceMetricsOverride", {
    width: shot.width,
    height: shot.height,
    deviceScaleFactor: 2,
    mobile: false,
  });
  await page.send("Emulation.setEmulatedMedia", {
    features: [{ name: "prefers-color-scheme", value: theme }],
  });
  await page.send("Emulation.setLocaleOverride", { locale: "en-US" });
  await page.send("Emulation.setTimezoneOverride", { timezoneId: "UTC" });
  await page.send("Emulation.setDefaultBackgroundColorOverride", {
    color: { r: 0, g: 0, b: 0, a: 0 },
  });
  const before = shot.look === "popup" ? POPUP_CHROME : CLOCK;
  await page.send("Page.addScriptToEvaluateOnNewDocument", { source: before });
  await page.send("Page.navigate", {
    url: shot.look === "popup" ? `${popup}/${shot.url}` : shot.url,
  });
  await until(`${shot.name} to load`, () =>
    page.run<boolean>("document.querySelectorAll('button').length > 0"),
  );
  if (shot.route) {
    const emit = { event: "navigate", payload: shot.route };
    await page.run(
      `window.__TAURI_INTERNALS__.invoke("plugin:event|emit", ${JSON.stringify(emit)})`,
    );
  }
  await page.run(
    `document.head.append(Object.assign(document.createElement("style"), { textContent: ${JSON.stringify(STILL + FRAME[shot.look])} }))`,
  );
  await page.run("document.fonts.ready.then(() => true)");
  await sleep(700);
  // The popup is as tall as what it shows.
  const height =
    shot.look === "popup"
      ? await page.run<number>("Math.ceil(document.body.getBoundingClientRect().height)")
      : shot.height;
  const { data } = await page.send<{ data: string }>("Page.captureScreenshot", {
    format: "webp",
    quality: 88,
    clip: { x: 0, y: 0, width: shot.width, height, scale: 1 },
  });
  const file = join(OUT, `${shot.name}-${theme}.webp`);
  writeFileSync(file, Buffer.from(data, "base64"));
  console.log(`${shot.name}-${theme}.webp  ${Math.round((data.length * 0.75) / 1000)} KB`);
  page.close();
}

const TYPES: Record<string, string> = {
  ".html": "text/html",
  ".js": "text/javascript",
  ".css": "text/css",
};

/** Serves the built extension, whose popup doesn't load from a file. */
async function servePopup() {
  const server = createServer((request, response) => {
    const path = normalize(new URL(request.url ?? "/", "http://localhost").pathname);
    try {
      const body = readFileSync(join(POPUP, path));
      response.setHeader("content-type", TYPES[extname(path)] ?? "application/octet-stream");
      response.end(body);
    } catch {
      response.statusCode = 404;
      response.end();
    }
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const address = server.address();
  if (!address || typeof address === "string") throw new Error("No port for the popup.");
  return { url: `http://127.0.0.1:${address.port}`, close: () => server.close() };
}

const only = process.argv.slice(2);
const wanted = shots.filter((s) => !only.length || only.includes(s.name));
if (!wanted.length) throw new Error(`No such picture. There are: ${shots.map((s) => s.name)}`);
await fetch(APP).catch(() => {
  throw new Error(`The app's UI isn't running on ${APP}: bun run --cwd apps/desktop dev`);
});

if (!existsSync(CHROME)) throw new Error(`No Chrome at ${CHROME}: set CHROME to its path.`);
// The popup's picture must not come from an old build.
if (wanted.some((s) => s.look === "popup")) {
  execFileSync("bun", ["run", "build:extension"], { cwd: ROOT, stdio: "ignore" });
}

const profile = mkdtempSync(join(tmpdir(), "offrecord-screens-"));
const chrome = spawn(
  CHROME,
  ["--headless=new", "--remote-debugging-port=0", `--user-data-dir=${profile}`, "about:blank"],
  { stdio: "ignore" },
);
const popup = await servePopup();
try {
  let port = 0;
  await until("Chrome to start", async () => {
    port = Number(readFileSync(join(profile, "DevToolsActivePort"), "utf8").split("\n")[0]);
    return (await fetch(`http://127.0.0.1:${port}/json/version`)).ok;
  });
  // Chrome drops requests for many tabs at once; the tabs then work side by side.
  const work: { page: Page; shot: Shot; theme: "light" | "dark" }[] = [];
  for (const shot of wanted) {
    for (const theme of ["light", "dark"] as const) {
      work.push({ page: await Page.open(port), shot, theme });
    }
  }
  await Promise.all(work.map((w) => take(w.page, popup.url, w.shot, w.theme)));
} finally {
  popup.close();
  const gone = new Promise((resolve) => chrome.once("exit", resolve));
  chrome.kill();
  await gone;
  rmSync(profile, { recursive: true, force: true, maxRetries: 5 });
}
