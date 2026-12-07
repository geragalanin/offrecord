import { describe, expect, it } from "vitest";
import { newSessionId } from "@/lib/ids";
import { formatDuration, pickMimeType } from "@/lib/media";

describe("media helpers", () => {
  it("prefers MP4 and falls back to WebM", () => {
    expect(pickMimeType("video", () => true)).toBe("video/mp4;codecs=avc1.42E01F,mp4a.40.2");
    expect(pickMimeType("video", (t) => t.startsWith("video/webm"))).toBe(
      "video/webm;codecs=vp9,opus",
    );
    expect(pickMimeType("audio", (t) => t.includes("opus"))).toBe("audio/webm;codecs=opus");
    expect(() => pickMimeType("audio", () => false)).toThrow();
  });

  it("formats durations", () => {
    expect(formatDuration(0)).toBe("0:00");
    expect(formatDuration(65_000)).toBe("1:05");
    expect(formatDuration(3_725_000)).toBe("1:02:05");
  });

  it("session ids are valid host directory names and sort by time", () => {
    const a = newSessionId(1_700_000_000_000);
    const b = newSessionId(1_700_000_000_001);
    expect(a).toMatch(/^[a-z0-9]{26}$/);
    expect(a < b).toBe(true);
  });
});
