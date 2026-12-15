import type { HintEvent, StartInfo, StopReason, TimelineEvent } from "@offrecord/protocol";
import { notSavedMessage, RECORDER_FAILED_MESSAGE, savedMessage } from "./errors";
import { blobToBase64, pickMimeType } from "./media";
import type { CallState, RecordOptions } from "./messages";
import { NativeLink, type PortLike } from "./native-link";

const VIDEO_WIDTH = 1280;
const VIDEO_HEIGHT = 720;
const VIDEO_BITRATE = 1_500_000;
const AUDIO_BITRATE = 128_000;
const TIMESLICE_MS = 1000;
const CLOCK_EVERY_MS = 10_000;
/** How often in a row recording may fail, with nothing read in between, before it gives up. */
const MAX_FAILURES = 5;
/** How long a recorder has for its last piece. One that failed may have none. */
const LAST_PIECE_MS = 2000;

export interface RecorderConfig {
  sessionId: string;
  streamId: string;
  options: RecordOptions;
  meeting: CallState | null;
  platform: string;
  hostName: string;
  client: string;
  onStopped: (reason: StopReason, saved: boolean, error?: string) => void;
  onError: (message: string) => void;
}

/**
 * Records one tab: its video plus stereo audio where the left channel is the
 * user's microphone (silent while muted in the meeting) and the right channel
 * is the tab audio. Chunks are streamed to the native host as they are produced.
 */
export class TabRecorder {
  private tabStream?: MediaStream;
  private micStream?: MediaStream;
  private ctx?: AudioContext;
  private micGate?: GainNode;
  private recordStream?: MediaStream;
  private recorder?: MediaRecorder;
  private mimeType = "";
  private segment = 0;
  private failures = 0;
  /** The current recorder has given its last piece. */
  private ended: Promise<void> = Promise.resolve();
  private started = false;
  private stopping = false;
  private stopped = false;
  private muted: boolean | null;
  private encodeChain: Promise<void> = Promise.resolve();
  private clockTimer?: ReturnType<typeof setInterval>;
  private readonly link: NativeLink;

  constructor(private readonly cfg: RecorderConfig) {
    this.muted = cfg.meeting?.muted ?? null;
    this.link = new NativeLink({
      sessionId: cfg.sessionId,
      // Relayed by the service worker (see entrypoints/background.ts).
      connect: () =>
        browser.runtime.connect({ name: `native-relay:${cfg.hostName}` }) as unknown as PortLike,
      onFatal: (message) => {
        cfg.onError(message);
        void this.stop("error", message);
      },
    });
  }

  async start(): Promise<{ startedAt: number; micCaptured: boolean; mimeType: string }> {
    try {
      return await this.begin();
    } catch (e) {
      this.release();
      throw e;
    }
  }

  /** The tab can be closed while Chrome still gives out its streams. */
  private checkNotStopped(): void {
    if (this.stopping) throw new Error("The recording was stopped before it began.");
  }

  private async begin(): Promise<{ startedAt: number; micCaptured: boolean; mimeType: string }> {
    const { options, streamId } = this.cfg;
    const video = options.mode === "video";
    this.mimeType = pickMimeType(options.mode);
    const tabConstraints = {
      audio: { mandatory: { chromeMediaSource: "tab", chromeMediaSourceId: streamId } },
      video: video
        ? {
            mandatory: {
              chromeMediaSource: "tab",
              chromeMediaSourceId: streamId,
              // Equal min/max keeps the size fixed (letterboxed) when the window resizes.
              minWidth: VIDEO_WIDTH,
              maxWidth: VIDEO_WIDTH,
              minHeight: VIDEO_HEIGHT,
              maxHeight: VIDEO_HEIGHT,
              maxFrameRate: 30,
            },
          }
        : false,
    } as unknown as MediaStreamConstraints;
    this.tabStream = await navigator.mediaDevices.getUserMedia(tabConstraints);
    this.checkNotStopped();

    if (options.mic) {
      try {
        this.micStream = await navigator.mediaDevices.getUserMedia({
          audio: { echoCancellation: true, noiseSuppression: true, autoGainControl: true },
        });
      } catch (e) {
        console.warn("Offrecord: microphone unavailable", e);
      }
    }
    const micCaptured = Boolean(this.micStream);

    // Audio graph: tab → speakers (capturing mutes the tab otherwise) and → right;
    // microphone → mute gate → left.
    const ctx = new AudioContext({ sampleRate: 48_000, latencyHint: "playback" });
    this.ctx = ctx;
    await ctx.resume();
    this.checkNotStopped();
    const merger = ctx.createChannelMerger(2);
    const tabSource = ctx.createMediaStreamSource(this.tabStream);
    tabSource.connect(ctx.destination);
    tabSource.connect(merger, 0, 1);
    if (this.micStream) {
      const micSource = ctx.createMediaStreamSource(this.micStream);
      this.micGate = ctx.createGain();
      this.micGate.gain.value = this.muted === false ? 1 : 0;
      micSource.connect(this.micGate);
      this.micGate.connect(merger, 0, 0);
    }
    const dest = ctx.createMediaStreamDestination();
    dest.channelCount = 2;
    merger.connect(dest);

    this.recordStream = new MediaStream([
      ...(video ? this.tabStream.getVideoTracks() : []),
      ...dest.stream.getAudioTracks(),
    ]);
    for (const track of this.tabStream.getTracks()) {
      track.addEventListener("ended", () => void this.stop("capture-ended"));
    }

    this.started = true;
    this.link.connect();
    const startedAt = Date.now();
    const info: StartInfo = {
      platform: this.cfg.platform,
      meeting_url: this.cfg.meeting?.url ?? null,
      meeting_code: this.cfg.meeting?.code ?? null,
      title: this.cfg.meeting?.title ?? null,
      started_at_ms: startedAt,
      mode: options.mode,
      mime_type: this.mimeType,
      language: options.language,
      mic_captured: micCaptured,
      client: this.cfg.client,
    };
    this.link.send({ type: "start", info });
    this.timeline({
      kind: "start",
      t: startedAt,
      mime_type: this.mimeType,
      mode: options.mode,
      mic: micCaptured,
      segment: 0,
    });
    this.timeline({ kind: "mute", t: startedAt, muted: this.muted });
    this.startSegment();
    this.clockTimer = setInterval(() => {
      if (this.ctx)
        this.timeline({ kind: "clock", t: Date.now(), audio_time: this.ctx.currentTime });
    }, CLOCK_EVERY_MS);
    return { startedAt, micCaptured, mimeType: this.mimeType };
  }

  /** Mute state from the meeting page; `null` = unknown, which also silences the mic. */
  setMuted(muted: boolean | null): void {
    if (muted === this.muted) return;
    this.muted = muted;
    if (this.micGate && this.ctx) {
      this.micGate.gain.setTargetAtTime(muted === false ? 1 : 0, this.ctx.currentTime, 0.01);
    }
    this.timeline({ kind: "mute", t: Date.now(), muted });
  }

  hint(event: HintEvent): void {
    if (!this.stopping) this.link.send({ type: "hint", event });
  }

  async stop(reason: StopReason, error?: string): Promise<void> {
    if (this.stopping) return;
    this.stopping = true;
    // `start` finds out and fails: there is nothing to save.
    if (!this.started) return;
    clearInterval(this.clockTimer);
    if (this.recorder && this.recorder.state !== "inactive") this.recorder.stop();
    // Also when it was stopped or failed a moment ago: its last piece comes
    // after that.
    await Promise.race([this.ended, new Promise((resolve) => setTimeout(resolve, LAST_PIECE_MS))]);
    await this.encodeChain;
    const t = Date.now();
    this.timeline({ kind: "stop", t, reason });
    this.link.send({ type: "stop", ended_at_ms: t, reason });
    const saved = await this.link.drain(30_000);
    this.link.close();
    this.release();
    this.stopped = true;
    const message = saved
      ? error && savedMessage(error)
      : notSavedMessage(error, this.link.hasReceived);
    this.cfg.onStopped(reason, saved, message);
  }

  get isStopped(): boolean {
    return this.stopped;
  }

  private startSegment(): void {
    if (!this.recordStream) return;
    const recorder = new MediaRecorder(this.recordStream, {
      mimeType: this.mimeType,
      videoBitsPerSecond: VIDEO_BITRATE,
      audioBitsPerSecond: AUDIO_BITRATE,
    });
    const segment = this.segment;
    recorder.addEventListener("dataavailable", (e) => {
      if (e.data.size === 0) return;
      const data = e.data;
      // Never rejects: one piece that can't be read must not take with it the
      // rest of the recording and the stop.
      this.encodeChain = this.encodeChain.then(async () => {
        try {
          const base64 = await blobToBase64(data).catch(() => blobToBase64(data));
          this.link.send({ type: "chunk", segment, data: base64 });
          // Not for the last piece of a recorder that has just failed.
          if (segment === this.segment) this.failures = 0;
        } catch (e) {
          console.error("Offrecord: a piece of the recording is lost", e);
          // The file can't be read past the gap.
          if (segment === this.segment) this.nextSegment();
        }
      });
    });
    recorder.addEventListener("error", (e) => {
      console.error("Offrecord: recorder error", e);
      this.nextSegment();
    });
    this.recorder = recorder;
    this.ended = new Promise((resolve) => recorder.addEventListener("stop", () => resolve()));
    recorder.start(TIMESLICE_MS);
  }

  /** Goes on with a new recorder in a new segment (each begins with a container header). */
  private nextSegment(): void {
    if (this.stopping) return;
    try {
      if (++this.failures >= MAX_FAILURES) throw new Error("it keeps failing");
      // What it still has comes before anything from the next one.
      if (this.recorder && this.recorder.state !== "inactive") this.recorder.stop();
      this.segment++;
      this.timeline({ kind: "segment", t: Date.now(), segment: this.segment });
      this.startSegment();
    } catch (e) {
      console.error("Offrecord: cannot go on recording", e);
      this.cfg.onError(RECORDER_FAILED_MESSAGE);
      void this.stop("error", RECORDER_FAILED_MESSAGE);
    }
  }

  private timeline(event: TimelineEvent): void {
    this.link.send({ type: "timeline", event });
  }

  private release(): void {
    for (const s of [this.tabStream, this.micStream, this.recordStream]) {
      for (const t of s?.getTracks() ?? []) t.stop();
    }
    void this.ctx?.close();
  }
}
