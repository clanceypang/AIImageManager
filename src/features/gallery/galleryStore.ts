import { create } from "zustand";
import {
  assetsList,
  assetsSetFavoriteMany,
  assetsSetRating,
  assetsSetRatingMany,
  assetsToggleFavorite,
  charsList,
  collectionsCreate,
  collectionsCreateManual,
  collectionsDelete,
  collectionsList,
  collectionsManualAddAssets,
  collectionsManualRemoveAssets,
  collectionsRenameManual,
  foldersList,
  keepsRevoke,
  keepsSummary,
  opsAssign,
  opsUndo,
  scanLibrary,
  tagsList,
  trashAssets,
  trashRestore,
  type AssetDto,
  type FolderDto,
  type CharDto,
  type CollectionDto,
  type CollectionRules,
  type TagDto,
} from "@/lib/ipc";
import { onLibrarySwitched } from "@/lib/libraryLifecycle";

const PAGE_SIZE = 200;

interface Toast {
  message: string;
  opId: string | null;
  kind?: "ops" | "trash";
}

interface GalleryState {
  assets: AssetDto[];
  folders: FolderDto[];
  chars: CharDto[];
  tags: TagDto[];
  collections: CollectionDto[];
  selectedFolder: string | null;
  selectedTag: string | null;
  activeCollection: number | null;
  search: string;
  favoritesOnly: boolean;
  keptOnly: boolean;
  keptCount: number;
  total: number;
  loading: boolean;
  loadingMore: boolean;
  error: string | null;
  selectedIds: number[];
  anchor: number | null;
  toast: Toast | null;
  loaded: boolean;
  /** Bumped whenever the tag list is reloaded (Inspector/Lightbox refetch). */
  tagsVersion: number;
  load: () => Promise<void>;
  loadMore: () => Promise<void>;
  scan: (root: string) => Promise<void>;
  selectFolder: (folder: string | null) => Promise<void>;
  selectTag: (tag: string | null) => Promise<void>;
  setSearch: (q: string) => Promise<void>;
  clearFilters: () => Promise<void>;
  reloadTags: () => Promise<void>;
  toggleSelect: (id: number, opts: { ctrl?: boolean; shift?: boolean }) => void;
  selectAll: () => void;
  invertSelection: () => void;
  clearSelection: () => void;
  assign: (targetChar: string, ids?: number[]) => Promise<void>;
  trashOne: (assetId: number) => Promise<void>;
  trashIds: (assetIds: number[]) => Promise<void>;
  batchTrash: () => Promise<void>;
  batchRate: (rating: number) => Promise<void>;
  batchFavorite: () => Promise<void>;
  undoLast: () => Promise<void>;
  dismissToast: () => void;
  toggleFavoritesOnly: () => Promise<void>;
  toggleKeptOnly: () => Promise<void>;
  revokeKeep: (assetIds: number[]) => Promise<void>;
  setRating: (assetId: number, rating: number) => Promise<void>;
  toggleFavorite: (assetId: number) => Promise<void>;
  createCollection: (name: string, rules: CollectionRules) => Promise<void>;
  createManualCollection: (name: string) => Promise<number>;
  renameManualCollection: (id: number, newName: string) => Promise<void>;
  deleteCollection: (id: number) => Promise<void>;
  addAssetsToManualCollection: (
    collectionId: number,
    assetIds: number[],
  ) => Promise<number>;
  removeAssetsFromManualCollection: (
    collectionId: number,
    assetIds: number[],
  ) => Promise<number>;
  applyCollection: (id: number) => Promise<void>;
}

/** Monotonic generation counter: stale page/load responses are discarded. */
let loadSeq = 0;

function queryOf(s: GalleryState, offset: number) {
  return {
    folder: s.selectedFolder,
    tag: s.selectedTag,
    search: s.search.trim() || null,
    favorite: s.favoritesOnly ? true : null,
    kept: s.keptOnly ? true : null,
    collectionId: s.activeCollection,
    limit: PAGE_SIZE,
    offset,
  };
}

async function safeKeepsSummary() {
  try {
    if (typeof keepsSummary !== "function") return null;
    return await keepsSummary();
  } catch {
    return null;
  }
}

async function fetchMeta() {
  const [folders, chars, tags, collections, keepSum] = await Promise.all([
    foldersList(),
    charsList(),
    tagsList(),
    collectionsList(),
    safeKeepsSummary(),
  ]);
  return {
    folders,
    chars,
    tags,
    collections,
    keptCount: keepSum?.active_kept_count ?? 0,
  };
}

export const useGalleryStore = create<GalleryState>((set, get) => ({
  assets: [],
  folders: [],
  chars: [],
  tags: [],
  collections: [],
  selectedFolder: null,
  selectedTag: null,
  activeCollection: null,
  search: "",
  favoritesOnly: false,
  keptOnly: false,
  keptCount: 0,
  total: 0,
  loading: false,
  loadingMore: false,
  error: null,
  selectedIds: [],
  anchor: null,
  toast: null,
  loaded: false,
  tagsVersion: 0,

  load: async () => {
    const seq = ++loadSeq;
    set({ loading: true, error: null });
    try {
      const snapshot = get();
      const [meta, list] = await Promise.all([
        fetchMeta(),
        assetsList(queryOf(snapshot, 0)),
      ]);
      if (seq !== loadSeq) return;
      const loadedIds = new Set(list.items.map((a) => a.id));
      set({
        ...meta,
        assets: list.items,
        total: list.total,
        selectedIds: get().selectedIds.filter((id) => loadedIds.has(id)),
        anchor: null,
        loading: false,
        loadingMore: false,
        loaded: true,
      });
    } catch (e) {
      if (seq === loadSeq)
        set({ error: String(e), loading: false, loadingMore: false });
    }
  },

  loadMore: async () => {
    const s = get();
    if (s.loading || s.loadingMore || s.assets.length >= s.total) return;
    const seq = loadSeq;
    set({ loadingMore: true });
    try {
      const list = await assetsList(queryOf(s, s.assets.length));
      if (seq !== loadSeq) return;
      const cur = get();
      const seen = new Set(cur.assets.map((a) => a.id));
      const appended = list.items.filter((a) => !seen.has(a.id));
      set({
        assets: [...cur.assets, ...appended],
        total: list.total,
        loadingMore: false,
      });
    } catch (e) {
      if (seq === loadSeq) set({ error: String(e), loadingMore: false });
    }
  },

  scan: async (root: string) => {
    set({ loading: true, error: null });
    try {
      const stats = await scanLibrary(root);
      if (stats.switched) {
        // The backend committed the library switch atomically. Drop every
        // old-library selection, filter and prediction before loading the new
        // library's data; a failed scan never reaches this branch and keeps
        // the previous context intact.
        onLibrarySwitched();
        set({
          selectedIds: [],
          anchor: null,
          selectedFolder: null,
          selectedTag: null,
          activeCollection: null,
          search: "",
          favoritesOnly: false,
          keptOnly: false,
          keptCount: 0,
          toast: null,
          assets: [],
          total: 0,
        });
      }
      await get().load();
      const extra = [
        stats.claimed ? `认领 ${stats.claimed}` : "",
        stats.missing ? `缺失 ${stats.missing}` : "",
        stats.unchanged ? `未变 ${stats.unchanged}` : "",
      ]
        .filter(Boolean)
        .join("，");
      set({
        loading: false,
        toast: {
          message: `${stats.switched ? "已切换图库，" : ""}扫描 ${stats.count} 张${extra ? `（${extra}）` : ""}`,
          opId: null,
        },
      });
    } catch (e) {
      set({ error: String(e), loading: false });
    }
  },

  selectFolder: async (folder) => {
    set({
      selectedFolder: folder,
      selectedTag: null,
      favoritesOnly: false,
      keptOnly: false,
      ...(folder === null ? { search: "" } : {}),
      activeCollection: null,
      selectedIds: [],
      anchor: null,
    });
    await get().load();
  },

  selectTag: async (tag) => {
    set({
      selectedTag: tag,
      selectedFolder: null,
      favoritesOnly: false,
      keptOnly: false,
      activeCollection: null,
      selectedIds: [],
      anchor: null,
    });
    await get().load();
  },

  setSearch: async (search) => {
    set({ search, activeCollection: null, selectedIds: [], anchor: null });
    await get().load();
  },

  clearFilters: async () => {
    set({
      selectedFolder: null,
      selectedTag: null,
      search: "",
      favoritesOnly: false,
      keptOnly: false,
      activeCollection: null,
      selectedIds: [],
      anchor: null,
    });
    await get().load();
  },

  toggleFavoritesOnly: async () => {
    set({
      favoritesOnly: !get().favoritesOnly,
      keptOnly: false,
      selectedFolder: null,
      selectedTag: null,
      search: "",
      activeCollection: null,
      selectedIds: [],
      anchor: null,
    });
    await get().load();
  },

  toggleKeptOnly: async () => {
    set({
      keptOnly: !get().keptOnly,
      favoritesOnly: false,
      selectedFolder: null,
      selectedTag: null,
      search: "",
      activeCollection: null,
      selectedIds: [],
      anchor: null,
    });
    await get().load();
  },

  revokeKeep: async (assetIds) => {
    const unique = Array.from(new Set(assetIds));
    if (unique.length === 0) return;
    try {
      const res = await keepsRevoke(unique);
      const favNote =
        res.still_favorited_ids.length > 0
          ? `（其中 ${res.still_favorited_ids.length} 张仍保留爱心，未移动原图）`
          : "（未移动原图）";
      set({
        toast: {
          message: `已取消 ${res.revoked} 张普通保留${favNote}`,
          opId: null,
        },
      });
      if (get().keptOnly) {
        await get().load();
      } else {
        const idSet = new Set(unique);
        const keepSum = await safeKeepsSummary();
        set({
          assets: get().assets.map((a) =>
            idSet.has(a.id) ? { ...a, kept: 0, keep_content_changed: false } : a,
          ),
          ...(keepSum ? { keptCount: keepSum.active_kept_count } : {}),
        });
      }
    } catch (e) {
      set({ error: String(e) });
    }
  },

  reloadTags: async () => {
    try {
      const tags = await tagsList();
      set({ tags, tagsVersion: get().tagsVersion + 1 });
    } catch (e) {
      set({ error: String(e) });
    }
  },

  toggleSelect: (id, opts) => {
    const { ctrl, shift } = opts;
    const ids = get().assets.map((a) => a.id);
    if (shift && get().anchor !== null) {
      const a = ids.indexOf(get().anchor as number);
      const b = ids.indexOf(id);
      if (a >= 0 && b >= 0) {
        const [lo, hi] = a < b ? [a, b] : [b, a];
        const range = ids.slice(lo, hi + 1);
        set({ selectedIds: range, anchor: get().anchor });
        return;
      }
    }
    if (ctrl) {
      const cur = get().selectedIds;
      const next = cur.includes(id)
        ? cur.filter((x) => x !== id)
        : [...cur, id];
      set({ selectedIds: next, anchor: id });
    } else {
      set({ selectedIds: [id], anchor: id });
    }
  },

  selectAll: () => {
    const assets = get().assets;
    set({
      selectedIds: assets.map((a) => a.id),
      anchor: get().anchor ?? assets[0]?.id ?? null,
    });
  },

  invertSelection: () => {
    const cur = new Set(get().selectedIds);
    const next = get()
      .assets.filter((a) => !cur.has(a.id))
      .map((a) => a.id);
    set({
      selectedIds: next,
      anchor: next[0] ?? null,
    });
  },

  clearSelection: () => set({ selectedIds: [], anchor: null }),

  assign: async (targetChar: string, ids = get().selectedIds) => {
    if (ids.length === 0) throw new Error("请先选择要指派的图片");
    set({ loading: true, error: null });
    try {
      const res = await opsAssign(ids, targetChar);
      const extra = res.failed?.length
        ? `（${res.failed.length} 项失败）`
        : res.skipped.length
          ? `（跳过 ${res.skipped.length}）`
          : "";
      set({
        loading: false,
        selectedIds: get().selectedIds.filter((id) => !(res.moved_ids ?? ids).includes(id)),
        anchor: null,
        toast: {
          message: `已指派 ${res.moved} 张到 ${targetChar}${extra}`,
          opId: res.op_id,
        },
      });
      await get().load();
    } catch (e) {
      set({ error: String(e), loading: false });
      throw e;
    }
  },

  trashIds: async (assetIds: number[]) => {
    const unique = Array.from(new Set(assetIds));
    if (unique.length === 0) return;
    set({ loading: true, error: null });
    try {
      const opId = await trashAssets(unique);
      const removed = new Set(unique);
      const remainingSelected = get().selectedIds.filter(
        (id) => !removed.has(id),
      );
      const curAnchor = get().anchor;
      set({
        loading: false,
        selectedIds: remainingSelected,
        anchor: curAnchor !== null && removed.has(curAnchor) ? null : curAnchor,
        toast: {
          message:
            unique.length === 1
              ? "已移入回收站"
              : `已移入回收站 ${unique.length} 张`,
          opId,
          kind: "trash",
        },
      });
      await get().load();
    } catch (e) {
      set({ error: String(e), loading: false });
    }
  },

  trashOne: async (assetId: number) => {
    await get().trashIds([assetId]);
  },

  batchTrash: async () => {
    await get().trashIds(get().selectedIds);
  },

  batchRate: async (rating) => {
    const ids = get().selectedIds;
    if (ids.length === 0) return;
    try {
      // One IPC + one transaction instead of a round-trip per selected image.
      await assetsSetRatingMany(ids, rating);
      const idSet = new Set(ids);
      set({
        assets: get().assets.map((a) =>
          idSet.has(a.id) ? { ...a, rating } : a,
        ),
      });
    } catch (e) {
      set({ error: String(e) });
    }
  },

  batchFavorite: async () => {
    const ids = get().selectedIds;
    if (ids.length === 0) return;
    const idSet = new Set(ids);
    const targets = get()
      .assets.filter((a) => idSet.has(a.id) && a.favorite === 0)
      .map((a) => a.id);
    if (targets.length === 0) return;
    try {
      await assetsSetFavoriteMany(targets);
      if (get().favoritesOnly || get().keptOnly) {
        await get().load();
      } else {
        const targetSet = new Set(targets);
        const keepSum = await safeKeepsSummary();
        set({
          assets: get().assets.map((a) =>
            targetSet.has(a.id)
              ? { ...a, favorite: 1, kept: 1, keep_content_changed: false }
              : a,
          ),
          ...(keepSum ? { keptCount: keepSum.active_kept_count } : {}),
        });
      }
    } catch (e) {
      set({ error: String(e) });
    }
  },

  undoLast: async () => {
    const { toast } = get();
    if (!toast?.opId) return;
    set({ loading: true, error: null });
    try {
      if (toast.kind === "trash") await trashRestore(toast.opId);
      else await opsUndo(toast.opId);
      set({ loading: false, toast: null });
      await get().load();
    } catch (e) {
      set({ error: String(e), loading: false });
    }
  },

  dismissToast: () => set({ toast: null }),

  setRating: async (assetId, rating) => {
    try {
      await assetsSetRating(assetId, rating);
      set({
        assets: get().assets.map((a) =>
          a.id === assetId ? { ...a, rating } : a,
        ),
      });
    } catch (e) {
      set({ error: String(e) });
    }
  },

  toggleFavorite: async (assetId) => {
    try {
      const fav = await assetsToggleFavorite(assetId);
      if (get().favoritesOnly && fav === 0) {
        await get().load();
        return;
      }
      const keepSum = await safeKeepsSummary();
      set({
        assets: get().assets.map((a) =>
          a.id === assetId
            ? {
                ...a,
                favorite: fav,
                ...(fav === 1 ? { kept: 1, keep_content_changed: false } : {}),
              }
            : a,
        ),
        ...(keepSum ? { keptCount: keepSum.active_kept_count } : {}),
      });
    } catch (e) {
      set({ error: String(e) });
    }
  },

  createCollection: async (name, rules) => {
    set({ error: null });
    try {
      await collectionsCreate(name, JSON.stringify(rules));
      const collections = await collectionsList();
      set({ collections });
    } catch (e) {
      set({ error: String(e) });
      throw e;
    }
  },

  createManualCollection: async (name) => {
    set({ error: null });
    try {
      const id = await collectionsCreateManual(name);
      const collections = await collectionsList();
      set({
        collections,
        toast: { message: `已新建手动收藏集「${name.trim()}」`, opId: null },
      });
      return id;
    } catch (e) {
      set({ error: String(e) });
      throw e;
    }
  },

  renameManualCollection: async (id, newName) => {
    set({ error: null });
    try {
      await collectionsRenameManual(id, newName);
      const collections = await collectionsList();
      set({
        collections,
        toast: { message: `已重命名手动收藏集为「${newName.trim()}」`, opId: null },
      });
    } catch (e) {
      set({ error: String(e) });
      throw e;
    }
  },

  deleteCollection: async (id) => {
    try {
      const target = get().collections.find((c) => c.id === id);
      await collectionsDelete(id);
      const collections = await collectionsList();
      set({
        collections,
        ...(target
          ? {
              toast: {
                message: `已删除集合「${target.name}」（原图未受影响）`,
                opId: null,
              },
            }
          : {}),
      });
      if (get().activeCollection === id) {
        set({ activeCollection: null, selectedIds: [] });
        await get().load();
      }
    } catch (e) {
      set({ error: String(e) });
    }
  },

  addAssetsToManualCollection: async (collectionId, assetIds) => {
    if (assetIds.length === 0) return 0;
    set({ error: null });
    try {
      const added = await collectionsManualAddAssets(collectionId, assetIds);
      const collections = await collectionsList();
      const colName =
        collections.find((c) => c.id === collectionId)?.name ?? "手动收藏集";
      set({
        collections,
        toast: {
          message:
            added > 0
              ? `已将 ${added} 张图片加入「${colName}」`
              : `选中图片已在「${colName}」中`,
          opId: null,
        },
      });
      if (get().activeCollection === collectionId) {
        await get().load();
      }
      return added;
    } catch (e) {
      set({ error: String(e) });
      throw e;
    }
  },

  removeAssetsFromManualCollection: async (collectionId, assetIds) => {
    if (assetIds.length === 0) return 0;
    set({ error: null });
    try {
      const removed = await collectionsManualRemoveAssets(
        collectionId,
        assetIds,
      );
      const collections = await collectionsList();
      const colName =
        collections.find((c) => c.id === collectionId)?.name ?? "手动收藏集";
      set({
        collections,
        toast: {
          message: `已从「${colName}」移出 ${removed} 张（原图与收藏状态未受影响）`,
          opId: null,
        },
      });
      if (get().activeCollection === collectionId) {
        set({ selectedIds: [] });
        await get().load();
      }
      return removed;
    } catch (e) {
      set({ error: String(e) });
      throw e;
    }
  },

  applyCollection: async (id) => {
    set({
      activeCollection: id,
      selectedFolder: null,
      selectedTag: null,
      search: "",
      favoritesOnly: false,
      keptOnly: false,
      selectedIds: [],
      anchor: null,
    });
    await get().load();
  },
}));
