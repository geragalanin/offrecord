import type { OffscreenCommand, OffscreenEvent } from "@/lib/messages";
import { TabRecorder } from "@/lib/recorder";

let recorder: TabRecorder | null = null;

function emit(event: OffscreenEvent): void {
  browser.runtime.sendMessage(event).catch(() => {});
}

function describe(e: unknown): string {
  if (e instanceof DOMException && e.name === "NotAllowedError") {
    return "Chrome did not allow capturing this tab.";
  }
  return e instanceof Error ? e.message : String(e);
}

async function start(cmd: Extract<OffscreenCommand, { type: "start" }>) {
  if (recorder && !recorder.isStopped) return { ok: false, error: "Already recording." };
  const current = new TabRecorder({
    sessionId: cmd.sessionId,
    streamId: cmd.streamId,
    options: cmd.options,
    meeting: cmd.meeting,
    platform: cmd.platform,
    hostName: cmd.hostName,
    client: cmd.client,
    onStopped: (reason, saved, error) =>
      emit({
        target: "background",
        type: "recording-stopped",
        sessionId: cmd.sessionId,
        reason,
        saved,
        error,
      }),
    onError: (message) => emit({ target: "background", type: "recording-error", message }),
  });
  recorder = current;
  try {
    const started = await current.start();
    emit({ target: "background", type: "recording-started", sessionId: cmd.sessionId, ...started });
    return { ok: true, ...started };
  } catch (e) {
    recorder = null;
    return { ok: false, error: describe(e) };
  }
}

browser.runtime.onMessage.addListener((raw, _sender, sendResponse) => {
  const msg = raw as OffscreenCommand;
  if (msg?.target !== "offscreen") return;
  switch (msg.type) {
    case "start":
      start(msg).then(sendResponse);
      return true;
    case "stop":
      void recorder?.stop(msg.reason);
      sendResponse({ ok: true });
      return;
    case "mute":
      recorder?.setMuted(msg.muted);
      return;
    case "hint":
      recorder?.hint(msg.event);
      return;
  }
});
