import { create } from "zustand";
import {
  assetsList,
  charactersCreate,
  charactersDelete,
  charactersDetail,
  charactersList,
  charactersMerge,
  charactersRename,
  charactersSetCover,
  charactersUpdate,
  opsUndo,
  trashAssets,
  trashRestore,
  type AssetDto,
  type CharacterDto,
} from "@/lib/ipc";

interface CharactersState {
  characters: CharacterDto[];
  unnamed: number;
  detail: CharacterDto | null;
  detailAssets: AssetDto[];
  detailTotal: number;
  detailName: string | null;
  /** Preserved scrollTop of the character wall across detail/screening visits (V3-16). */
  wallScrollTop: number;
  loading: boolean;
  error: string | null;
  toast: { message: string; opId: string | null; kind?: "ops" | "trash" } | null;
  load: () => Promise<void>;
  /** Clear everything after a committed library switch. */
  reset: () => void;
  setWallScrollTop: (scrollTop: number) => void;
  openDetail: (name: string) => Promise<void>;
  loadMoreDetail: () => Promise<void>;
  closeDetail: () => void;
  clearError: () => void;
  create: (name: string) => Promise<string>;
  remove: (name: string) => Promise<void>;
  update: (
    name: string,
    displayName: string,
    source: string,
    author: string,
    rating: number,
    note: string,
  ) => Promise<void>;
  setCover: (name: string, assetId: number) => Promise<void>;
  trashAsset: (assetId: number) => Promise<void>;
  rename: (oldName: string, newName: string) => Promise<void>;
  merge: (from: string, to: string) => Promise<void>;
  undoLast: () => Promise<void>;
  dismissToast: () => void;
}

/** Monotonic guard so slow detail responses never overwrite a newer view. */
let detailSeq = 0;
/** Monotonic guard for the character list (library switch / overlapping loads). */
let listSeq = 0;

export const useCharactersStore = create<CharactersState>((set, get) => ({
  characters: [],
  unnamed: 0,
  detail: null,
  detailAssets: [],
  detailTotal: 0,
  detailName: null,
  wallScrollTop: 0,
  loading: false,
  error: null,
  toast: null,

  reset: () => {
    detailSeq++;
    listSeq++;
    set({
      characters: [],
      unnamed: 0,
      detail: null,
      detailAssets: [],
      detailTotal: 0,
      detailName: null,
      wallScrollTop: 0,
      loading: false,
      error: null,
      toast: null,
    });
  },

  setWallScrollTop: (scrollTop) => {
    const next = Math.max(0, Math.round(Number.isFinite(scrollTop) ? scrollTop : 0));
    if (get().wallScrollTop !== next) set({ wallScrollTop: next });
  },

  load: async () => {
    const seq = ++listSeq;
    set({ loading: true, error: null });
    try {
      const res = await charactersList();
      if (seq !== listSeq) return;
      set({ characters: res.characters, unnamed: res.unnamed, loading: false });
    } catch (e) {
      if (seq === listSeq) set({ error: String(e), loading: false });
    }
  },

  openDetail: async (name) => {
    const seq = ++detailSeq;
    // Refreshing the already-open character keeps the detail rendered (no
    // flash back to the grid / scroll jump); switching clears stale rows.
    const same = get().detailName === name && get().detail !== null;
    if (same) {
      set({ loading: true, error: null });
    } else {
      set({
        loading: true,
        detailName: name,
        error: null,
        detail: null,
        detailAssets: [],
        detailTotal: 0,
      });
    }
    try {
      const [detail, list] = await Promise.all([
        charactersDetail(name),
        assetsList({ folder: name, limit: 500, offset: 0 }),
      ]);
      if (seq !== detailSeq) return;
      set({
        detail:
          detail ?? {
            name,
            count: list.total,
            display_name: "",
            source: "",
            author: "",
            rating: 0,
            note: "",
            cover_hash: list.items[0]?.content_hash ?? null,
            favorite_count: 0,
          },
        detailAssets: list.items,
        detailTotal: list.total,
        loading: false,
      });
    } catch (e) {
      if (seq === detailSeq) set({ error: String(e), loading: false });
    }
  },

  loadMoreDetail: async () => {
    const { detailName, detailAssets, detailTotal } = get();
    if (!detailName || detailAssets.length >= detailTotal) return;
    const seq = detailSeq;
    try {
      const list = await assetsList({
        folder: detailName,
        limit: 500,
        offset: detailAssets.length,
      });
      if (seq !== detailSeq) return;
      const cur = get();
      const seen = new Set(cur.detailAssets.map((a) => a.id));
      set({
        detailAssets: [
          ...cur.detailAssets,
          ...list.items.filter((a) => !seen.has(a.id)),
        ],
        detailTotal: list.total,
      });
    } catch (e) {
      set({ error: String(e) });
    }
  },

  closeDetail: () => {
    detailSeq++;
    set({ detailName: null, detail: null, detailAssets: [], detailTotal: 0 });
  },
  clearError: () => set({ error: null }),

  create: async (name) => {
    set({ error: null });
    try {
      const created = await charactersCreate(name);
      await get().load();
      return created;
    } catch (e) {
      set({ error: String(e) });
      throw e;
    }
  },

  remove: async (name) => {
    set({ error: null });
    try {
      const opId = await charactersDelete(name);
      detailSeq++;
      set({
        detailName: null,
        detail: null,
        detailAssets: [],
        detailTotal: 0,
        toast: opId
          ? { message: `已将「${name}」的图片移入回收站`, opId }
          : { message: `已删除人物「${name}」`, opId: null },
      });
      await get().load();
    } catch (e) {
      set({ error: String(e) });
      throw e;
    }
  },

  update: async (name, displayName, source, author, rating, note) => {
    set({ error: null });
    try {
      await charactersUpdate(name, source, author, rating, note, displayName);
      await get().openDetail(name);
      await get().load();
    } catch (e) {
      set({ error: String(e) });
      throw e;
    }
  },

  setCover: async (name, assetId) => {
    set({ error: null });
    try {
      await charactersSetCover(name, assetId);
      const hit = get().detailAssets.find((a) => a.id === assetId);
      if (hit?.content_hash) {
        set((s) => ({
          characters: s.characters.map((c) =>
            c.name === name ? { ...c, cover_hash: hit.content_hash } : c,
          ),
          detail:
            s.detail && s.detail.name === name
              ? { ...s.detail, cover_hash: hit.content_hash }
              : s.detail,
        }));
      }
      await Promise.all([get().openDetail(name), get().load()]);
      set({
        toast: { message: `已更新「${name}」的封面`, opId: null },
      });
    } catch (e) {
      set({ error: String(e) });
    }
  },

  trashAsset: async (assetId) => {
    set({ error: null });
    const name = get().detailName;
    try {
      const opId = await trashAssets([assetId]);
      set({
        toast: { message: "已将 1 张图片移入回收站", opId, kind: "trash" },
      });
      if (name) await get().openDetail(name);
      await get().load();
    } catch (e) {
      set({ error: String(e) });
    }
  },

  rename: async (oldName, newName) => {
    set({ error: null });
    try {
      const opId = await charactersRename(oldName, newName);
      await get().openDetail(newName);
      await get().load();
      set({ toast: { message: `已重命名 ${oldName} → ${newName}`, opId } });
    } catch (e) {
      set({ error: String(e) });
      throw e;
    }
  },

  merge: async (from, to) => {
    set({ error: null });
    try {
      const opId = await charactersMerge(from, to);
      detailSeq++;
      set({ detailName: null, detail: null, detailAssets: [], detailTotal: 0 });
      await get().load();
      set({ toast: { message: `已合并 ${from} → ${to}`, opId } });
    } catch (e) {
      set({ error: String(e) });
      throw e;
    }
  },

  undoLast: async () => {
    const { toast, detailName } = get();
    if (!toast?.opId) return;
    set({ error: null });
    try {
      if (toast.kind === "trash") {
        await trashRestore(toast.opId);
        set({ toast: null });
        if (detailName) await get().openDetail(detailName);
        await get().load();
        return;
      }
      await opsUndo(toast.opId);
      detailSeq++;
      set({
        toast: null,
        detailName: null,
        detail: null,
        detailAssets: [],
        detailTotal: 0,
      });
      await get().load();
    } catch (e) {
      set({ error: String(e) });
    }
  },

  dismissToast: () => set({ toast: null }),
}));
