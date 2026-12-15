/** The keyboard shortcut that starts and stops a recording (wxt.config.ts names it too). */
export const TOGGLE_COMMAND = "toggle-recording";

/** The way Chrome writes it ("⌥⇧R", "Alt+Shift+R"), or `null` when it has none. */
export async function toggleShortcut(): Promise<string | null> {
  const commands = await browser.commands.getAll();
  return commands.find((c) => c.name === TOGGLE_COMMAND)?.shortcut || null;
}
