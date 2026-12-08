import { useCallback, useState } from "react";

export type Route =
  | { view: "library"; filter: "all" | "recorded" | "imported" }
  | { view: "meeting"; id: string; at?: number }
  | { view: "settings"; section: SettingsSection }
  | { view: "usage" };

export type SettingsSection =
  | "general"
  | "storage"
  | "keys"
  | "transcription"
  | "notes"
  | "templates"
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
  return { route, go, replace, back };
}

export type Router = ReturnType<typeof useRouter>;
