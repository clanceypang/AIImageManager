import { create } from "zustand";
import {
  trashEmpty,
  trashList,
  trashPurge,
  trashRestore,
  type TrashBatchDto,
} from "@/lib/ipc";

interface TrashState {
  batches: TrashBatchDto[];
  loading: boolean;
  error: string | null;
  /** Bumped on library switch so the mounted Trash view drops preview/selection. */
  epoch: number;
  load: () => Promise<void>;
  reset: () => void;
  restore: (opId: string) => Promise<void>;
  purge: (opId: string) => Promise<void>;
  empty: () => Promise<void>;
}

let trashSeq = 0;

export const useTrashStore = create<TrashState>((set, get) => ({
  batches: [],
  loading: false,
  error: null,
  epoch: 0,

  reset: () => {
    trashSeq++;
    set((s) => ({
      batches: [],
      loading: false,
      error: null,
      epoch: s.epoch + 1,
    }));
  },

  load: async () => {
    const seq = ++trashSeq;
    set({ loading: true, error: null });
    try {
      const batches = await trashList();
      if (seq !== trashSeq) return;
      set({ batches, loading: false });
    } catch (e) {
      if (seq === trashSeq) set({ error: String(e), loading: false });
    }
  },

  restore: async (opId) => {
    try {
      await trashRestore(opId);
      await get().load();
    } catch (e) {
      set({ error: String(e) });
    }
  },

  purge: async (opId) => {
    try {
      await trashPurge(opId);
      await get().load();
    } catch (e) {
      set({ error: String(e) });
    }
  },

  empty: async () => {
    try {
      await trashEmpty();
      await get().load();
    } catch (e) {
      set({ error: String(e) });
    }
  },
}));
