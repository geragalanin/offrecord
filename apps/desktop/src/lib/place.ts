import { useCallback, useLayoutEffect, useRef } from "react";

/**
 * How the user left a page of the library, for Back to show it the same. The
 * router keeps one for every page it can go back to. The page writes to it
 * while it is open; nothing is drawn from it, so writing renders nothing.
 */
export interface Place {
  /** What was typed in the search field. */
  query: string;
  /** How far the page was scrolled. */
  top: number;
  /** The recording that was opened, and how far below the top edge its card
   * was. Other cards may come or go meanwhile: this one stays put. */
  opened?: { id: string; offset: number };
}

export const newPlace = (): Place => ({ query: "", top: 0 });

/** A recording's card (marked `data-recording`). */
function cardOf(box: HTMLElement, id: string): HTMLElement | undefined {
  const cards = box.querySelectorAll<HTMLElement>("[data-recording]");
  return [...cards].find((card) => card.dataset.recording === id);
}

/** How far below the scroller's top edge the element is. */
const offsetIn = (box: HTMLElement, el: Element) =>
  el.getBoundingClientRect().top - box.getBoundingClientRect().top;

/**
 * Keeps the scroller's position in `place`, and goes back to it when the page
 * is opened again. `ready`: the content is there to scroll to.
 */
export function useKeptScroll(place: Place, ready: boolean) {
  const ref = useRef<HTMLDivElement | null>(null);
  const shown = useRef<Place | null>(null);

  // A layout effect, so the page never shows a frame at the wrong place.
  useLayoutEffect(() => {
    const box = ref.current;
    if (!box || !ready || shown.current === place) return;
    shown.current = place;
    box.scrollTop = place.top;
    const card = place.opened && cardOf(box, place.opened.id);
    if (card && place.opened) box.scrollTop += offsetIn(box, card) - place.opened.offset;
    // Only for this time: the user may scroll on and leave by another way.
    place.opened = undefined;
    place.top = box.scrollTop;
  }, [place, ready]);

  const onScroll = useCallback(
    (e: React.UIEvent<HTMLElement>) => {
      // Not before it is back where it was: that would forget the place.
      if (shown.current === place) place.top = e.currentTarget.scrollTop;
    },
    [place],
  );

  /** Call before opening a recording from its card. */
  const leaveFor = useCallback(
    (id: string) => {
      const box = ref.current;
      const card = box && cardOf(box, id);
      if (card) place.opened = { id, offset: offsetIn(box, card) };
    },
    [place],
  );

  return { ref, onScroll, leaveFor };
}
