import { expect, it } from "vitest";
import bunLock from "../../../../bun.lock?raw";
import cargoLock from "../../../../Cargo.lock?raw";

// A crate and an npm package of Tauri's have to share their major and minor
// version. `tauri build` is meant to check that, but it asks `npm list`, which
// finds nothing in a Bun workspace: this test is the only check there is.
it("has the same versions of Tauri in Rust and in npm", () => {
  const crates = new Map<string, string>();
  for (const [, name = "", version = ""] of cargoLock.matchAll(
    /^name = "(tauri(?:-plugin-[a-z-]+)?)"\r?\nversion = "(\d+\.\d+)\./gm,
  )) {
    crates.set(name, version);
  }
  const packages = new Map<string, string>();
  for (const [, name = "", version = ""] of bunLock.matchAll(
    /^ +"@tauri-apps\/(api|plugin-[a-z-]+)": \["@tauri-apps\/[a-z-]+@(\d+\.\d+)\./gm,
  )) {
    packages.set(name === "api" ? "tauri" : `tauri-${name}`, version);
  }

  expect(packages.has("tauri")).toBe(true);
  for (const [name, version] of packages) {
    expect(version, `${name} in npm and in Rust`).toBe(crates.get(name));
  }
});
