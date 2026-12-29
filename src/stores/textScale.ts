import { useEffect } from "react";
import { create } from "zustand";
import { systemTextScale } from "@/lib/ipc";

const KEY = "aiimage.text-scale";
export const scales = [100, 115, 130, 150];

function savedScale() {
  try {
    const value = Number(localStorage.getItem(KEY));
    if (scales.includes(value)) return value;
  } catch { /* unavailable in private contexts */ }
  return 100;
}

export const useFontSettings = create<{
  app: number;
  system: number;
  setApp: (value: number) => void;
}>((set) => ({
  app: savedScale(),
  system: 100,
  setApp(value) {
    if (!scales.includes(value)) return;
    set({ app: value });
    try { localStorage.setItem(KEY, String(value)); } catch { /* session only */ }
  },
}));

export function combinedScale(app: number, system: number) {
  return Math.min(225, Math.round(app * system / 100));
}

export function useTextScale() {
  const { app, system } = useFontSettings();
  useEffect(() => {
    let disposed = false;
    const refresh = () => void systemTextScale().then((system) => {
      if (!disposed) useFontSettings.setState({ system });
    }).catch(() => {});
    refresh();
    window.addEventListener("focus", refresh);
    return () => {
      disposed = true;
      window.removeEventListener("focus", refresh);
    };
  }, []);
  useEffect(() => {
    const scale = combinedScale(app, system);
    const root = document.documentElement;
    root.dataset.textScale = String(scale);
    root.style.fontSize = `${scale}%`;
    root.toggleAttribute("data-large-text", scale > 100);
    root.toggleAttribute("data-xl-text", scale > 150);
  }, [app, system]);
}
