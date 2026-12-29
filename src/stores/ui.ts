import { create } from "zustand";
import type { JobProgress } from "@/lib/ipc";

export type View =
  | "library"
  | "characters"
  | "duplicates"
  | "ai"
  | "reference"
  | "import"
  | "trash"
  | "settings";

const PRIVACY_KEY = "aiimage.privacy";

function loadPrivacy(): boolean {
  try {
    return localStorage.getItem(PRIVACY_KEY) === "1";
  } catch {
    return false;
  }
}

interface UiState {
  view: View;
  privacy: boolean;
  /** Latest background-job progress event (scan / import / dups / ai). */
  job: JobProgress | null;
  /** Transient status notice (undo/redo results, history actions). */
  notice: string | null;
  /** Bumped whenever refreshAll() reloads data (HistoryPanel re-reads ops). */
  dataVersion: number;
  bumpDataVersion: () => void;
  setView: (view: View) => void;
  togglePrivacy: () => void;
  setJob: (job: JobProgress | null) => void;
  setNotice: (notice: string | null) => void;
}

export const useUiStore = create<UiState>((set) => ({
  view: "library",
  privacy: loadPrivacy(),
  job: null,
  notice: null,
  dataVersion: 0,
  bumpDataVersion: () => set((s) => ({ dataVersion: s.dataVersion + 1 })),
  setView: (view) => {
    set({ view });
  },
  togglePrivacy: () =>
    set((s) => {
      const privacy = !s.privacy;
      try {
        localStorage.setItem(PRIVACY_KEY, privacy ? "1" : "0");
      } catch {
        // ignore
      }
      return { privacy };
    }),
  setJob: (job) => set({ job }),
  setNotice: (notice) => set({ notice }),
}));
