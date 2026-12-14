import { describe, expect, it } from "vitest";
import { either, formatAgo } from "./format";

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
