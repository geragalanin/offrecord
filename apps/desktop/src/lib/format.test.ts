import { describe, expect, it } from "vitest";
import type { UsageRecord } from "./api";
import { either, formatAgo, fromLocalInput, meetingCost, oneLine, toLocalInput } from "./format";

const now = Date.UTC(2026, 11, 10, 18, 0);
const ago = (minutes: number) => formatAgo(now - minutes * 60_000, now);

describe("formatAgo", () => {
  it("counts minutes, hours and days", () => {
    expect(ago(0)).toBe("just now");
    expect(ago(1)).toBe("a minute ago");
    expect(ago(59)).toBe("59 minutes ago");
    expect(ago(60)).toBe("an hour ago");
    expect(ago(23 * 60)).toBe("23 hours ago");
    expect(ago(24 * 60)).toBe("yesterday");
    expect(ago(6 * 24 * 60)).toBe("6 days ago");
  });

  it("gives the date after a week", () => {
    expect(ago(8 * 24 * 60)).toMatch(/^on /);
  });

  it("treats a time ahead of the clock as now", () => {
    expect(ago(-5)).toBe("just now");
  });
});

describe("either", () => {
  it("joins names into a choice", () => {
    expect(either([])).toBe("");
    expect(either(["xAI"])).toBe("xAI");
    expect(either(["xAI", "OpenRouter"])).toBe("xAI or OpenRouter");
    expect(either(["xAI", "OpenRouter", "Deepgram"])).toBe("xAI, OpenRouter or Deepgram");
  });
});

describe("oneLine", () => {
  it("turns pasted line breaks into spaces", () => {
    expect(oneLine("Weekly sync\nwith Acme")).toBe("Weekly sync with Acme");
    expect(oneLine("Weekly sync \r\n\r\n  with Acme")).toBe("Weekly sync with Acme");
    expect(oneLine("Weekly sync\n")).toBe("Weekly sync ");
  });

  it("keeps the spaces someone types", () => {
    expect(oneLine("Weekly  sync ")).toBe("Weekly  sync ");
  });
});

describe("meetingCost", () => {
  const record = (kind: UsageRecord["kind"], cost_usd: number | null): UsageRecord => ({
    at: "2026-12-16T01:38:40Z",
    kind,
    provider: "anthropic",
    model: "m",
    cost_usd,
  });

  it("adds up each kind of work", () => {
    expect(
      meetingCost([
        record("transcription", 0.068),
        record("speaker_names", 0.0415),
        record("speaker_names", 0.0445),
        record("notes", 0.0313),
      ]),
    ).toEqual({
      spent: "$0.19 spent",
      details: "Transcription $0.07 · Notes $0.03 · Names from the video $0.09",
    });
  });

  it("leaves out names that cost nothing", () => {
    expect(meetingCost([record("transcription", 0.1), record("speaker_names", 0)]).details).toBe(
      "Transcription $0.10 · Notes $0",
    );
  });

  it("says when a price is unknown instead of $0", () => {
    expect(meetingCost([record("transcription", 0.1), record("notes", null)])).toEqual({
      spent: "$0.10 + unknown price",
      details: "Transcription $0.10 · Notes: price unknown",
    });
    expect(meetingCost([record("notes", 0.03), record("notes", null)]).details).toBe(
      "Transcription $0 · Notes $0.03 and some at an unknown price",
    );
    expect(meetingCost([record("notes", null)]).spent).toBe("Price unknown");
    // Free notes of a local model don't make the rest free.
    expect(meetingCost([record("transcription", null), record("notes", 0)])).toEqual({
      spent: "Price unknown",
      details: "Transcription: price unknown · Notes $0",
    });
    expect(meetingCost([record("notes", 0)]).spent).toBe("$0 spent");
  });
});

describe("datetime-local values", () => {
  it("go both ways in local time", () => {
    const at = new Date(2025, 2, 4, 15, 30).toISOString();
    expect(toLocalInput(at)).toBe("2025-03-04T15:30");
    expect(fromLocalInput("2025-03-04T15:30")).toBe(at);
  });

  it("drop the seconds", () => {
    const at = new Date(2025, 2, 4, 15, 30, 42).toISOString();
    expect(toLocalInput(at)).toBe("2025-03-04T15:30");
  });

  it("are nothing until the date and time are whole", () => {
    expect(fromLocalInput("")).toBeNull();
    expect(fromLocalInput("2025-03-04")).toBeNull();
    expect(fromLocalInput("2025-13-40T25:00")).toBeNull();
  });
});
