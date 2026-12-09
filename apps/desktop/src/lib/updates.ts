import { useQuery, useQueryClient } from "@tanstack/react-query";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useEffect } from "react";

// Mirrors apps/desktop/src-tauri/src/updates.rs.

export type UpdatePhase =
  | { state: "idle" }
  | { state: "checking" }
  /** `percent`: how much has arrived, once GitHub said the size. */
  | { state: "downloading"; version: string; percent: number | null }
  /** Downloaded and verified: a restart installs it. */
  | { state: "ready"; version: string }
  | { state: "installing"; version: string }
  | { state: "failed"; error: string };

export type UpdateStatus = UpdatePhase & {
  /** False for builds from source, which do not update themselves. */
  enabled: boolean;
  /** When GitHub last answered a check (ms since the epoch). */
  checked_at_ms: number | null;
  /**
   * Whether an update installs without asking for a password, so it can
   * install by itself (not for the .deb package or a folder the user can't
   * write to).
   */
  unattended: boolean;
};

export const RELEASES_URL = "https://github.com/geragalanin/offrecord/releases";

export const updatesApi = {
  status: () => invoke<UpdateStatus>("update_status"),
  check: () => invoke<UpdateStatus>("update_check"),
  /** Installs the downloaded update and restarts Offrecord. */
  install: () => invoke<void>("update_install"),
};

const KEY = ["update"] as const;

/** The update status, kept current by the `update-changed` event. */
export function useUpdateStatus() {
  const client = useQueryClient();
  const { data } = useQuery({ queryKey: KEY, queryFn: updatesApi.status });
  useEffect(() => {
    const unlisten = listen<UpdateStatus>("update-changed", (e) =>
      client.setQueryData(KEY, e.payload),
    );
    return () => {
      void unlisten.then((f) => f());
    };
  }, [client]);
  return data;
}
