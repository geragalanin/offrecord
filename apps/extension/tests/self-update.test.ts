// @vitest-environment-options {"url": "https://meet.google.com/abc-defg-hij"}
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { FakeChrome } from "./fake-chrome";

const CALL = 7;
const OTHER = 8;
const NEXT = "1.0.0-rc.2";

let chrome: FakeChrome;

const wait = (ms = 5000) => vi.advanceTimersByTimeAsync(ms);

/** The app has updated itself and runs again. */
function updateApp(): void {
  chrome.onDisk = NEXT;
  chrome.app.host_version = NEXT;
}

/** The user opens a page in the other tab. */
async function browse(): Promise<void> {
  chrome.pageStatus(OTHER, "loading");
  chrome.pageStatus(OTHER, "complete");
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
  chrome.tabs.set(OTHER, { id: OTHER, url: "https://example.com/", status: "complete" });
  chrome.activeTab = OTHER;
  await chrome.startWorker();
  await wait(60_000);
});

afterEach(() => {
  chrome.closePopup();
  document.body.innerHTML = "";
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

describe("after an update of the app", () => {
  it("reloads the extension when the user opens the next page", async () => {
    await browse();
    expect(chrome.reload).not.toHaveBeenCalled();
    await wait(60_000);
    updateApp();
    await browse();
    expect(chrome.reload).toHaveBeenCalledOnce();
  });

  it("waits until the new app has started, with all its files in place", async () => {
    chrome.onDisk = null;
    await browse();
    await wait(60_000);
    chrome.onDisk = NEXT;
    await browse();
    expect(chrome.reload).not.toHaveBeenCalled();
    await wait(60_000);
    updateApp();
    await browse();
    expect(chrome.reload).toHaveBeenCalledOnce();
  });

  it("leaves an extension loaded from another folder alone", async () => {
    chrome.app.host_version = NEXT;
    await browse();
    expect(chrome.reload).not.toHaveBeenCalled();
  });

  it("waits for the call page to be closed, also after the call was recorded", async () => {
    chrome.tabs.set(CALL, {
      id: CALL,
      url: "https://meet.google.com/abc-defg-hij",
      status: "complete",
    });
    chrome.activeTab = CALL;
    await chrome.openPage(CALL);
    updateApp();
    await browse();
    chrome.pressShortcut();
    await wait();
    expect(chrome.commands.map((c) => c.type)).toContain("start");
    await browse();
    chrome.pressShortcut();
    await wait();
    await browse();
    expect(chrome.reload).not.toHaveBeenCalled();
    chrome.closeTab(CALL);
    await wait();
    expect(chrome.reload).toHaveBeenCalledOnce();
  });

  it("waits for a page that is still loading, which may be a call", async () => {
    updateApp();
    chrome.tabs.set(CALL, { id: CALL, url: "https://meet.google.com/", status: "loading" });
    await browse();
    expect(chrome.reload).not.toHaveBeenCalled();
  });

  it("does not reload under a start that began while it was looking", async () => {
    updateApp();
    chrome.app.delay = 500;
    chrome.pageStatus(OTHER, "complete");
    await wait(100);
    chrome.pressShortcut();
    await wait();
    expect(chrome.commands.map((c) => c.type)).toEqual(["start"]);
    expect(chrome.reload).not.toHaveBeenCalled();
  });

  it("does not close the popup or the setup page", async () => {
    updateApp();
    await chrome.clickIcon();
    chrome.openSetup();
    await browse();
    chrome.closePopup();
    await browse();
    expect(chrome.reload).not.toHaveBeenCalled();
    chrome.closeSetup();
    await browse();
    expect(chrome.reload).toHaveBeenCalledOnce();
  });

  it("keeps an error until the user has seen it", async () => {
    chrome.app.library_configured = false;
    chrome.pressShortcut();
    await wait();
    updateApp();
    await browse();
    expect(chrome.reload).not.toHaveBeenCalled();
    await chrome.clickIcon();
    await wait();
    chrome.closePopup();
    await browse();
    expect(chrome.reload).toHaveBeenCalledOnce();
  });
});
