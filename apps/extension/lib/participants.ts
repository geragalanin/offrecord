import type { HintEvent } from "@offrecord/protocol";
import type { CallParticipants, CallState, RecorderState } from "./messages";

const LOOK_EVERY_MS = 5000;

/**
 * Decides what of the looks at the call page goes into the recording: one hint
 * per change, with what two looks in a row agree on. A call app updates its
 * tiles and its count of people a moment apart, so a single look may count
 * somebody who has just left.
 */
export class ParticipantHints {
  private session: string | undefined;
  private lookedAt = 0;
  private last: CallParticipants | undefined;
  private sent = "";

  /** The hint to send now, if any. `look` reads the page; it runs only when it is time to. */
  next(
    recorder: RecorderState,
    call: Pick<CallState, "inCall">,
    now: number,
    look: () => CallParticipants,
  ): HintEvent | null {
    // A hint that comes before the recorder runs is dropped, and the list may
    // never change again. Before the user joins there is nobody to see.
    if (recorder.status !== "recording" || !call.inCall) return null;
    if (recorder.sessionId !== this.session) {
      this.session = recorder.sessionId;
      this.lookedAt = 0;
      this.last = undefined;
      this.sent = "";
    }
    if (now - this.lookedAt < LOOK_EVERY_MS) return null;
    this.lookedAt = now;

    const before = this.last;
    const seen = look();
    this.last = seen;
    if (!before || before.others !== seen.others) return null;
    // The person in front may change at every look; whoever stays counts.
    const stayed = new Set(before.participants.map((p) => JSON.stringify(p)));
    const participants = seen.participants
      .filter((p) => stayed.has(JSON.stringify(p)))
      .sort((a, b) => (a.id < b.id ? -1 : 1));
    const key = JSON.stringify([participants, seen.others]);
    if (key === this.sent) return null;
    this.sent = key;
    return { kind: "participants", t: now, participants, others: seen.others };
  }
}
