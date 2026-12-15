import {
  type ErrorCode,
  type HostMessage,
  PROTOCOL_VERSION,
  type SequencedMessage,
} from "@offrecord/protocol";
import { hostErrorMessage, NOT_RECEIVING_MESSAGE, SAVED_WITHOUT_END_MESSAGE } from "@/lib/errors";

type Unsequenced = SequencedMessage extends infer M
  ? M extends SequencedMessage
    ? Omit<M, "seq">
    : never
  : never;

/** Minimal port surface, so tests can provide a fake. */
export interface PortLike {
  postMessage(message: unknown): void;
  disconnect(): void;
  onMessage: { addListener(cb: (message: HostMessage) => void): void };
  onDisconnect: { addListener(cb: () => void): void };
}

export interface NativeLinkOptions {
  sessionId: string;
  connect: () => PortLike;
  /** Called for errors the recording cannot survive. */
  onFatal: (message: string) => void;
  /** Called when the connection state changes (for diagnostics/UI). */
  onConnectionChange?: (connected: boolean) => void;
  /** Bytes of unacknowledged data allowed in memory before giving up. */
  maxQueuedBytes?: number;
  retryDelaysMs?: number[];
  /**
   * How many errors in answer to `hello`, without a ready connection in
   * between, stop the recording. `session_busy` doesn't count. A host that
   * can't open the session (no access to the staging folder, a damaged
   * session) won't do better later.
   */
  maxHelloErrors?: number;
}

interface Queued {
  message: SequencedMessage;
  bytes: number;
}

/**
 * Reliable, ordered delivery of sequenced messages to the native host.
 *
 * Every message gets a `seq` and stays queued until the host acknowledges it.
 * After a reconnect the host reports `next_seq`; everything from there on is
 * resent in order.
 */
export class NativeLink {
  private port: PortLike | null = null;
  private ready = false;
  private closed = false;
  private saved = false;
  private failed = false;
  private received = false;
  private nextSeq = 1;
  private queue: Queued[] = [];
  private queuedBytes = 0;
  private attempt = 0;
  private helloErrors = 0;
  private drainWaiters: (() => void)[] = [];
  private readonly maxQueuedBytes: number;
  private readonly retryDelaysMs: number[];

  constructor(private readonly opts: NativeLinkOptions) {
    this.maxQueuedBytes = opts.maxQueuedBytes ?? 300 * 1024 * 1024;
    this.retryDelaysMs = opts.retryDelaysMs ?? [500, 1000, 2000, 5000];
  }

  /** The host acknowledged some of the recording's media. */
  get hasReceived(): boolean {
    return this.received;
  }

  get pending(): number {
    return this.queue.length;
  }

  connect(): void {
    if (this.closed) return;
    this.ready = false;
    let port: PortLike;
    try {
      port = this.opts.connect();
    } catch (e) {
      this.scheduleReconnect(String(e));
      return;
    }
    this.port = port;
    port.onMessage.addListener((msg) => this.onMessage(port, msg));
    port.onDisconnect.addListener(() => {
      if (this.port !== port) return;
      this.port = null;
      this.ready = false;
      this.opts.onConnectionChange?.(false);
      if (!this.closed) this.scheduleReconnect("disconnected");
    });
    port.postMessage({
      type: "hello",
      protocol: PROTOCOL_VERSION,
      session_id: this.opts.sessionId,
    });
  }

  /** Assigns the next `seq` and queues the message for delivery. */
  send(message: Unsequenced): void {
    // The app already saved the recording: nothing more can be added.
    if (this.saved) return;
    const full = { ...message, seq: this.nextSeq++ } as SequencedMessage;
    const bytes = full.type === "chunk" ? full.data.length : 256;
    this.queue.push({ message: full, bytes });
    this.queuedBytes += bytes;
    if (this.queuedBytes > this.maxQueuedBytes) {
      this.fail(NOT_RECEIVING_MESSAGE);
      return;
    }
    if (this.ready) this.port?.postMessage(full);
  }

  /** Resolves when every queued message is acknowledged, or after `timeoutMs`. */
  drain(timeoutMs: number): Promise<boolean> {
    // Nothing more will be delivered once closed.
    if (this.queue.length === 0 || this.closed) return Promise.resolve(this.queue.length === 0);
    return new Promise((resolve) => {
      const timer = setTimeout(() => resolve(this.queue.length === 0), timeoutMs);
      this.drainWaiters.push(() => {
        clearTimeout(timer);
        resolve(true);
      });
    });
  }

  close(): void {
    this.closed = true;
    this.port?.disconnect();
    this.port = null;
  }

  private onMessage(port: PortLike, msg: HostMessage): void {
    if (port !== this.port) return;
    switch (msg.type) {
      case "ready": {
        this.attempt = 0;
        this.helloErrors = 0;
        this.dropThrough(msg.next_seq - 1);
        this.ready = true;
        this.opts.onConnectionChange?.(true);
        for (const q of this.queue) port.postMessage(q.message);
        break;
      }
      case "ack":
        this.dropThrough(msg.seq);
        break;
      case "error":
        if (msg.code === "already_saved") {
          // A reconnect after the app moved the recording into the library.
          // Everything it can hold was saved; when not fatal, that includes
          // the stop, so nothing is lost.
          this.saved = true;
          this.closed = true;
          port.disconnect();
          this.port = null;
          this.dropThrough(Number.POSITIVE_INFINITY, false);
          if (msg.fatal) {
            console.warn(`Offrecord: ${msg.message}`);
            this.opts.onFatal(SAVED_WITHOUT_END_MESSAGE);
          }
        } else if (msg.fatal) {
          // Before `ready` nothing can be delivered on this link any more.
          if (!this.ready) this.close();
          this.fatal(msg.code, msg.message);
        } else if (
          !this.ready &&
          msg.code !== "session_busy" &&
          ++this.helloErrors >= (this.opts.maxHelloErrors ?? 5)
        ) {
          this.close();
          this.fatal(msg.code, msg.message);
        } else if (!this.ready || msg.code === "sequence_gap" || msg.code === "no_session") {
          // Re-sync: a fresh hello makes the host report its next_seq again.
          // Before `ready` the error answers the hello: the host couldn't
          // open the session yet (the app may be finalizing it), and this
          // connection would never become ready.
          port.disconnect();
          this.port = null;
          this.scheduleReconnect(msg.message);
        }
        break;
      case "status":
        break;
    }
  }

  private dropThrough(seq: number, delivered = true): void {
    while (this.queue.length > 0 && (this.queue[0]?.message.seq ?? Infinity) <= seq) {
      const q = this.queue.shift();
      if (!q) break;
      this.queuedBytes -= q.bytes;
      // Only media counts: `start` alone gives the app nothing to save.
      if (delivered && q.message.type === "chunk") this.received = true;
    }
    if (this.queue.length === 0) {
      const waiters = this.drainWaiters;
      this.drainWaiters = [];
      for (const w of waiters) w();
    }
  }

  private fatal(code: ErrorCode, message: string): void {
    // While the recording stops, a resent message can fail the same way.
    if (this.failed) return;
    console.warn(`Offrecord: the native host failed (${code}): ${message}`);
    this.fail(hostErrorMessage(code));
  }

  /** Reports the first error the recording can't survive, once. */
  private fail(message: string): void {
    if (this.failed) return;
    this.failed = true;
    this.opts.onFatal(message);
  }

  private scheduleReconnect(reason: string): void {
    const delay = this.retryDelaysMs[Math.min(this.attempt, this.retryDelaysMs.length - 1)] ?? 1000;
    this.attempt++;
    console.warn(`Offrecord: native host connection lost (${reason}); retrying in ${delay} ms`);
    setTimeout(() => this.connect(), delay);
  }
}
