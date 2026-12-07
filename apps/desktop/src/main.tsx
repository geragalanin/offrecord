import "@fontsource-variable/inter";
import "./styles.css";
import { QueryClientProvider } from "@tanstack/react-query";
import React from "react";
import ReactDOM from "react-dom/client";
import { App } from "./App";
import { queryClient } from "./lib/data";

const root = document.getElementById("root");
if (!root) throw new Error("Root element not found");

// In a plain browser during development, fake the backend so the UI can be reviewed.
if (import.meta.env.DEV && !("__TAURI_INTERNALS__" in window)) {
  const mock = await import("./dev/mock");
  mock.install();
}

ReactDOM.createRoot(root).render(
  <React.StrictMode>
    <QueryClientProvider client={queryClient}>
      <App />
    </QueryClientProvider>
  </React.StrictMode>,
);
