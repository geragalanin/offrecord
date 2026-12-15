import "./style.css";
import { h } from "@/lib/dom";
import { formatDuration } from "@/lib/media";
import type {
  BackgroundRequest,
  CallState,
  PageMessage,
  RecorderState,
  StartResult,
  StateReply,
} from "@/lib/messages";
import { ParticipantHints } from "@/lib/participants";
import { placePill } from "@/lib/place";
import { CALL_PAGE_MATCHES, platformForUrl } from "@/lib/platforms";
import { type Card, cardView, pillFor, pillView } from "./view";

const POLL_MS = 1000;
/** How long the pill says "Saved". */
const SAVED_MS = 4000;

function send<T>(msg: BackgroundRequest): Promise<T> {
  return browser.runtime.sendMessage(msg) as Promise<T>;
}

export default defineContentScript({
  matches: CALL_PAGE_MATCHES,
  cssInjectionMode: "ui",
  async main(ctx) {
    const found = platformForUrl(location.href);
    if (!found) return;
    const platform = found;
    let call: CallState = platform.readState();
    const initial = await send<StateReply>({ type: "get-state" });
    let recorder: RecorderState = initial?.state ?? { status: "idle" };
    const ownTabId = initial?.tabId;
    let card: Card | null = null;
    let savedUntil = 0;
    let asking = false;
    const participantHints = new ParticipantHints();

    const ui = await createShadowRootUi(ctx, {
      name: "offrecord-recorder",
      position: "inline",
      anchor: "body",
      append: "last",
      onMount(container) {
        const root = h("div", { class: "root", "data-platform": platform.id });
        container.append(root);
        return root;
      },
    });
    ui.mount();
    const root = ui.mounted as HTMLDivElement;

    /**
     * Starts at once if Chrome lets it: the user has clicked the extension's
     * icon in this tab before. If not, says how to start from there. Opening
     * the popup for them would not help, Chrome counts only their own click.
     */
    async function record(): Promise<void> {
      if (asking) return;
      const hintShown = card?.kind === "hint";
      card = null;
      render();
      if (hintShown) return;
      asking = true;
      const result = await send<StartResult>({ type: "start" }).finally(() => {
        asking = false;
      });
      // Any other error comes with the state, unless the popup shows it.
      if (!result.ok && result.code === "needs-invocation") {
        card = { kind: "hint", hint: result.hint };
      } else if (!result.ok && result.code === "busy") {
        card = { kind: "error", text: result.message };
      }
      render();
    }

    function closeCard(): void {
      if (card?.kind === "error") void send({ type: "error-seen" });
      card = null;
      render();
    }

    // What is on the page, rebuilt only when it changes: a button built anew
    // every second loses the focus, and the dot starts its pulse over.
    let shownPill = "null";
    let shownCard = "null";
    let pillEl: HTMLElement | undefined;
    let cardEl: HTMLElement | undefined;
    let clock: HTMLElement | undefined;

    function render(): void {
      const pill = pillFor(call, recorder, ownTabId, Date.now() < savedUntil);
      // The hint belongs to the Record button: the call may be over by now.
      if (pill?.kind !== "record" && card?.kind === "hint") card = null;
      if (JSON.stringify(pill) !== shownPill) {
        shownPill = JSON.stringify(pill);
        pillEl?.remove();
        const view =
          pill &&
          pillView(pill, {
            record: () => void record(),
            stop: () => void send({ type: "stop", reason: "user" }),
          });
        pillEl = view?.el;
        clock = view?.clock;
        if (pillEl) root.append(pillEl);
      }
      if (JSON.stringify(card) !== shownCard) {
        shownCard = JSON.stringify(card);
        cardEl?.remove();
        cardEl = card ? cardView(card, closeCard) : undefined;
        if (cardEl) root.prepend(cardEl);
      }
      if (pill?.kind === "record") pillEl?.setAttribute("aria-expanded", String(card !== null));
      if (clock && pill?.kind === "recording") {
        clock.textContent = formatDuration(Date.now() - pill.startedAt);
      }
      root.hidden = !pill && !card;
      place();
    }

    function place(): void {
      // Without a reader for the page's buttons, style.css says where the pill goes.
      if (!platform.readControls || root.hidden) return;
      const { left, bottom } = placePill(platform.readControls(), innerWidth, innerHeight);
      root.style.left = `${left}px`;
      root.style.bottom = `${bottom}px`;
    }

    browser.runtime.onMessage.addListener((msg: PageMessage, _sender, sendResponse) => {
      if (msg?.type === "popup-opened") {
        sendResponse(true);
        // They found the icon, and the popup shows the last error too.
        card = null;
        render();
      } else if (msg?.type === "still-there") {
        sendResponse(call);
      } else if (msg?.type === "state") {
        const before = recorder;
        recorder = msg.state;
        if (recorder.status !== "idle") card = null;
        else if (recorder.tabId === ownTabId) {
          if (recorder.error) card = { kind: "error", text: recorder.error };
          // Seen in the popup, over another tab.
          else if (before.error && card?.kind === "error") card = null;
          else if (before.status !== "idle") savedUntil = Date.now() + SAVED_MS;
        }
        render();
      }
    });

    // The hint goes away with Escape or a click elsewhere. An error waits to be
    // closed: it may say that a recording was cut short.
    const closeHint = (e: Event) => {
      if (card?.kind === "hint" && !e.composedPath().includes(ui.shadowHost)) closeCard();
    };
    ctx.addEventListener(document, "pointerdown", closeHint, { capture: true });
    ctx.addEventListener(
      document,
      "keydown",
      (e) => {
        if (e.key === "Escape" && card?.kind === "hint") closeCard();
      },
      { capture: true },
    );
    ctx.addEventListener(window, "resize", place);

    let lastCall = "";
    const tick = () => {
      call = platform.readState();
      const serialized = JSON.stringify(call);
      if (serialized !== lastCall) {
        lastCall = serialized;
        void send({ type: "call-state", state: call });
      }
      if (recorder.tabId === ownTabId) {
        const event = participantHints.next(recorder, call, Date.now(), () =>
          platform.readParticipants(),
        );
        if (event) void send({ type: "hint", event });
      }
      render();
    };
    tick();
    ctx.setInterval(tick, POLL_MS);
  },
});
