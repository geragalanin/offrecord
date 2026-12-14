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
  const [below, setBelow] = useState(0);
  const [top, setTop] = useState(0);
  const [covered, setCovered] = useState(0);

  const measure = useCallback(() => {
    const box = boxRef.current;
    const height = playerRef.current?.offsetHeight;
    // A video in full screen leaves the column, and the player has no height.
    if (!box || !height) return;
    const edge = box.getBoundingClientRect().bottom;
    const rows = [...box.querySelectorAll("[data-speaker]")];
    setBelow(rows.filter((row) => row.getBoundingClientRect().bottom > edge + 1).length);
    // In a short window the player slides up first, until the speakers have room.
    const stop = Math.min(0, box.clientHeight - height - SPEAKERS_ROOM);
    setTop(stop);
    setCovered(height + stop);
  }, []);

  // Speakers change with a render; the window, the header above and leaving full
  // screen change the sizes.
  useLayoutEffect(measure);
  useEffect(() => {
    const ro = new ResizeObserver(measure);
    for (const el of [boxRef.current, playerRef.current]) if (el) ro.observe(el);
    return () => ro.disconnect();
  }, [measure]);

  return (
    <div className="relative min-w-0 lg:min-h-0">
      <div
        ref={boxRef}
        onScroll={measure}
        className="scrollbar-none lg:h-full lg:overflow-y-auto"
        // Keeps a speaker reached with the keyboard out from under the player.
        style={{ scrollPaddingTop: covered + 8 }}
      >
        <div className="flex flex-col gap-6 lg:pb-6">
          <div
            ref={playerRef}
            // Rounded only at the bottom, like the player: speakers slide under its
            // corners there and don't show through the top ones.
            className="rounded-b-xl bg-bg lg:sticky lg:z-10"
            style={{ top }}
          >
            {player}
          </div>
          {children}
        </div>
      </div>
      <button
        // Only for the mouse: the keyboard and screen readers reach every row.
        type="button"
        tabIndex={-1}
        aria-hidden="true"
        onClick={() => {
          const box = boxRef.current;
          box?.scrollBy({ top: (box.clientHeight - covered) * 0.8, behavior: "smooth" });
        }}
        className={clsx(
          "-translate-x-1/2 absolute bottom-3 left-1/2 z-10 inline-flex h-7 items-center gap-1 rounded-full border border-border bg-bg px-2.5 text-[12px] text-fg-muted transition-opacity hover:text-fg",
          below ? "opacity-100" : "pointer-events-none opacity-0",
        )}
      >
        {Math.max(1, below)} more
        <ChevronDown className="h-3.5 w-3.5" />
      </button>
    </div>
  );
}
