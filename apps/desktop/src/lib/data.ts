import { QueryClient, useQuery, useQueryClient } from "@tanstack/react-query";
import { listen } from "@tauri-apps/api/event";
import { useEffect, useState } from "react";
import { type AppInfo, api, type ImportProgress } from "./api";
import type { LibraryFilter } from "./route";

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
  search: (q: string, filter: LibraryFilter) => ["search", q, filter] as const,
  namingBacklog: ["naming-backlog"] as const,
  reviewFrames: (id: string, at: string) => ["review-frames", id, at] as const,
};

export function useAppInfo() {
  return useQuery({ queryKey: keys.app, queryFn: api.appInfo });
}

export function useMeetings(source?: string) {
  return useQuery({ queryKey: keys.meetings(source), queryFn: () => api.listMeetings(source) });
}

/** What gets done by itself, as `jobs.rs` decides: the page of a call promises
 * nothing else. */
export function automatic(info: AppInfo): { transcript: boolean; notes: boolean } {
  const { auto_transcribe, auto_summarize } = info.config;
  return {
    transcript: auto_transcribe && !info.over_budget && !info.stt_error,
    notes: auto_summarize && !info.over_budget && !info.llm_error,
  };
}

/** `enabled`: false while the recording isn't in the library yet. */
export function useMeeting(id: string, enabled = true) {
  return useQuery({ queryKey: keys.meeting(id), queryFn: () => api.getMeeting(id), enabled });
}

/** Older video meetings whose speakers were never named from the video. */
export function useNamingBacklog() {
  return useQuery({ queryKey: keys.namingBacklog, queryFn: api.namingBacklog });
}

/** The frames a meeting's review of names shows, while the review is open. */
export function useReviewFrames(id: string, at: string | undefined, enabled: boolean) {
  return useQuery({
    queryKey: keys.reviewFrames(id, at ?? ""),
    queryFn: () => api.namesReviewFrames(id),
    enabled: enabled && !!at,
    staleTime: Number.POSITIVE_INFINITY,
  });
}

/** Search results, only in what the library shows. */
export function useSearch(query: string, filter: LibraryFilter) {
  const q = query.trim();
  return useQuery({
    queryKey: keys.search(q, filter),
    queryFn: () => api.search(q, filter),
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

/** The current time, every second while `live`. */
export function useNow(live: boolean): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (!live) return;
    setNow(Date.now());
    const t = setInterval(() => setNow(Date.now()), 1_000);
    return () => clearInterval(t);
  }, [live]);
  return now;
}

/** Refreshes data whenever the backend reports a library change. */
export function useLibraryEvents() {
  const client = useQueryClient();
  useEffect(() => {
    const unlisten = listen<{ id: string | null }>("library-changed", (e) => {
      void client.invalidateQueries({ queryKey: ["meetings"] });
      void client.invalidateQueries({ queryKey: keys.app });
      void client.invalidateQueries({ queryKey: ["search"] });
      void client.invalidateQueries({ queryKey: keys.namingBacklog });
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
