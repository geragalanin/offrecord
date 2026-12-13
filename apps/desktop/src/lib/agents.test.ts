import { describe, expect, it } from "vitest";
import { setupPrompt } from "./agents";

describe("setupPrompt", () => {
  it("gives the same command as text and as JSON", () => {
    for (const path of [
      "/Users/me/Library/Application Support/Offrecord/bin/offrecord-mcp",
      "C:\\Users\\me\\AppData\\Roaming\\Offrecord\\bin\\offrecord-mcp.exe",
    ]) {
      const lines = setupPrompt(path).split("\n");
      expect(lines).toContain(`- command: ${path}`);
      const json = lines.find((line) => line.startsWith("{")) ?? "";
      expect(JSON.parse(json)).toEqual({ mcpServers: { offrecord: { command: path } } });
    }
  });
});
