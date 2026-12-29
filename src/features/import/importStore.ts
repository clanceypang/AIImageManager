import { create } from "zustand";
import {
  charsList,
  importPreview,
  importRun,
  importUndo,
  type CharDto,
  type ImportPreview,
  type ImportResult,
} from "@/lib/ipc";

interface ImportState {
  source: string | null;
  targetChar: string;
  copy: boolean;
  chars: CharDto[];
  preview: ImportPreview | null;
  previewing: boolean;
  previewError: string | null;
  result: ImportResult | null;
  loading: boolean;
  error: string | null;
  load: () => Promise<void>;
  reset: () => void;
  setSource: (s: string | null) => Promise<void>;
  setTargetChar: (c: string) => Promise<void>;
  setCopy: (v: boolean) => void;
  runPreview: () => Promise<void>;
  runImport: () => Promise<void>;
  undo: () => Promise<void>;
  /** Called by refreshAll after global undo/redo: the result card and
   * preview are re-derived from current state. */
  reloadAfterHistory: () => Promise<void>;
}

/** Monotonic guard: a slow preview for an old source/target must never
 * overwrite the newer selection's preview. */
let previewSeq = 0;

export const useImportStore = create<ImportState>((set, get) => ({
  source: null,
  targetChar: "",
  copy: true,
  chars: [],
  preview: null,
  previewing: false,
  previewError: null,
  result: null,
  loading: false,
  error: null,

  reset: () => {
    previewSeq++;
    set({
      source: null,
      targetChar: "",
      copy: true,
      chars: [],
      preview: null,
      previewing: false,
      previewError: null,
      result: null,
      loading: false,
      error: null,
    });
  },

  load: async () => {
    try {
      const chars = await charsList();
      set({ chars });
    } catch (e) {
      set({ error: String(e) });
    }
  },

  setSource: async (source) => {
    if (get().loading) return;
    previewSeq++;
    set({
      source,
      preview: null,
      previewing: false,
      previewError: null,
      result: null,
      error: null,
    });
    if (source) await get().runPreview();
  },

  setTargetChar: async (targetChar) => {
    if (get().loading) return;
    previewSeq++;
    set({
      targetChar,
      preview: null,
      previewing: false,
      previewError: null,
      result: null,
      error: null,
    });
    if (get().source) await get().runPreview();
  },

  setCopy: (copy) => set({ copy }),

  runPreview: async () => {
    const { source, targetChar } = get();
    if (!source) return;
    const seq = ++previewSeq;
    set({ previewing: true, previewError: null, error: null });
    try {
      const preview = await importPreview(source, targetChar);
      if (seq !== previewSeq) return;
      set({ preview, previewing: false });
    } catch (e) {
      if (seq !== previewSeq) return;
      set({
        preview: null,
        previewing: false,
        previewError: String(e),
        error: String(e),
      });
    }
  },

  runImport: async () => {
    const { source, targetChar, copy, loading } = get();
    if (!source || loading) return;
    previewSeq++;
    set({ loading: true, previewing: false, error: null });
    try {
      const result = await importRun(source, targetChar, copy);
      set({ result, loading: false, preview: null, previewError: null });
    } catch (e) {
      set({ error: String(e), loading: false });
    }
  },

  undo: async () => {
    const { result, loading } = get();
    if (!result?.op_id || loading) return;
    set({ loading: true, error: null });
    try {
      await importUndo(result.op_id);
      set({ result: null, loading: false });
      await get().runPreview();
    } catch (e) {
      set({ error: String(e), loading: false });
    }
  },

  reloadAfterHistory: async () => {
    if (get().loading) return;
    previewSeq++;
    set({ result: null, preview: null, previewing: false, previewError: null });
    if (get().source) await get().runPreview();
  },
}));
