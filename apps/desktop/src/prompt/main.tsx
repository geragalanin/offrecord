import "@fontsource-variable/inter";
import "../styles.css";
import { listen } from "@tauri-apps/api/event";
import React, { useEffect, useState } from "react";
import ReactDOM from "react-dom/client";
import { api, type Theme } from "../lib/api";
import { type CallUi, callsApi } from "../lib/calls";
import { useTheme } from "../lib/theme";
import { CallWindow } from "./CallWindow";

/** The floating call window: prompt, recording indicator, messages. */
function PromptApp() {
  const [ui, setUi] = useState<CallUi>({ mode: "hidden" });
  const [theme, setTheme] = useState<Theme | undefined>(undefined);
  useTheme(theme);

  useEffect(() => {
    void callsApi.uiState().then(setUi);
    void api
      .appInfo()
      .then((i) => setTheme(i.config.theme))
      .catch(() => undefined);
    const un = listen<CallUi>("call-ui", (e) => {
      setUi(e.payload);
      if (e.payload.mode === "prompt") {
        // The theme may have changed since the window was created.
        void api
          .appInfo()
          .then((i) => setTheme(i.config.theme))
          .catch(() => undefined);
      }
    });
    return () => {
      void un.then((f) => f());
    };
  }, []);

  return <CallWindow ui={ui} />;
}

const root = document.getElementById("root");
if (!root) throw new Error("Root element not found");

// In a plain browser during development, fake the backend so the window can be reviewed.
if (import.meta.env.DEV && !("__TAURI_INTERNALS__" in window)) {
  const mock = await import("../dev/mock");
  mock.install();
}

ReactDOM.createRoot(root).render(
  <React.StrictMode>
    <PromptApp />
  </React.StrictMode>,
);
