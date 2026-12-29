import { defineConfig, type UserConfig } from "vite";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";
import { resolve } from "node:path";

// Tauri expects a fixed port during dev; if it's taken it auto-increments.
export default defineConfig({
  plugins: [react(), tailwindcss()],
  resolve: {
    alias: {
      "@": resolve(import.meta.dirname, "src"),
    },
  },
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    host: "127.0.0.1",
    // Vite must not watch the Rust build output: the compiled .exe in
    // src-tauri/target is locked while tauri dev runs it, which makes the
    // watcher throw EBUSY on Windows.
    watch: {
      ignored: ["**/src-tauri/**", "**/target/**"],
    },
  },
  build: {
    target: "es2022",
    outDir: "dist",
    sourcemap: false,
  },
  // Vitest reads `test`; the cast keeps Vite's config type separate from the
  // Vite copy bundled by Vitest.
  test: {
    // Temporary evidence/build copies under .agent-tmp are ignored artifacts,
    // never part of the project's test suite.
    exclude: ["**/node_modules/**", "**/dist/**", "**/.agent-tmp/**"],
  },
} as UserConfig & { test: { exclude: string[] } });
