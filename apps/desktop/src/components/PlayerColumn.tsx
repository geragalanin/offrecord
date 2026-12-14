import { ChevronDown } from "lucide-react";
import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { clsx } from "./ui";

/** What a short window leaves for the speakers below the player, in pixels. */
const SPEAKERS_ROOM = 200;

/**
 * The player, with the speakers (rows marked `data-speaker`) scrolling under it.
 * There is no scroll bar, as it would run along the video: a button says how
 * many speakers are further down.
 */
export function PlayerColumn({
  player,
  children,
}: {
  player: React.ReactNode;
  children: React.ReactNode;
}) {
  const boxRef = useRef<HTMLDivElement | null>(null);
  const playerRef = useRef<HTMLDivElement | null>(null);
  const scrolledTo = useRef(0);
  const [below, setBelow] = useState(0);
  const [top, setTop] = useState(0);
  const [covered, setCovered] = useState(0);

  const measure = useCallback(() => {
    const box = boxRef.current;
    const player = playerRef.current;
    if (!box || !player) return;
    const edge = box.getBoundingClientRect().bottom;
    const rows = [...box.querySelectorAll("[data-speaker]")];
    setBelow(rows.filter((row) => row.getBoundingClientRect().bottom > edge + 1).length);
    // In a short window the player slides up first, until the speakers have
    // room. Otherwise only the pixel of padding above it does (see below).
    const stop = Math.min(-1, box.clientHeight - player.offsetHeight - SPEAKERS_ROOM);
    setTop(stop);
    setCovered(player.offsetHeight + stop);
  }, []);

  // Speakers change with a render; the window, the header above and leaving full
  // screen change the sizes.
  useLayoutEffect(measure);
  useEffect(() => {
    const ro = new ResizeObserver(measure);
    for (const el of [boxRef.current, playerRef.current]) if (el) ro.observe(el);
    return () => ro.disconnect();
  }, [measure]);

  // A video in full screen leaves the column and the window grows, so the list
  // jumps to the top. Afterwards it goes back to where it was.
  useEffect(() => {
    const restore = () => {
      const box = boxRef.current;
      if (box && !document.fullscreenElement) box.scrollTop = scrolledTo.current;
    };
    document.addEventListener("fullscreenchange", restore);
    return () => document.removeEventListener("fullscreenchange", restore);
  }, []);

  return (
    <div
      ref={boxRef}
      onScroll={(e) => {
        if (!document.fullscreenElement) scrolledTo.current = e.currentTarget.scrollTop;
        measure();
      }}
      // The audio player shows the time under the mouse above its card: the column
      // starts 16 px higher for it, or it would be cut off.
      className="scrollbar-none min-w-0 lg:min-h-0 lg:overflow-y-auto lg:has-[audio]:-mt-4"
    >
      <div
        // Buttons after the player stay clear of it when the keyboard reaches them.
        className="flex flex-col gap-6 lg:pb-6 [&>*+*_button]:scroll-mt-(--covered)"
        style={{ "--covered": `${covered + 8}px` } as React.CSSProperties}
      >
        <div
          ref={playerRef}
          // Speakers slide under the round corners at the bottom; the square top and
          // a pixel above it hide them there, also when the screen scales by 125%.
          className="-mt-px rounded-b-xl bg-bg pt-px lg:sticky lg:z-10 lg:has-[audio]:pt-[17px]"
          style={{ top }}
        >
          {player}
        </div>
        {children}
      </div>
      {/* Inside the scroller, so the wheel works over the button too. */}
      <div className="flex h-0 items-end justify-center lg:sticky lg:bottom-3">
        <button
          // Only for the mouse: the keyboard and screen readers reach every row.
          type="button"
          tabIndex={-1}
          aria-hidden="true"
          // Doesn't take the focus, so Space still plays the video.
          onMouseDown={(e) => e.preventDefault()}
          onClick={() => {
            const box = boxRef.current;
            box?.scrollBy({ top: (box.clientHeight - covered) * 0.8, behavior: "smooth" });
          }}
          className={clsx(
            "inline-flex h-7 shrink-0 items-center gap-1 rounded-full border border-border bg-bg px-2.5 text-[12px] text-fg-muted transition-opacity hover:text-fg",
            below ? "opacity-100" : "pointer-events-none opacity-0",
          )}
        >
          {Math.max(1, below)} more
          <ChevronDown className="h-3.5 w-3.5" />
        </button>
      </div>
    </div>
  );
}
