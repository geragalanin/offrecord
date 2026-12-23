import { describe, expect, it } from "vitest";
import type { MeetingWork, NotesFrom, StageStatus, Transcript } from "./api";
import { isWriting } from "./notes";
import { isComing, notesStatus, type Shown, whyNotNow } from "./notesStatus";

const transcript = { segments: [] } as unknown as Transcript;
const takeaways: NotesFrom = { template: "key-takeaways" };
const email: NotesFrom = { instructions: "Write an email." };

const WORK: (MeetingWork | null)[] = [
  null,
  { kind: "transcribing" },
  { kind: "reading_names", notes_follow: true },
  { kind: "reading_names", notes_follow: false },
  { kind: "writing_notes", from: null },
  { kind: "writing_notes", from: takeaways },
  { kind: "keeping_audio" },
  { kind: "deleting" },
];

const facts = (
  work: MeetingWork | null,
  over: {
    transcript?: Transcript | null;
    status?: StageStatus;
    from?: NotesFrom;
    transcribe?: StageStatus;
  } = {},
) => ({
  work,
  transcript: over.transcript === undefined ? transcript : over.transcript,
  meeting: {
    stages: {
      transcribe: { status: over.transcribe ?? "done" },
      summarize: {
        status: over.status ?? "pending",
        error: over.status === "failed" ? "HTTP 402" : undefined,
      },
      summarize_from: over.from,
    },
  },
});

const NAMES: Record<string, string> = {
  "general-notes": "General notes",
  "key-takeaways": "Key takeaways",
};
const shown = (kind: Shown["kind"] = "general-notes", written = false): Shown => ({
  kind,
  written,
  newest: true,
  usual: "general-notes",
  nameOf: (k) => (k === null ? "Custom notes" : (NAMES[k] ?? k)),
});

const texts = (f: ReturnType<typeof facts>, llmError: string | null = null, view = shown()) =>
  notesStatus(f, llmError, view).map((s) => s.text);

describe("notesStatus", () => {
  it("says that the notes follow the names only when they do", () => {
    const follow: MeetingWork = { kind: "reading_names", notes_follow: true };
    expect(texts(facts(follow))).toEqual([
      "Notes come next, once the speakers' names are read from the video.",
    ]);
    expect(texts(facts(follow), null, shown("general-notes", true))[0]).toMatch(
      /^New notes come next/,
    );
    const asked = texts(facts({ kind: "reading_names", notes_follow: false }));
    expect(asked.join()).not.toContain("come next");
  });

  it("never leaves the button off without a reason, nor gives two while the app works", () => {
    for (const work of WORK)
      for (const has of [transcript, null])
        for (const status of ["pending", "running", "done", "failed"] as const)
          for (const llmError of [null, "No provider"])
            for (const kind of ["general-notes", "key-takeaways", null]) {
              const f = facts(work, { transcript: has, status });
              const said = notesStatus(f, llmError, shown(kind));
              const off = !has || !!llmError || !!work || isWriting(f);
              const state = JSON.stringify({ work, has: !!has, status, llmError, kind });
              if (off) expect(said.length, state).toBeGreaterThan(0);
              if (work) expect(said, state).toHaveLength(1);
            }
  });

  it("asks to transcribe only when that can be done", () => {
    const todo = (work: MeetingWork | null) =>
      notesStatus(facts(work, { transcript: null }), null, shown()).some((s) => s.kind === "todo");
    expect(WORK.filter(todo)).toEqual([null]);
    // By the command line tool, say: the app itself has no work with it.
    const elsewhere = facts(null, { transcript: null, transcribe: "running" });
    expect(notesStatus(elsewhere, null, shown())).toEqual([
      expect.objectContaining({ kind: "info", text: expect.stringContaining("being transcribed") }),
    ]);
  });

  it("shows the error of earlier notes only when nothing is going on", () => {
    const failed = (work: MeetingWork | null) =>
      texts(facts(work, { status: "failed" })).includes("HTTP 402");
    expect(WORK.filter(failed)).toEqual([null]);
    // The same problem isn't said twice.
    expect(texts(facts(null, { status: "failed" }), "HTTP 402")).toEqual(["HTTP 402"]);
  });

  it("names the notes that are being written when others are on the screen", () => {
    const work: MeetingWork = { kind: "writing_notes", from: takeaways };
    const waiting = facts(work);
    expect(texts(waiting, null, shown("key-takeaways"))).toEqual(["Writing notes…"]);
    expect(texts(waiting)).toEqual(["Writing “Key takeaways”…"]);
    // By the command line tool: only the meeting's file tells.
    const elsewhere = facts(null, { status: "running", from: email });
    expect(texts(elsewhere)).toEqual(["Writing “Custom notes”…"]);
    expect(texts(elsewhere, null, shown(null))).toEqual(["Writing notes…"]);
    // Nobody said which: the usual ones, and no others.
    const usual = facts({ kind: "writing_notes", from: null });
    expect(texts(usual)).toEqual(["Writing notes…"]);
    expect(texts(usual, null, shown("key-takeaways"))).toEqual(["Writing “General notes”…"]);
    // What comes by itself is not what the user looks at.
    const names = facts({ kind: "reading_names", notes_follow: true });
    expect(texts(names, null, shown("key-takeaways"))[0]).toMatch(/^“General notes” comes next/);
  });

  it("says that notes failed only where they are", () => {
    const failed = facts(null, { status: "failed", from: takeaways });
    expect(texts(failed, null, shown("key-takeaways"))).toEqual(["HTTP 402"]);
    expect(texts(failed)).toEqual([]);
    // A meeting from before kinds doesn't say which.
    expect(texts(facts(null, { status: "failed" }))).toEqual(["HTTP 402"]);
    // Nor over an earlier version, which was written fine.
    const earlier = { ...shown("key-takeaways", true), newest: false };
    expect(texts(failed, null, earlier)).toEqual([]);
  });
});

describe("whyNotNow", () => {
  const why = (...[work, over, llmError]: [...Parameters<typeof facts>, (string | null)?]) =>
    whyNotNow(facts(work, over), llmError ?? null);

  it("has a reason exactly when nothing can be written", () => {
    for (const work of WORK)
      for (const has of [transcript, null])
        for (const status of ["pending", "running", "done", "failed"] as const)
          for (const llmError of [null, "No provider"]) {
            const f = facts(work, { transcript: has, status });
            const off = !has || !!llmError || !!work || isWriting(f);
            const state = JSON.stringify({ work, has: !!has, status, llmError });
            expect(!!whyNotNow(f, llmError), state).toBe(off);
          }
  });

  it("speaks of the notes that the user is asking for, not of the others", () => {
    expect(why({ kind: "writing_notes", from: takeaways })).toMatch(/^Other notes are being/);
    // Those that come by themselves are none of them.
    expect(why({ kind: "reading_names", notes_follow: true })).toMatch(/^The speakers' names are/);
    expect(why(null, { transcript: null })).toMatch(/Transcribe the meeting first\.$/);
    expect(why(null, {}, "No provider")).toBe("No provider");
    // That others failed is no reason.
    expect(why(null, { status: "failed", from: takeaways })).toBeNull();
  });
});

it("tells the kind that is on its way from the others", () => {
  const coming = (work: MeetingWork | null, kind: Shown["kind"]) =>
    isComing(facts(work), shown(kind));
  const written: MeetingWork = { kind: "writing_notes", from: takeaways };
  expect([coming(written, "key-takeaways"), coming(written, "general-notes")]).toEqual([
    true,
    false,
  ]);
  const usual: MeetingWork = { kind: "writing_notes", from: null };
  expect([coming(usual, "key-takeaways"), coming(usual, "general-notes")]).toEqual([false, true]);
  const names: MeetingWork = { kind: "reading_names", notes_follow: true };
  expect([coming(names, "key-takeaways"), coming(names, "general-notes")]).toEqual([false, true]);
  expect(coming({ kind: "reading_names", notes_follow: false }, "general-notes")).toBe(false);
  expect(coming(null, "general-notes")).toBe(false);
});
