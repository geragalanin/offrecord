import { listen } from "@tauri-apps/api/event";
import { useCallback, useEffect, useState } from "react";

/** What the library shows: everything, one source, or one tag. */
export type LibraryFilter = "all" | "recorded" | "imported" | { tag: string };

export type Route =
  | { view: "library"; filter: LibraryFilter }
  /** `review`: open the review of names read from the video (a timestamp, so
   * asking again while on the page opens it again). */
  | { view: "meeting"; id: string; at?: number; review?: number }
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

/** Minimal in-memory router with back navigation. */
export function useRouter() {
  const [stack, setStack] = useState<Route[]>([{ view: "library", filter: "all" }]);
  const route = stack[stack.length - 1] as Route;
  const go = useCallback((r: Route) => setStack((s) => [...s, r]), []);
  const replace = useCallback((r: Route) => setStack((s) => [...s.slice(0, -1), r]), []);
  const back = useCallback(
    () => setStack((s) => (s.length > 1 ? s.slice(0, -1) : [{ view: "library", filter: "all" }])),
    [],
  );
  // The backend can open a page, e.g. Settings → API keys from the call window.
  useEffect(() => {
    const unlisten = listen<Route>("navigate", (e) => go(e.payload));
    return () => {
      void unlisten.then((f) => f());
    };
  }, [go]);
  return { route, go, replace, back };
}

export type Router = ReturnType<typeof useRouter>;
