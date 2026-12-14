import type { Participant } from "@offrecord/protocol";
import { describe, expect, it } from "vitest";
import type { CallParticipants, RecorderState } from "@/lib/messages";
import { ParticipantHints } from "@/lib/participants";

const anna: Participant = { id: "a", name: "Anna Petrova", is_self: false };
const vera: Participant = { id: "v", name: "Vera Sokolova", is_self: true };
const recording: RecorderState = { status: "recording", tabId: 1, sessionId: "first" };

/** Looks every second like the content script and collects what is sent. */
function watch(hints = new ParticipantHints(), from = 1_000_000) {
  let now = from;
  return (seconds: number, list: CallParticipants, recorder = recording, inCall = true) => {
    const sent = [];
    for (let i = 0; i < seconds; i++) {
      now += 1000;
      const hint = hints.next(recorder, { inCall }, now, () => list);
      if (hint) sent.push(hint);
    }
    return sent;
  };
}

describe("participant hints", () => {
  it("sends a list once two looks agree, and again only when it changes", () => {
    const run = watch();
    const alone = { participants: [vera], others: 0 };
    const both = { participants: [vera, anna], others: 1 };
    expect(run(4, alone)).toEqual([]);
    expect(run(60, alone)).toMatchObject([
      { kind: "participants", participants: [vera], others: 0 },
    ]);
    expect(run(60, both)).toMatchObject([{ participants: [anna, vera], others: 1 }]);
    // The same people in other places.
    expect(run(60, { participants: [anna, vera], others: 1 })).toEqual([]);
    expect(run(60, { participants: [anna, vera], others: 2 })).toHaveLength(1);
  });

  it("leaves out what the page shows for a moment", () => {
    const run = watch();
    const both = { participants: [anna, vera], others: 1 };
    expect(run(20, both)).toHaveLength(1);
    // Anna shares her screen: it is counted before its tile says what it is.
    const label = { ...anna, id: "s", name: "Anna Petrova (Presentation)" };
    expect(run(5, { participants: [anna, label, vera], others: 2 })).toEqual([]);
    expect(run(20, both)).toEqual([]);
  });

  it("notices one more person while the one in front keeps changing", () => {
    const run = watch();
    const front = (name: string, others: number) => ({
      participants: [{ id: name, name, is_self: false }, vera],
      others,
    });
    const sent = ["Anna", "Boris", "Anna", "Boris"].flatMap((name) => run(5, front(name, 2)));
    expect(sent).toMatchObject([{ participants: [vera], others: 2 }]);
    expect(["Anna", "Boris"].flatMap((name) => run(5, front(name, 3)))).toMatchObject([
      { participants: [vera], others: 3 },
    ]);
  });

  it("does not lose a list that was ready before the recorder", () => {
    const run = watch();
    const both = { participants: [anna, vera], others: 1 };
    expect(run(30, both, { ...recording, status: "starting" })).toEqual([]);
    expect(run(30, both)).toHaveLength(1);
  });

  it("does not look before the user has joined", () => {
    const run = watch();
    expect(run(60, { participants: [] }, recording, false)).toEqual([]);
    expect(run(30, { participants: [anna, vera], others: 1 })).toHaveLength(1);
  });

  it("gives every recording its own list", () => {
    const run = watch();
    const both = { participants: [anna, vera], others: 1 };
    expect(run(30, both)).toHaveLength(1);
    expect(run(30, both, { status: "idle" })).toEqual([]);
    expect(run(30, both, { ...recording, sessionId: "second" })).toHaveLength(1);
  });

  it("says that the page stopped telling who is there", () => {
    const run = watch();
    expect(run(30, { participants: [anna, vera], others: 1 })).toHaveLength(1);
    const [hint] = run(30, { participants: [] });
    expect(hint).toMatchObject({ kind: "participants", participants: [] });
    expect(JSON.stringify(hint)).not.toContain("others");
  });
});
