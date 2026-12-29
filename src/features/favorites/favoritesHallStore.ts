import { create } from "zustand";
import {
  assetsList,
  assetsToggleFavorite,
  collectionsCreateManual,
  collectionsDelete,
  collectionsForAsset,
  collectionsList,
  collectionsManualAddAssets,
  collectionsManualRemoveAssets,
  collectionsRenameManual,
  type AssetDto,
  type CollectionDto,
} from "@/lib/ipc";
import { useGalleryStore } from "@/features/gallery/galleryStore";
import {
  filterFavoriteOnly,
  nextActiveIdAfterRemoval,
} from "./favoritesHallLogic";

const HALL_PAGE_SIZE = 500;

interface FavoritesHallState {
  open: boolean;
  items: AssetDto[];
  total: number;
  activeId: number | null;
  /** Manual collections (`kind === "manual"`) in the active library (V3-19). */
  collections: CollectionDto[];
  /** Currently selected manual collection filter in the hall (`null` = all favorites). */
  selectedCollectionId: number | null;
  /** Manual collection IDs containing the currently viewed `activeId`. */
  activeMembershipIds: number[];
  loading: boolean;
  toggling: boolean;
  error: string | null;
  openHall: (
    initialAssetId?: number | null,
    initialCollectionId?: number | null,
  ) => Promise<void>;
  refresh: (preferredActiveId?: number | null) => Promise<void>;
  selectCollection: (collectionId: number | null) => Promise<void>;
  createManualCollection: (name: string) => Promise<number>;
  renameManualCollection: (id: number, newName: string) => Promise<void>;
  deleteManualCollection: (id: number) => Promise<void>;
  toggleAssetMembership: (
    collectionId: number,
    assetId: number,
  ) => Promise<void>;
  closeHall: () => void;
  reset: () => void;
  setActiveId: (id: number | null) => void;
  toggleFavoriteInHall: (assetId: number) => Promise<void>;
}

/** Monotonic request sequence so stale fetches after close/library switch are dropped. */
let hallSeq = 0;
let membershipSeq = 0;

function syncGalleryCollectionsAndList() {
  const gallery = useGalleryStore.getState();
  if (typeof gallery.load === "function") {
    void gallery.load();
  }
}

async function fetchManualCollections(): Promise<CollectionDto[]> {
  if (typeof collectionsList !== "function") return [];
  const all = await collectionsList();
  return Array.isArray(all) ? all.filter((c) => c.kind === "manual") : [];
}

async function fetchMembershipForAsset(assetId: number | null): Promise<number[]> {
  if (assetId === null || typeof collectionsForAsset !== "function") return [];
  try {
    const ids = await collectionsForAsset(assetId);
    return Array.isArray(ids) ? ids : [];
  } catch {
    return [];
  }
}

async function fetchAllFavorites(
  seq: number,
  collectionId: number | null,
): Promise<{ items: AssetDto[]; total: number } | null> {
  const first = await assetsList({
    favorite: true,
    ...(collectionId !== null ? { collectionId } : {}),
    limit: HALL_PAGE_SIZE,
    offset: 0,
  });
  if (seq !== hallSeq) return null;
  const collected: AssetDto[] = [...filterFavoriteOnly(first.items)];
  let offset = first.items.length;
  // Cap paging safely so huge favorite sets stay bounded while fetching full list.
  while (
    offset < first.total &&
    first.items.length > 0 &&
    collected.length < 5000
  ) {
    const page = await assetsList({
      favorite: true,
      ...(collectionId !== null ? { collectionId } : {}),
      limit: HALL_PAGE_SIZE,
      offset,
    });
    if (seq !== hallSeq) return null;
    if (page.items.length === 0) break;
    const seen = new Set(collected.map((a) => a.id));
    for (const item of filterFavoriteOnly(page.items)) {
      if (!seen.has(item.id)) collected.push(item);
    }
    offset += page.items.length;
  }
  return { items: collected, total: collected.length };
}

export const useFavoritesHallStore = create<FavoritesHallState>((set, get) => ({
  open: false,
  items: [],
  total: 0,
  activeId: null,
  collections: [],
  selectedCollectionId: null,
  activeMembershipIds: [],
  loading: false,
  toggling: false,
  error: null,

  openHall: async (initialAssetId = null, initialCollectionId = null) => {
    set({
      open: true,
      selectedCollectionId: initialCollectionId ?? null,
      error: null,
    });
    await get().refresh(initialAssetId);
  },

  refresh: async (preferredActiveId = null) => {
    const seq = ++hallSeq;
    const selectedCollectionId = get().selectedCollectionId;
    set({ loading: true, error: null });
    try {
      const [res, collections] = await Promise.all([
        fetchAllFavorites(seq, selectedCollectionId),
        fetchManualCollections().catch(() => get().collections),
      ]);
      if (!res || seq !== hallSeq) return;
      const curActive = preferredActiveId ?? get().activeId;
      const nextActive =
        curActive !== null && res.items.some((a) => a.id === curActive)
          ? curActive
          : (res.items[0]?.id ?? null);
      const membershipIds = await fetchMembershipForAsset(nextActive);
      if (seq !== hallSeq) return;
      set({
        items: res.items,
        total: res.total,
        activeId: nextActive,
        collections,
        activeMembershipIds: membershipIds,
        loading: false,
      });
    } catch (e) {
      if (seq === hallSeq) {
        set({ error: String(e), loading: false });
      }
    }
  },

  selectCollection: async (collectionId) => {
    set({ selectedCollectionId: collectionId, error: null });
    await get().refresh(null);
  },

  createManualCollection: async (name) => {
    set({ error: null });
    try {
      const id = await collectionsCreateManual(name);
      const collections = await fetchManualCollections();
      set({ collections });
      syncGalleryCollectionsAndList();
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
      const collections = await fetchManualCollections();
      set({ collections });
      syncGalleryCollectionsAndList();
    } catch (e) {
      set({ error: String(e) });
      throw e;
    }
  },

  deleteManualCollection: async (id) => {
    set({ error: null });
    try {
      await collectionsDelete(id);
      const wasSelected = get().selectedCollectionId === id;
      if (wasSelected) {
        set({ selectedCollectionId: null });
      }
      const gallery = useGalleryStore.getState();
      if (
        gallery.activeCollection === id &&
        typeof useGalleryStore.setState === "function"
      ) {
        useGalleryStore.setState({ activeCollection: null, selectedIds: [] });
      }
      await get().refresh(get().activeId);
      syncGalleryCollectionsAndList();
    } catch (e) {
      set({ error: String(e) });
      throw e;
    }
  },

  toggleAssetMembership: async (collectionId, assetId) => {
    if (get().toggling) return;
    const seq = hallSeq;
    set({ toggling: true, error: null });
    try {
      const isMember = get().activeMembershipIds.includes(collectionId);
      if (isMember) {
        await collectionsManualRemoveAssets(collectionId, [assetId]);
      } else {
        await collectionsManualAddAssets(collectionId, [assetId]);
      }
      if (seq !== hallSeq) return;
      const selectedCol = get().selectedCollectionId;
      if (isMember && selectedCol === collectionId) {
        const curItems = get().items;
        const nextActive = nextActiveIdAfterRemoval(curItems, assetId);
        const remaining = curItems.filter((a) => a.id !== assetId);
        const [collections, membershipIds] = await Promise.all([
          fetchManualCollections().catch(() => get().collections),
          fetchMembershipForAsset(nextActive),
        ]);
        if (seq !== hallSeq) return;
        set({
          items: remaining,
          total: remaining.length,
          activeId: nextActive,
          collections,
          activeMembershipIds: membershipIds,
          toggling: false,
        });
      } else {
        const [collections, membershipIds] = await Promise.all([
          fetchManualCollections().catch(() => get().collections),
          fetchMembershipForAsset(get().activeId),
        ]);
        if (seq !== hallSeq) return;
        set({
          collections,
          activeMembershipIds: membershipIds,
          toggling: false,
        });
      }
      syncGalleryCollectionsAndList();
    } catch (e) {
      if (seq === hallSeq) {
        set({ error: String(e), toggling: false });
      }
    }
  },

  closeHall: () => {
    hallSeq++;
    membershipSeq++;
    set({
      open: false,
      loading: false,
      toggling: false,
      error: null,
    });
  },

  reset: () => {
    hallSeq++;
    membershipSeq++;
    set({
      open: false,
      items: [],
      total: 0,
      activeId: null,
      collections: [],
      selectedCollectionId: null,
      activeMembershipIds: [],
      loading: false,
      toggling: false,
      error: null,
    });
  },

  setActiveId: (id) => {
    set({ activeId: id });
    const mSeq = ++membershipSeq;
    void fetchMembershipForAsset(id).then((ids) => {
      if (mSeq === membershipSeq && get().activeId === id) {
        set({ activeMembershipIds: ids });
      }
    });
  },

  toggleFavoriteInHall: async (assetId) => {
    if (get().toggling) return;
    const seq = hallSeq;
    set({ toggling: true, error: null });
    try {
      const fav = await assetsToggleFavorite(assetId);
      if (seq !== hallSeq) return;
      if (fav === 0) {
        // Strategy A: backend preserves collection_assets membership & asset_keeps;
        // Favorites Hall strictly hides un-favorited items from the hall stage.
        const curItems = get().items;
        const nextActive = nextActiveIdAfterRemoval(curItems, assetId);
        const remaining = curItems.filter((a) => a.id !== assetId);
        const [collections, membershipIds] = await Promise.all([
          fetchManualCollections().catch(() => get().collections),
          fetchMembershipForAsset(nextActive),
        ]);
        if (seq !== hallSeq) return;
        set({
          items: remaining,
          total: remaining.length,
          activeId: nextActive,
          collections,
          activeMembershipIds: membershipIds,
          toggling: false,
        });
      } else {
        set({ toggling: false });
        await get().refresh(assetId);
      }
      syncGalleryCollectionsAndList();
    } catch (e) {
      if (seq === hallSeq) {
        set({ error: String(e), toggling: false });
      }
    }
  },
}));
