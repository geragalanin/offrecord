import { expect, it } from "vitest";
import config from "../../src-tauri/tauri.conf.json";

// The dev server and the mocks run without the policy, so something it blocks
// is missing only in a built app.
it("lets the windows load only what is on this computer", () => {
  const policy: Record<string, string[]> = config.app.security.csp;
  expect(policy["default-src"]).toEqual(["'none'"]);
  expect(policy["script-src"]).toEqual(["'self'"]);
  const local = [
    "'none'",
    "'self'",
    "'unsafe-inline'",
    "data:",
    // Commands and library files; on Windows they have an http address.
    "ipc:",
    "http://ipc.localhost",
    "asset:",
    "http://asset.localhost",
  ];
  for (const source of Object.values(policy).flat()) expect(local).toContain(source);
});
