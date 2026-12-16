/** How often a running worker looks at the folder while there is nothing new. */
const CHECK_MS = 60_000;
/** A call page that has just loaded answers only after a moment. */
const SETTLE_MS = 1000;

interface Extension {
  /** The version Chrome runs, as in the manifest's `version_name`. */
  running: string;
  /** The version of the app's helper, which the app installs when it starts. */
  appVersion: () => Promise<string | undefined>;
  /** A reload would take something away from the user now. */
  inUse: () => Promise<boolean>;
}

/**
 * The version in the extension's folder; `null` while the app is being
 * replaced, and when this Chrome is too old for it: Chrome would switch the
 * extension off instead of keeping the version that works.
 */
async function versionOnDisk(): Promise<string | null> {
  try {
    const url = browser.runtime.getURL("/manifest.json" as "/popup.html");
    const manifest = await (await fetch(url, { cache: "no-store" })).json();
    const chrome = Number(navigator.userAgent.match(/Chrome\/(\d+)/)?.[1]);
    if (Number.parseInt(manifest.minimum_chrome_version, 10) > chrome) return null;
    return manifest.version_name ?? manifest.version ?? null;
  } catch {
    return null;
  }
}

/**
 * Returns the check that moves the extension to the version the app came with.
 * Chrome reads an extension loaded from a folder only when it starts, and the
 * browser may stay open for weeks after the app has updated itself.
 *
 * The manifest alone doesn't tell that the folder is complete, and Chrome
 * switches off an extension that it reloads from a half-written one, until the
 * user reloads it by hand. The app copies its helper only once it runs, with
 * all its files in place, so the two versions must agree.
 */
export function selfUpdater({ running, appVersion, inUse }: Extension): () => Promise<void> {
  let checkedAt = Number.NEGATIVE_INFINITY;
  let checking = false;

  return async () => {
    if (checking || Date.now() - checkedAt < CHECK_MS) return;
    checking = true;
    checkedAt = Date.now();
    try {
      const next = await versionOnDisk();
      if (!next || next === running) return;
      if (await inUse()) {
        // Look again as soon as a page is opened or closed.
        checkedAt = Number.NEGATIVE_INFINITY;
        return;
      }
      if ((await appVersion()) !== next) return;
      await new Promise((resolve) => setTimeout(resolve, SETTLE_MS));
      // Nothing may be awaited between this answer and the reload.
      if (await inUse()) {
        checkedAt = Number.NEGATIVE_INFINITY;
        return;
      }
      browser.runtime.reload();
    } finally {
      checking = false;
    }
  };
}
