import { listen } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { Upload } from "lucide-react";
import { useEffect, useState } from "react";
import { recordingLabel, Sidebar } from "./components/Sidebar";
import { Notice, Spinner } from "./components/ui";
import { errorText } from "./lib/api";
import { useAppInfo, useLibraryEvents, useMeetings } from "./lib/data";
import { useRouter } from "./lib/route";
import { useTheme } from "./lib/theme";
import { importFiles, LibraryView, MEDIA_EXTENSIONS, pickAndImport } from "./views/Library";
import { MeetingPage } from "./views/MeetingPage";
import { Onboarding } from "./views/Onboarding";
import { SettingsView } from "./views/Settings";
import { UsagePage } from "./views/Usage";

/** Files dropped onto the window are imported. */
function useDropImport(enabled: boolean, onError: (e: string | null) => void) {
  const [hovering, setHovering] = useState(false);
  useEffect(() => {
    if (!enabled) return;
    const unlisten = getCurrentWebview().onDragDropEvent((event) => {
      const p = event.payload;
      if (p.type === "enter" || p.type === "over") setHovering(true);
      else if (p.type === "leave") setHovering(false);
      else if (p.type === "drop") {
        setHovering(false);
        const files = p.paths.filter((f) =>
          MEDIA_EXTENSIONS.includes(f.split(".").pop()?.toLowerCase() ?? ""),
        );
        if (files.length) void importFiles(files, onError);
        else onError("Only audio and video files can be imported.");
      }
    });
    return () => {
      void unlisten.then((f) => f());
    };
  }, [enabled, onError]);
  return hovering;
}

export function App() {
  useLibraryEvents();
  const router = useRouter();
  const { data: info, error } = useAppInfo();
  const { data: meetings = [] } = useMeetings();
  const [onboarding, setOnboarding] = useState<boolean | null>(null);
  // Kept here and not in the library view: converting a video takes minutes,
  // and by the time it fails the user may be looking at something else.
  const [importError, setImportError] = useState<string | null>(null);
  useTheme(info?.config.theme);

  useEffect(() => {
    if (info && onboarding === null) setOnboarding(!info.library_ok);
  }, [info, onboarding]);

  const hovering = useDropImport(onboarding === false, setImportError);

  // Actions chosen in the menu bar menu.
  const { go } = router;
  useEffect(() => {
    const unlisten = listen<{ action: string }>("tray-action", (e) => {
      if (e.payload.action === "import") void pickAndImport(setImportError);
      if (e.payload.action === "settings") go({ view: "settings", section: "general" });
      if (e.payload.action === "usage") go({ view: "usage" });
    });
    return () => {
      void unlisten.then((f) => f());
    };
  }, [go]);

  if (error) {
    return (
      <div className="p-8">
        <Notice tone="danger">Offrecord could not start: {errorText(error)}</Notice>
      </div>
    );
  }
  if (!info || onboarding === null) {
    return (
      <div className="flex h-full items-center justify-center">
        <Spinner />
      </div>
    );
  }
  if (onboarding) return <Onboarding info={info} onDone={() => setOnboarding(false)} />;

  const { route } = router;
  return (
    <div className="flex h-full">
      <Sidebar router={router} meetings={meetings} recording={recordingLabel(info)} />
      <main className="relative min-w-0 flex-1">
        {route.view === "library" ? (
          <LibraryView
            router={router}
            meetings={meetings}
            info={info}
            filter={route.filter}
            onImportError={setImportError}
          />
        ) : null}
        {route.view === "meeting" ? (
          <MeetingPage
            key={route.id}
            id={route.id}
            at={route.at}
            found={route.found}
            review={route.review}
            router={router}
            info={info}
            meetings={meetings}
          />
        ) : null}
        {route.view === "usage" ? <UsagePage router={router} info={info} /> : null}
        {route.view === "settings" ? (
          <SettingsView router={router} info={info} section={route.section} />
        ) : null}
        {importError ? (
          <button
            type="button"
            onClick={() => setImportError(null)}
            className="absolute right-4 bottom-4 max-w-sm text-left"
          >
            <Notice tone="danger" className="wrap-anywhere whitespace-pre-wrap">
              {importError}
            </Notice>
          </button>
        ) : null}
        {hovering ? (
          <div className="pointer-events-none absolute inset-3 z-20 flex items-center justify-center rounded-xl border-2 border-dashed border-border-strong bg-bg/90">
            <div className="flex flex-col items-center gap-2 text-[14px] text-fg-muted">
              <Upload className="h-6 w-6" />
              Drop audio or video files to import
            </div>
          </div>
        ) : null}
      </main>
    </div>
  );
}
