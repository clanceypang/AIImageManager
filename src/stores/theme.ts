import { create } from "zustand";

export type Theme = "dark" | "light" | "system";
export type ResolvedTheme = "dark" | "light";

const STORAGE_KEY = "aiimage.theme";

function systemPrefersDark(): boolean {
  return typeof window !== "undefined" &&
    typeof window.matchMedia === "function"
    ? window.matchMedia("(prefers-color-scheme: dark)").matches
    : true;
}

export function resolveTheme(theme: Theme): ResolvedTheme {
  return theme === "system" ? (systemPrefersDark() ? "dark" : "light") : theme;
}

/** Apply the resolved theme to <html data-theme> and return it. */
export function applyTheme(theme: Theme): ResolvedTheme {
  const resolved = resolveTheme(theme);
  if (typeof document !== "undefined") {
    document.documentElement.setAttribute("data-theme", resolved);
    document.documentElement.style.colorScheme = resolved;
  }
  return resolved;
}

export function loadStoredTheme(): Theme {
  try {
    const v = localStorage.getItem(STORAGE_KEY);
    if (v === "dark" || v === "light" || v === "system") return v;
  } catch {
    // storage unavailable
  }
  return "system";
}

interface ThemeState {
  theme: Theme;
  resolved: ResolvedTheme;
  setTheme: (theme: Theme) => void;
  toggle: () => void;
  /** Re-apply and sync `resolved` after an OS color-scheme change. */
  refreshResolved: () => void;
}

const initial = loadStoredTheme();

export const useThemeStore = create<ThemeState>((set, get) => ({
  theme: initial,
  resolved: resolveTheme(initial),
  setTheme: (theme) => {
    try {
      localStorage.setItem(STORAGE_KEY, theme);
    } catch {
      // ignore persistence failures
    }
    const resolved = applyTheme(theme);
    set({ theme, resolved });
  },
  toggle: () => {
    const next: Theme = get().resolved === "dark" ? "light" : "dark";
    get().setTheme(next);
  },
  refreshResolved: () => {
    if (get().theme !== "system") return;
    const resolved = applyTheme("system");
    if (get().resolved !== resolved) set({ resolved });
  },
}));
