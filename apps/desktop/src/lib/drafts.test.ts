import { expect, it } from "vitest";
import { dropDraft, keepDraft, openDraft } from "./drafts";

const draft = (text: string, name = "") => ({ text, keep: !!name, name, saved: "" });

it("keeps what was typed apart by meeting and by what it started with", () => {
  keepDraft("a", "", draft("A long text", "Email"));
  keepDraft("a", "Write an email.", draft("Write a short email."));
  expect(openDraft("a", "")).toEqual(draft("A long text", "Email"));
  expect(openDraft("a", "Write an email.")).toEqual(draft("Write a short email."));
  expect(openDraft("a", "Write a post.")).toEqual(draft("Write a post."));
  expect(openDraft("b", "")).toEqual(draft(""));
  // Cancel in one of them is about that one.
  dropDraft("a", "Write an email.");
  expect(openDraft("a", "Write an email.")).toEqual(draft("Write an email."));
  expect(openDraft("a", "").text).toBe("A long text");
});

it("goes back to the first words from an emptied field", () => {
  keepDraft("c", "Write an email.", draft("Write"));
  keepDraft("c", "Write an email.", draft(" "));
  expect(openDraft("c", "Write an email.").text).toBe("Write an email.");
});
