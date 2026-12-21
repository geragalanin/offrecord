import { describe, expect, it } from "vitest";
import type { MeetingWork, StageStatus, Transcript } from "./api";
import { notesStatus, writingNotes } from "./notesStatus";

const transcript = { segments: [] } as unknown as Transcript;

const WORK: (MeetingWork | null)[] = [
  null,
  { kind: "transcribing" },
  { kind: "reading_names", notes_follow: true },
  { kind: "reading_names", notes_follow: false },
  { kind: "writing_notes" },
  { kind: "keeping_audio" },
];

const facts = (
  work: MeetingWork | null,
  over: {
    transcript?: Transcript | null;
    notes?: string;
    status?: StageStatus;
    transcribe?: StageStatus;
  } = {},
) => ({
  work,
  transcript: over.transcript === undefined ? transcript : over.transcript,
  summary_markdown: over.notes ?? null,
  meeting: {
    stages: {
      transcribe: { status: over.transcribe ?? "done" },
      summarize: {
        status: over.status ?? "pending",
        error: over.status === "failed" ? "HTTP 402" : undefined,
      },
    },
  },
});

const texts = (...args: Parameters<typeof notesStatus>) => notesStatus(...args).map((s) => s.text);

describe("notesStatus", () => {
  it("says that the notes follow the names only when they do", () => {
    const follow: MeetingWork = { kind: "reading_names", notes_follow: true };
    expect(texts(facts(follow), null)).toEqual([
      "Notes come next, once the speakers' names are read from the video.",
    ]);
    expect(texts(facts(follow, { notes: "# Old" }), null)[0]).toMatch(/^New notes come next/);
    const asked = texts(facts({ kind: "reading_names", notes_follow: false }), null);
    expect(asked.join()).not.toContain("come next");
  });

  it("never leaves the button off without a reason, nor gives two while the app works", () => {
    for (const work of WORK)
      for (const has of [transcript, null])
        for (const status of ["pending", "running", "done", "failed"] as const)
          for (const llmError of [null, "No provider"]) {
            const f = facts(work, { transcript: has, status });
            const said = notesStatus(f, llmError);
            const off = !has || !!llmError || !!work || writingNotes(f);
            const state = JSON.stringify({ work, has: !!has, status, llmError });
            if (off) expect(said.length, state).toBeGreaterThan(0);
            if (work) expect(said, state).toHaveLength(1);
          }
  });

  it("asks to transcribe only when that can be done", () => {
    const todo = (work: MeetingWork | null) =>
      notesStatus(facts(work, { transcript: null }), null).some((s) => s.kind === "todo");
    expect(WORK.filter(todo)).toEqual([null]);
    // By the command line tool, say: the app itself has no work with it.
    const elsewhere = facts(null, { transcript: null, transcribe: "running" });
    expect(notesStatus(elsewhere, null)).toEqual([
      expect.objectContaining({ kind: "info", text: expect.stringContaining("being transcribed") }),
    ]);
  });

  it("shows the error of earlier notes only when nothing is going on", () => {
    const failed = (work: MeetingWork | null) =>
      texts(facts(work, { status: "failed" }), null).includes("HTTP 402");
    expect(WORK.filter(failed)).toEqual([null]);
    // The same problem isn't said twice.
    expect(texts(facts(null, { status: "failed" }), "HTTP 402")).toEqual(["HTTP 402"]);
  });
});
