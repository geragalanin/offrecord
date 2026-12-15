import type { HostMessage } from "@offrecord/protocol";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { fakeBrowser } from "wxt/testing/fake-browser";
import { RECORDER_FAILED_MESSAGE, savedMessage } from "@/lib/errors";
import { TabRecorder } from "@/lib/recorder";

const { blobToBase64 } = vi.hoisted(() => ({ blobToBase64: vi.fn() }));
vi.mock("@/lib/media", async (original) => ({ ...(await original<object>()), blobToBase64 }));

/** Chrome's recorder, as far as its events and states go. */
class FakeRecorder extends EventTarget {
  static all: FakeRecorder[] = [];
  static isTypeSupported = () => true;
  /** Throws when Chrome can't record any more. */
  static broken = false;
  state = "inactive";
  constructor() {
    super();
    if (FakeRecorder.broken) throw new Error("NotSupportedError");
    FakeRecorder.all.push(this);
  }
  start() {
    this.state = "recording";
  }
  stop() {
    this.state = "inactive";
    this.end();
  }
  /** As in Chrome: the last piece and the end come a moment later. */
  private end() {
    setTimeout(() => {
      this.give("last");
      this.dispatchEvent(new Event("stop"));
    });
  }
  fail() {
    this.state = "inactive";
    this.dispatchEvent(new Event("error"));
    this.end();
  }
  give(data: string) {
    this.dispatchEvent(Object.assign(new Event("dataavailable"), { data: new Blob([data]) }));
  }
}

const tracks: { stop: ReturnType<typeof vi.fn>; addEventListener: () => void }[] = [];
const stream = () => {
  const track = { stop: vi.fn(), addEventListener: () => {} };
  tracks.push(track);
  return { getTracks: () => [track], getVideoTracks: () => [track], getAudioTracks: () => [track] };
};
const node = () => ({ connect: () => {}, gain: { value: 0, setTargetAtTime: () => {} } });

/** What the host got, and what the recorder told the background. */
let sent: { type: string; seq?: number; segment?: number; data?: string }[];
let onStopped: ReturnType<typeof vi.fn<(...args: unknown[]) => void>>;
let onError: ReturnType<typeof vi.fn<(message: string) => void>>;
let getUserMedia: ReturnType<typeof vi.fn>;

const newRecorder = () =>
  new TabRecorder({
    sessionId: "s",
    streamId: "stream",
    options: { mode: "video", mic: false, language: null },
    meeting: null,
    platform: "google-meet",
    hostName: "host",
    client: "test",
    onStopped,
    onError,
  });
const chunks = () => sent.filter((m) => m.type === "chunk").map((m) => [m.segment, m.data]);
const settle = () => new Promise((resolve) => setTimeout(resolve, 20));
const last = () => FakeRecorder.all.at(-1) as FakeRecorder;

beforeEach(() => {
  sent = [];
  tracks.length = 0;
  FakeRecorder.all = [];
  FakeRecorder.broken = false;
  onStopped = vi.fn();
  onError = vi.fn();
  blobToBase64.mockReset().mockImplementation((blob: Blob) => blob.text());
  getUserMedia = vi.fn(async () => stream());
  vi.stubGlobal("MediaRecorder", FakeRecorder);
  vi.stubGlobal("MediaStream", function MediaStream() {
    return stream();
  });
  vi.stubGlobal("AudioContext", function AudioContext() {
    return {
      currentTime: 0,
      destination: {},
      resume: async () => {},
      close: async () => {},
      createChannelMerger: node,
      createMediaStreamSource: node,
      createGain: node,
      createMediaStreamDestination: () => ({ stream: stream() }),
    };
  });
  Object.defineProperty(navigator, "mediaDevices", {
    configurable: true,
    value: { getUserMedia },
  });
  vi.spyOn(console, "error").mockImplementation(() => {});
  Object.assign(fakeBrowser.runtime, {
    connect: () => {
      let answer: (message: HostMessage) => void = () => {};
      return {
        onMessage: { addListener: (listener: typeof answer) => (answer = listener) },
        onDisconnect: { addListener: () => {} },
        disconnect: () => {},
        postMessage: (message: (typeof sent)[number]) => {
          sent.push(message);
          const reply =
            message.type === "hello"
              ? { type: "ready", next_seq: 1 }
              : { type: "ack", seq: message.seq };
          queueMicrotask(() => answer(reply as HostMessage));
        },
      };
    },
  });
});

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("a recording in which Chrome fails", () => {
  it("goes on in a new segment after a piece that can't be read", async () => {
    const recorder = newRecorder();
    await recorder.start();
    last().give("one");
    await settle();
    blobToBase64.mockRejectedValueOnce(new Error("read")).mockRejectedValueOnce(new Error("read"));
    last().give("two");
    await settle();
    last().give("three");
    await settle();
    expect(chunks()).toEqual([
      [0, "one"],
      [0, "last"],
      [1, "three"],
    ]);
    await recorder.stop("user");
    expect(sent.at(-1)).toMatchObject({ type: "stop", reason: "user" });
    expect(onStopped).toHaveBeenCalledWith("user", true, undefined);
    expect(onError).not.toHaveBeenCalled();
  });

  it("reads a piece again before it counts as lost", async () => {
    const recorder = newRecorder();
    await recorder.start();
    blobToBase64.mockRejectedValueOnce(new Error("read"));
    last().give("one");
    await settle();
    expect(chunks()).toEqual([[0, "one"]]);
    await recorder.stop("user");
  });

  it("stops and says so when nothing can be read any more", async () => {
    const recorder = newRecorder();
    await recorder.start();
    last().give("one");
    await settle();
    blobToBase64.mockRejectedValue(new Error("read"));
    for (let i = 0; i < 10 && !recorder.isStopped; i++) {
      last().give("lost");
      await settle();
    }
    expect(onError).toHaveBeenCalledWith(RECORDER_FAILED_MESSAGE);
    expect(onStopped).toHaveBeenCalledTimes(1);
    expect(onStopped).toHaveBeenCalledWith("error", true, savedMessage(RECORDER_FAILED_MESSAGE));
    expect(tracks[0]?.stop).toHaveBeenCalled();
  });

  it("stops and says so when no new recorder starts", async () => {
    const recorder = newRecorder();
    await recorder.start();
    last().give("one");
    FakeRecorder.broken = true;
    last().fail();
    await settle();
    expect(chunks()).toEqual([
      [0, "one"],
      [0, "last"],
    ]);
    expect(sent.at(-1)).toMatchObject({ type: "stop", reason: "error" });
    expect(onStopped).toHaveBeenCalledTimes(1);
  });

  it("stops and says so when every new recorder fails", async () => {
    const recorder = newRecorder();
    await recorder.start();
    last().give("one");
    await settle();
    // Each still hands over a last piece that can be read.
    for (let i = 0; i < 10 && !recorder.isStopped; i++) {
      last().fail();
      await settle();
    }
    expect(FakeRecorder.all.length).toBeLessThanOrEqual(5);
    expect(onError).toHaveBeenCalledWith(RECORDER_FAILED_MESSAGE);
    expect(onStopped).toHaveBeenCalledTimes(1);
  });
});

describe("a tab closed while the recording starts", () => {
  it("leaves nothing behind", async () => {
    let give: (s: unknown) => void = () => {};
    getUserMedia.mockReturnValue(new Promise((resolve) => (give = resolve)));
    const recorder = newRecorder();
    const started = recorder.start();
    await recorder.stop("tab-closed");
    give(stream());
    await expect(started).rejects.toThrow("stopped before it began");
    expect(sent).toEqual([]);
    expect(tracks[0]?.stop).toHaveBeenCalled();
  });
});
