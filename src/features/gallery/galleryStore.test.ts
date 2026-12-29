import { beforeEach, describe, expect, it, vi } from "vitest";

const api = vi.hoisted(() => ({
  assetsList: vi.fn(),
  foldersList: vi.fn(),
  charsList: vi.fn(),
  tagsList: vi.fn(),
  collectionsList: vi.fn(),
  collectionsCreate: vi.fn(),
  collectionsDelete: vi.fn(),
  opsAssign: vi.fn(),
  opsUndo: vi.fn(),
  scanLibrary: vi.fn(),
  assetsSetRating: vi.fn(),
  assetsToggleFavorite: vi.fn(),
  keepsRevoke: vi.fn(),
  keepsSummary: vi.fn(),
  trashAssets: vi.fn(),
  trashRestore: vi.fn(),
}));

vi.mock("@/lib/ipc", () => api);

import { useGalleryStore } from "./galleryStore";

function asset(id: number) {
  return {
    id,
    rel_path: `p/${id}.jpg`,
    path: `C:/lib/p/${id}.jpg`,
    folder: "p",
    filename: `${id}.jpg`,
    ext: "jpg",
    size: 1,
    mtime: 0,
    width: 10,
    height: 10,
    content_hash: `h${id}`,
    rating: 0,
    favorite: 0,
  };
}

beforeEach(() => {
  vi.clearAllMocks();
  api.foldersList.mockResolvedValue([]);
  api.charsList.mockResolvedValue([]);
  api.tagsList.mockResolvedValue([]);
  api.collectionsList.mockResolvedValue([]);
  api.keepsSummary.mockResolvedValue({
    root_id: 1,
    active_kept_count: 0,
    active_favorite_count: 0,
  });
  useGalleryStore.setState({
    assets: [],
    total: 0,
    selectedIds: [],
    anchor: null,
    selectedFolder: null,
    selectedTag: null,
    activeCollection: null,
    search: "",
    favoritesOnly: false,
    keptOnly: false,
    keptCount: 0,
    loading: false,
    loadingMore: false,
    error: null,
    loaded: false,
  });
});

describe("galleryStore (R3 server-side querying)", () => {
  it("discards stale load responses (request sequencing)", async () => {
    let resolveA: (v: unknown) => void = () => {};
    let resolveB: (v: unknown) => void = () => {};
    api.assetsList
      .mockImplementationOnce(
        () =>
          new Promise((r) => {
            resolveA = r;
          }),
      )
      .mockImplementationOnce(
        () =>
          new Promise((r) => {
            resolveB = r;
          }),
      );

    const p1 = useGalleryStore.getState().load();
    const p2 = useGalleryStore.getState().load();
    resolveB({ items: [asset(2)], total: 1 });
    await p2;
    expect(useGalleryStore.getState().assets.map((a) => a.id)).toEqual([2]);

    resolveA({ items: [asset(1)], total: 1 });
    await p1;
    expect(useGalleryStore.getState().assets.map((a) => a.id)).toEqual([2]);
    expect(useGalleryStore.getState().loading).toBe(false);
  });

  it("loads pages and appends via loadMore with server-side filters", async () => {
    api.assetsList
      .mockResolvedValueOnce({ items: [asset(1), asset(2)], total: 3 })
      .mockResolvedValueOnce({ items: [asset(3)], total: 3 });

    await useGalleryStore.getState().load();
    expect(api.assetsList).toHaveBeenLastCalledWith(
      expect.objectContaining({
        folder: null,
        tag: null,
        search: null,
        favorite: null,
        collectionId: null,
        limit: 200,
        offset: 0,
      }),
    );
    expect(useGalleryStore.getState().total).toBe(3);
    expect(useGalleryStore.getState().assets.map((a) => a.id)).toEqual([1, 2]);

    await useGalleryStore.getState().loadMore();
    expect(api.assetsList).toHaveBeenLastCalledWith(
      expect.objectContaining({ limit: 200, offset: 2 }),
    );
    expect(useGalleryStore.getState().assets.map((a) => a.id)).toEqual([1, 2, 3]);
    expect(useGalleryStore.getState().total).toBe(3);

    // Nothing left to load -> no extra request.
    const calls = api.assetsList.mock.calls.length;
    await useGalleryStore.getState().loadMore();
    expect(api.assetsList.mock.calls.length).toBe(calls);
  });

  it("applies collections server-side and clears other filters/selection", async () => {
    api.assetsList.mockResolvedValue({ items: [], total: 0 });
    useGalleryStore.setState({
      selectedFolder: "旧人物",
      selectedTag: "旧标签",
      search: "旧搜索",
      favoritesOnly: true,
      selectedIds: [9],
      anchor: 9,
    });

    await useGalleryStore.getState().applyCollection(7);
    expect(api.assetsList).toHaveBeenLastCalledWith(
      expect.objectContaining({
        collectionId: 7,
        folder: null,
        tag: null,
        search: null,
        favorite: null,
      }),
    );
    const s = useGalleryStore.getState();
    expect(s.activeCollection).toBe(7);
    expect(s.selectedFolder).toBeNull();
    expect(s.search).toBe("");
    expect(s.selectedIds).toEqual([]);
  });

  it("sends favorite=true to the backend and clears the active collection", async () => {
    api.assetsList.mockResolvedValue({ items: [], total: 0 });
    useGalleryStore.setState({ activeCollection: 3 });
    await useGalleryStore.getState().toggleFavoritesOnly();
    expect(api.assetsList).toHaveBeenLastCalledWith(
      expect.objectContaining({ favorite: true, collectionId: null }),
    );
    expect(useGalleryStore.getState().activeCollection).toBeNull();
  });

  it("prunes selection to still-visible assets after a reload", async () => {
    useGalleryStore.setState({ selectedIds: [1, 2], anchor: 1 });
    api.assetsList.mockResolvedValueOnce({ items: [asset(1)], total: 1 });
    await useGalleryStore.getState().load();
    expect(useGalleryStore.getState().selectedIds).toEqual([1]);
    expect(useGalleryStore.getState().anchor).toBeNull();
  });

  it("supports selectAll, invertSelection, clearSelection and preserves selection when trashing an unselected image", async () => {
    useGalleryStore.setState({
      assets: [asset(1), asset(2), asset(3), asset(4)],
      total: 4,
      selectedIds: [2],
      anchor: 2,
    });
    useGalleryStore.getState().selectAll();
    expect(useGalleryStore.getState().selectedIds).toEqual([1, 2, 3, 4]);

    useGalleryStore.getState().clearSelection();
    expect(useGalleryStore.getState().selectedIds).toEqual([]);

    useGalleryStore.setState({ selectedIds: [1, 3], anchor: 3 });
    useGalleryStore.getState().invertSelection();
    expect(useGalleryStore.getState().selectedIds).toEqual([2, 4]);

    // Trashing unselected item #3 via context menu keeps #2 and #4 selected.
    api.trashAssets.mockResolvedValueOnce("op-single");
    api.assetsList.mockResolvedValueOnce({
      items: [asset(1), asset(2), asset(4)],
      total: 3,
    });
    await useGalleryStore.getState().trashIds([3]);
    expect(api.trashAssets).toHaveBeenCalledWith([3]);
    expect(useGalleryStore.getState().selectedIds).toEqual([2, 4]);
    expect(useGalleryStore.getState().toast).toMatchObject({
      opId: "op-single",
      kind: "trash",
    });
  });

  it("supports keptOnly filter, D2 favorite->keep coupling, and explicit revokeKeep (V3-05 / V3-06)", async () => {
    api.assetsList.mockResolvedValue({
      items: [{ ...asset(1), kept: 1, favorite: 0 }],
      total: 1,
    });
    api.keepsSummary.mockResolvedValue({
      root_id: 1,
      active_kept_count: 1,
      active_favorite_count: 0,
    });

    await useGalleryStore.getState().toggleKeptOnly();
    expect(api.assetsList).toHaveBeenLastCalledWith(
      expect.objectContaining({ kept: true, favorite: null, collectionId: null }),
    );
    expect(useGalleryStore.getState().keptOnly).toBe(true);
    expect(useGalleryStore.getState().keptCount).toBe(1);

    // Favoriting sets kept=1; unfavoriting leaves kept=1 intact!
    useGalleryStore.setState({
      keptOnly: false,
      assets: [{ ...asset(2), kept: 0, favorite: 0 }],
    });
    api.assetsToggleFavorite.mockResolvedValueOnce(1).mockResolvedValueOnce(0);
    await useGalleryStore.getState().toggleFavorite(2);
    expect(useGalleryStore.getState().assets[0]).toMatchObject({
      id: 2,
      favorite: 1,
      kept: 1,
    });
    await useGalleryStore.getState().toggleFavorite(2);
    expect(useGalleryStore.getState().assets[0]).toMatchObject({
      id: 2,
      favorite: 0,
      kept: 1,
    });

    // Explicit revokeKeep clears kept=0 without touching favorite.
    api.keepsRevoke.mockResolvedValueOnce({
      root_id: 1,
      requested: 1,
      revoked: 1,
      still_favorited_ids: [],
    });
    api.keepsSummary.mockResolvedValueOnce({
      root_id: 1,
      active_kept_count: 0,
      active_favorite_count: 0,
    });
    await useGalleryStore.getState().revokeKeep([2]);
    expect(useGalleryStore.getState().assets[0]).toMatchObject({
      id: 2,
      kept: 0,
      favorite: 0,
    });
    expect(useGalleryStore.getState().keptCount).toBe(0);
  });
});
