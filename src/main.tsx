import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import "./styles/global.css";
import { applyTheme, loadStoredTheme, useThemeStore } from "./stores/theme";

// Apply the persisted theme before first paint to avoid a flash.
applyTheme(loadStoredTheme());
if (typeof window.matchMedia === "function") {
  window
    .matchMedia("(prefers-color-scheme: dark)")
    .addEventListener("change", () => {
      // Keep the store's `resolved` in sync (toggle/icon derive from it).
      useThemeStore.getState().refreshResolved();
    });
}

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    <App />
  </React.StrictMode>,
);
