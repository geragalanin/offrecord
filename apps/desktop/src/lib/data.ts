import { QueryClient, useQuery, useQueryClient } from "@tanstack/react-query";
import { listen } from "@tauri-apps/api/event";
import { useEffect, useState } from "react";
import { api, type ImportProgress } from "./api";

export const queryClient = new QueryClient({
  defaultOptions: { queries: { staleTime: 30_000, refetchOnWindowFocus: false, retry: false } },
});

export const keys = {
  app: ["app"] as const,
  agents: ["agents"] as const,
  /** Under `agents`, so both refresh together. */
  otherAgents: ["agents", "other"] as const,
  meetings: (source?: string) => ["meetings", source ?? "all"] as const,
  meeting: (id: string) => ["meeting", id] as const,
  search: (q: string, tag?: string) => ["search", q, tag ?? null] as const,
};

export function useAppInfo() {
  return useQuery({ queryKey: keys.app, queryFn: api.appInfo });
}

export function useMeetings(source?: string) {
  return useQuery({ queryKey: keys.meetings(source), queryFn: () => api.listMeetings(source) });
}

export function useMeeting(id: string) {
  return useQuery({ queryKey: keys.meeting(id), queryFn: () => api.getMeeting(id) });
}

/** Search results, only in meetings with `tag` when given. */
export function useSearch(query: string, tag?: string) {
  const q = query.trim();
  return useQuery({
    queryKey: keys.search(q, tag),
    queryFn: () => api.search(q, tag),
    enabled: q.length > 0,
    placeholderData: (prev) => prev,
  });
}

/** The file being imported right now, however the import was started. */
export function useImportProgress(): ImportProgress | null {
  const [progress, setProgress] = useState<ImportProgress | null>(null);
  useEffect(() => {
    const unlisten = listen<ImportProgress | null>("import-progress", (e) =>
      setProgress(e.payload),
    );
    return () => {
      void unlisten.then((f) => f());
    };
  }, []);
  return progress;
}

/** Refreshes data whenever the backend reports a library change. */
export function useLibraryEvents() {
  const client = useQueryClient();
  useEffect(() => {
    const unlisten = listen<{ id: string | null }>("library-changed", (e) => {
      void client.invalidateQueries({ queryKey: ["meetings"] });
      void client.invalidateQueries({ queryKey: keys.app });
      void client.invalidateQueries({ queryKey: ["search"] });
      if (e.payload.id) void client.invalidateQueries({ queryKey: keys.meeting(e.payload.id) });
      else void client.invalidateQueries({ queryKey: ["meeting"] });
    });
    return () => {
      void unlisten.then((f) => f());
    };
  }, [client]);
}

export function invalidateAll() {
  return queryClient.invalidateQueries();
}
