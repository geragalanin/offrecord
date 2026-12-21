import { listen } from "@tauri-apps/api/event";
import { useCallback, useEffect, useState } from "react";
import { newPlace, type Place } from "./place";

/** What the library shows: everything, one source, or one tag. */
export type LibraryFilter = "all" | "recorded" | "imported" | { tag: string };

export type Route =
  | { view: "library"; filter: LibraryFilter }
  /** `at`, `found`: what a search found, a moment or a piece of the notes.
   * `review`: open the review of names read from the video (a timestamp, so
   * asking again while on the page opens it again). */
  | { view: "meeting"; id: string; at?: number; found?: string; review?: number }
  | { view: "settings"; section: SettingsSection }
  | { view: "usage" };

export type SettingsSection =
  | "general"
  | "storage"
  | "keys"
  | "transcription"
  | "notes"
  | "templates"
  | "calls"
  | "extension"
  | "agents"
  | "about";

/** A page the user opened, and how they left it. */
interface Entry {
  route: Route;
  place: Place;
}

const entry = (route: Route): Entry => ({ route, place: newPlace() });
const start = (): Entry => entry({ view: "library", filter: "all" });

/** Opens a page on top of the others. A meeting that is already open stays one
 * page (Open in the "Saved" message may ask for it again): a second one would
 * make Back seem to do nothing. */
function opened(stack: Entry[], route: Route): Entry[] {
  const top = stack[stack.length - 1]?.route;
  const isOpen = route.view === "meeting" && top?.view === "meeting" && top.id === route.id;
  return [...(isOpen ? stack.slice(0, -1) : stack), entry(route)];
}

/** Minimal in-memory router with back navigation. */
export function useRouter() {
  const [stack, setStack] = useState<Entry[]>(() => [start()]);
  const { route, place } = stack[stack.length - 1] as Entry;
  const go = useCallback((r: Route) => setStack((s) => opened(s, r)), []);
  /** Shows something else on the same page, which keeps its place. */
  const replace = useCallback(
    (r: Route) =>
      setStack((s) => [
        ...s.slice(0, -1),
        { place: s[s.length - 1]?.place ?? newPlace(), route: r },
      ]),
    [],
  );
  const back = useCallback(() => setStack((s) => (s.length > 1 ? s.slice(0, -1) : [start()])), []);
  // The backend can open a page, e.g. Settings → API keys from the call window.
  useEffect(() => {
    const unlisten = listen<Route>("navigate", (e) => go(e.payload));
    return () => {
      void unlisten.then((f) => f());
    };
  }, [go]);
  return { route, place, go, replace, back };
}

export type Router = ReturnType<typeof useRouter>;
