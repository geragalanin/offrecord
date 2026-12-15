// @vitest-environment-options {"url": "https://meet.google.com/abc-defg-hij"}
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { FakeChrome } from "./fake-chrome";

// The service worker, the call page and the popup together, as the user sees them.

const CALL = 7;
const OTHER = 8;
const HINT = "Press ⌥⇧R to record";
const NO_LIBRARY = "Choose a library folder in the Offrecord app first.";

let chrome: FakeChrome;

const ui = () => document.querySelector("offrecord-recorder")?.shadowRoot;
const pill = () => ui()?.querySelector(".pill")?.textContent ?? null;
const card = () => ui()?.querySelector(".card")?.textContent ?? null;
const popup = () => document.getElementById("app")?.textContent ?? null;

/** Lets everything under way finish; `ms` also moves the clock. */
const wait = (ms = 50) => vi.advanceTimersByTimeAsync(ms);

async function press(text: string, where: ParentNode | null | undefined): Promise<void> {
  const buttons = Array.from(where?.querySelectorAll("button") ?? []);
  const button = buttons.find((b) => b.textContent?.includes(text));
  if (!button) throw new Error(`No button "${text}"`);
  button.click();
  await wait();
}

beforeEach(async () => {
  vi.useFakeTimers();
  Object.defineProperty(navigator, "permissions", {
    configurable: true,
    value: { query: async () => ({ state: "granted" }) },
  });
  document.body.innerHTML = `
    <button data-is-muted="false"><i>mic</i></button>
    <button id="leave"><i>call_end</i></button>`;
  chrome = new FakeChrome();
  chrome.tabs.set(CALL, {
    id: CALL,
    url: "https://meet.google.com/abc-defg-hij",
    status: "complete",
  });
  chrome.tabs.set(OTHER, { id: OTHER, url: "https://example.com/", status: "complete" });
  chrome.activeTab = CALL;
  await chrome.startWorker();
});

afterEach(() => {
  chrome.closePopup();
  document.body.innerHTML = "";
  vi.useRealTimers();
});

describe("recording a call", () => {
  beforeEach(async () => {
    await chrome.openPage(CALL);
    await wait();
  });

  it("goes from the hint through the icon to a recording, and starts the next one at once", async () => {
    await press("Record", ui());
    expect(card()).toContain(HINT);
    expect(chrome.popupOpen).toBe(false);

    await chrome.clickIcon();
    await wait();
    expect(card()).toBeNull();

    await press("Start recording", document.getElementById("app"));
    expect(pill()).toBe("0:00Stop");
    expect(chrome.popupOpen).toBe(false);
    await wait(61_000);
    expect(pill()).toMatch(/^1:0\dStop$/);

    await press("Stop", ui());
    expect(pill()).toBe("Saved");
    await wait(5_000);
    expect(pill()).toBe("Record");

    await press("Record", ui());
    expect(pill()).toBe("0:00Stop");
    expect(card()).toBeNull();
  });

  it("puts the hint away with another press, Escape, a click elsewhere or the end of the call", async () => {
    const ways = [
      () => press("Record", ui()),
      () => document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" })),
      () => document.body.dispatchEvent(new Event("pointerdown", { bubbles: true })),
      () => document.getElementById("leave")?.remove(),
    ];
    for (const putAway of ways) {
      await press("Record", ui());
      expect(card()).toContain(HINT);
      await putAway();
      await wait(1_000);
      expect(card()).toBeNull();
    }
  });

  it("keeps the focus on Record when the hint appears", async () => {
    const button = ui()?.querySelector<HTMLButtonElement>("button.pill");
    button?.focus();
    await press("Record", ui());
    expect(card()).toContain(HINT);
    expect(ui()?.querySelector("button.pill")).toBe(button);
    expect(button?.getAttribute("aria-expanded")).toBe("true");
  });

  it("keeps the popup open where no page shows the recording", async () => {
    chrome.activeTab = OTHER;
    await chrome.clickIcon();
    await wait();
    await press("Start recording", document.getElementById("app"));
    expect(popup()).toContain("Stop recording");
    expect(pill()).toBeNull();
  });

  it("offers the shortcut in the popup only for what it records", async () => {
    await chrome.clickIcon();
    await wait();
    expect(popup()).toContain("Start recording⌥⇧R");
    await press("Audio only", document.getElementById("app"));
    expect(popup()).not.toContain("⌥⇧R");
  });
});

describe("an error", () => {
  beforeEach(async () => {
    await chrome.openPage(CALL);
    chrome.app.library_configured = false;
    chrome.invoked.add(CALL);
    await wait();
  });

  it("stays on the page until it is closed, and doesn't come back in the popup", async () => {
    chrome.pressShortcut();
    await wait();
    expect(card()).toBe(NO_LIBRARY);
    document.body.dispatchEvent(new Event("pointerdown", { bubbles: true }));
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
    expect(card()).toBe(NO_LIBRARY);

    await press("", ui()?.querySelector(".card"));
    expect(card()).toBeNull();
    chrome.app.library_configured = true;
    await chrome.clickIcon();
    await wait();
    expect(popup()).not.toContain(NO_LIBRARY);
  });

  it("is only in the popup when that opens while the recording starts", async () => {
    chrome.app.delay = 500;
    await press("Record", ui());
    expect(pill()).toBe("Starting…");
    await chrome.clickIcon();
    await wait(1_500);
    expect(popup()).toContain(NO_LIBRARY);
    expect(card()).toBeNull();
  });

  it("leaves the page when it was read in the popup over another tab", async () => {
    await press("Record", ui());
    expect(card()).toBe(NO_LIBRARY);
    chrome.activeTab = OTHER;
    await chrome.clickIcon();
    await wait();
    expect(popup()).toContain(NO_LIBRARY);
    expect(card()).toBeNull();
  });

  it("is not made up when Chrome refuses a key press", async () => {
    chrome.invoked.delete(CALL);
    chrome.pressShortcut({ refused: true });
    await wait();
    expect(card()).toBeNull();
    await chrome.clickIcon();
    await wait();
    expect(popup()).not.toContain("click");
  });
});

describe("a call page without our script", () => {
  const RELOAD = "Reload the call page first.";

  it("has to be reloaded", async () => {
    await chrome.clickIcon();
    await wait(1_500);
    expect(popup()).toContain(RELOAD);
    await press("Start recording", document.getElementById("app"));
    expect(popup()).toContain("Stop recording");
  });

  it("may only be loading still", async () => {
    const tab = chrome.tabs.get(CALL);
    if (tab) tab.status = "loading";
    await chrome.clickIcon();
    await wait(3_000);
    expect(popup()).not.toContain(RELOAD);

    await chrome.openPage(CALL);
    if (tab) tab.status = "complete";
    await wait(1_500);
    expect(popup()).not.toContain(RELOAD);
    await press("Start recording", document.getElementById("app"));
    expect(chrome.popupOpen).toBe(false);
  });
});
