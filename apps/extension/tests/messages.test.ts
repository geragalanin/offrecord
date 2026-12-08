import { describe, expect, it } from "vitest";
import { defaultMode } from "@/lib/messages";

describe("defaultMode", () => {
  it("uses the app's choice for the service, video when it has none", () => {
    const host = { ok: true, modes: { "google-meet": "audio" as const } };
    expect(defaultMode(host, "google-meet", "video")).toBe("audio");
    expect(defaultMode(host, "microsoft-teams", "audio")).toBe("video");
    expect(defaultMode(host, "browser-tab", "audio")).toBe("video");
  });

  it("keeps the last mode when the app can't say", () => {
    expect(defaultMode({ ok: true }, "google-meet", "audio")).toBe("audio");
    expect(defaultMode({ ok: false, modes: {} }, "google-meet", "audio")).toBe("audio");
    expect(defaultMode(null, "google-meet", "video")).toBe("video");
  });
});
