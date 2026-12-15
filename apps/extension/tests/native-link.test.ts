import type { HostMessage } from "@offrecord/protocol";
import { describe, expect, it, vi } from "vitest";
import { hostErrorMessage, SAVED_WITHOUT_END_MESSAGE } from "@/lib/errors";
import { NativeLink, type PortLike } from "@/lib/native-link";

class FakePort implements PortLike {
  sent: { type: string; seq?: number }[] = [];
  private messageListeners: ((m: HostMessage) => void)[] = [];
  private disconnectListeners: (() => void)[] = [];
  onMessage = { addListener: (cb: (m: HostMessage) => void) => this.messageListeners.push(cb) };
  onDisconnect = { addListener: (cb: () => void) => this.disconnectListeners.push(cb) };
  postMessage(message: unknown) {
    this.sent.push(message as { type: string; seq?: number });
  }
  disconnect() {}
  receive(m: HostMessage) {
    for (const l of this.messageListeners) l(m);
  }
  drop() {
    for (const l of this.disconnectListeners) l();
  }
}

const ready = (next_seq: number): HostMessage => ({
  type: "ready",
  protocol: 1,
  session_id: "s",
  next_seq,
  resumed: next_seq > 1,
  completed: false,
});

describe("NativeLink", () => {
  it("queues until ready, then delivers in order and drains on acks", async () => {
    const port = new FakePort();
    const link = new NativeLink({ sessionId: "s", connect: () => port, onFatal: vi.fn() });
    link.connect();
    link.send({ type: "chunk", segment: 0, data: "AA" });
    link.send({ type: "chunk", segment: 0, data: "BB" });
    expect(port.sent.map((m) => m.type)).toEqual(["hello"]);

    port.receive(ready(1));
    expect(port.sent.slice(1).map((m) => m.seq)).toEqual([1, 2]);

    const drained = link.drain(1000);
    port.receive({ type: "ack", seq: 1 });
    expect(link.pending).toBe(1);
    port.receive({ type: "ack", seq: 2 });
    await expect(drained).resolves.toBe(true);
  });

  it("resends the unacknowledged tail after a reconnect", () => {
    vi.useFakeTimers();
    const ports: FakePort[] = [];
    const link = new NativeLink({
      sessionId: "s",
      connect: () => {
        const p = new FakePort();
        ports.push(p);
        return p;
      },
      onFatal: vi.fn(),
      retryDelaysMs: [10],
    });
    link.connect();
    ports[0]?.receive(ready(1));
    link.send({ type: "chunk", segment: 0, data: "A" });
    link.send({ type: "chunk", segment: 0, data: "B" });
    link.send({ type: "chunk", segment: 0, data: "C" });
    ports[0]?.receive({ type: "ack", seq: 1 });
    ports[0]?.drop();
    vi.advanceTimersByTime(20);

    // The host had already stored seq 2 before the connection dropped.
    ports[1]?.receive(ready(3));
    const resent = ports[1]?.sent.filter((m) => m.type === "chunk").map((m) => m.seq);
    expect(resent).toEqual([3]);
    expect(link.pending).toBe(1);
    vi.useRealTimers();
  });

  it("finishes when the app already saved the recording", async () => {
    vi.useFakeTimers();
    const ports: FakePort[] = [];
    const onFatal = vi.fn();
    const link = new NativeLink({
      sessionId: "s",
      connect: () => {
        const p = new FakePort();
        ports.push(p);
        return p;
      },
      onFatal,
      retryDelaysMs: [10],
    });
    link.connect();
    ports[0]?.receive(ready(1));
    link.send({ type: "stop", ended_at_ms: 1, reason: "user" });
    const drained = link.drain(30_000);
    // The stop's ack is lost, and the app finalizes before the reconnect.
    ports[0]?.drop();
    vi.advanceTimersByTime(10);
    ports[1]?.receive({
      type: "error",
      code: "already_saved",
      message: "the recording is already saved",
      fatal: false,
    });
    await expect(drained).resolves.toBe(true);
    expect(onFatal).not.toHaveBeenCalled();
    link.send({ type: "timeline", event: { kind: "mute", t: 1, muted: true } });
    expect(link.pending).toBe(0);
    vi.advanceTimersByTime(1000);
    expect(ports).toHaveLength(2);
    vi.useRealTimers();
  });

  it("stops when the app saved the recording without its end", () => {
    const port = new FakePort();
    const onFatal = vi.fn();
    const link = new NativeLink({ sessionId: "s", connect: () => port, onFatal });
    link.connect();
    link.send({ type: "chunk", segment: 0, data: "AA" });
    port.receive({
      type: "error",
      code: "already_saved",
      message: "saved without its end",
      fatal: true,
    });
    expect(onFatal).toHaveBeenCalledWith(SAVED_WITHOUT_END_MESSAGE);
    expect(link.pending).toBe(0);
  });

  it("tries again when the host can't open the session yet", () => {
    vi.useFakeTimers();
    const ports: FakePort[] = [];
    const link = new NativeLink({
      sessionId: "s",
      connect: () => {
        const p = new FakePort();
        ports.push(p);
        return p;
      },
      onFatal: vi.fn(),
      retryDelaysMs: [10],
    });
    link.connect();
    ports[0]?.receive({
      type: "error",
      code: "io",
      message: "session is open elsewhere",
      fatal: false,
    });
    vi.advanceTimersByTime(10);
    expect(ports).toHaveLength(2);
    expect(ports[1]?.sent.map((m) => m.type)).toEqual(["hello"]);
    vi.useRealTimers();
  });

  it("gives up when the host keeps failing to open the session", async () => {
    vi.useFakeTimers();
    const ports: FakePort[] = [];
    const onFatal = vi.fn();
    const link = new NativeLink({
      sessionId: "s",
      connect: () => {
        const p = new FakePort();
        ports.push(p);
        return p;
      },
      onFatal,
      retryDelaysMs: [10],
      maxHelloErrors: 3,
    });
    link.connect();
    link.send({ type: "chunk", segment: 0, data: "AA" });
    const io = { type: "error", code: "io", message: "Permission denied", fatal: false } as const;
    // Busy for as long as the app finalizes: not counted.
    for (let i = 0; i < 10; i++) {
      ports.at(-1)?.receive({ type: "error", code: "session_busy", message: "busy", fatal: false });
      vi.advanceTimersByTime(10);
    }
    // A connection that became ready starts the count again.
    ports.at(-1)?.receive(io);
    vi.advanceTimersByTime(10);
    ports.at(-1)?.receive(ready(1));
    ports.at(-1)?.drop();
    vi.advanceTimersByTime(10);
    for (let i = 0; i < 2; i++) {
      ports.at(-1)?.receive(io);
      vi.advanceTimersByTime(10);
    }
    expect(onFatal).not.toHaveBeenCalled();
    ports.at(-1)?.receive(io);
    expect(onFatal).toHaveBeenCalledWith(hostErrorMessage("io"));
    const count = ports.length;
    vi.advanceTimersByTime(1000);
    expect(ports).toHaveLength(count);
    await expect(link.drain(30_000)).resolves.toBe(false);
    vi.useRealTimers();
  });

  it("stops at once on a fatal answer to hello, and logs the host's text", async () => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    const port = new FakePort();
    const onFatal = vi.fn();
    const link = new NativeLink({ sessionId: "s", connect: () => port, onFatal });
    link.connect();
    link.send({ type: "chunk", segment: 0, data: "AA" });
    port.receive({
      type: "error",
      code: "protocol_mismatch",
      message: "host speaks protocol 1",
      fatal: true,
    });
    expect(onFatal).toHaveBeenCalledWith(hostErrorMessage("protocol_mismatch"));
    expect(warn).toHaveBeenCalledWith(expect.stringContaining("host speaks protocol 1"));
    await expect(link.drain(30_000)).resolves.toBe(false);
    expect(link.hasReceived).toBe(false);
    warn.mockRestore();
  });

  it("reports a fatal error once, and knows what the host received", () => {
    const port = new FakePort();
    const onFatal = vi.fn();
    const link = new NativeLink({ sessionId: "s", connect: () => port, onFatal });
    link.connect();
    port.receive(ready(1));
    link.send({ type: "timeline", event: { kind: "mute", t: 1, muted: true } });
    link.send({ type: "chunk", segment: 0, data: "AA" });
    link.send({ type: "chunk", segment: 0, data: "BB" });
    // Only media counts as received.
    port.receive({ type: "ack", seq: 1 });
    expect(link.hasReceived).toBe(false);
    port.receive({ type: "ack", seq: 2 });
    port.receive({ type: "error", code: "io", message: "disk", seq: 3, fatal: true });
    port.receive({ type: "error", code: "io", message: "disk", seq: 3, fatal: true });
    expect(onFatal).toHaveBeenCalledTimes(1);
    expect(link.hasReceived).toBe(true);
  });

  it("counts media the host committed although its ack was lost", () => {
    vi.useFakeTimers();
    const ports: FakePort[] = [];
    const link = new NativeLink({
      sessionId: "s",
      connect: () => {
        const p = new FakePort();
        ports.push(p);
        return p;
      },
      onFatal: vi.fn(),
      retryDelaysMs: [10],
    });
    link.connect();
    ports[0]?.receive(ready(1));
    link.send({ type: "chunk", segment: 0, data: "AA" });
    ports[0]?.drop();
    vi.advanceTimersByTime(10);
    expect(link.hasReceived).toBe(false);
    ports[1]?.receive(ready(2));
    expect(link.hasReceived).toBe(true);
    vi.useRealTimers();
  });

  it("reports a full queue once", () => {
    const onFatal = vi.fn();
    const link = new NativeLink({
      sessionId: "s",
      connect: () => new FakePort(),
      onFatal,
      maxQueuedBytes: 3,
    });
    link.connect();
    link.send({ type: "chunk", segment: 0, data: "AAAA" });
    link.send({ type: "chunk", segment: 0, data: "BBBB" });
    expect(onFatal).toHaveBeenCalledTimes(1);
  });

  it("reports fatal host errors", () => {
    const port = new FakePort();
    const onFatal = vi.fn();
    const link = new NativeLink({ sessionId: "s", connect: () => port, onFatal });
    link.connect();
    port.receive({ type: "error", code: "low_disk_space", message: "full", fatal: true });
    expect(onFatal).toHaveBeenCalledWith(hostErrorMessage("low_disk_space"));
  });
});
