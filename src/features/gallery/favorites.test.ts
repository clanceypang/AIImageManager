import { beforeEach, describe, expect, it, vi } from "vitest";

const api = vi.hoisted(() => ({
  assetsList: vi.fn(),
  foldersList: vi.fn(),
  charsList: vi.fn(),
  tagsList: vi.fn(),
  collectionsList: vi.fn(),
  assetsToggleFavorite: vi.fn(),
  assetsSetFavoriteMany: vi.fn(),
  assetsSetRating: vi.fn(),
  opsAssign: vi.fn(),
  opsUndo: vi.fn(),
  collectionsCreate: vi.fn(),
  collectionsDelete: vi.fn(),
  scanLibrary: vi.fn(),
  trashAssets: vi.fn(),
  trashRestore: vi.fn(),
}));
vi.mock("@/lib/ipc", () => api);
import { useGalleryStore } from "./galleryStore";

const asset = (id: number, favorite = 0) => ({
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
  favorite,
});
const page = (items: ReturnType<typeof asset>[]) => ({
  items,
  total: items.length,
});

beforeEach(() => {
  vi.clearAllMocks();
  for (const fn of [
    api.foldersList,
    api.charsList,
    api.tagsList,
    api.collectionsList,
  ])
    fn.mockResolvedValue([]);
  api.assetsList.mockResolvedValue(page([]));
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
    loading: false,
    loadingMore: false,
    error: null,
    loaded: false,
  });
});

describe("favorites", () => {
  it("loads favorites across the whole library and refreshes after unfavoriting", async () => {
    const item = asset(5, 1);
    api.assetsList.mockResolvedValue(page([item]));
    useGalleryStore.setState({
      selectedFolder: "old",
      selectedTag: "t",
      search: "x",
      activeCollection: 3,
      assets: [item],
    });
    await useGalleryStore.getState().toggleFavoritesOnly();
    expect(useGalleryStore.getState()).toMatchObject({
      favoritesOnly: true,
      selectedFolder: null,
      selectedTag: null,
      search: "",
      activeCollection: null,
    });
    expect(api.assetsList).toHaveBeenLastCalledWith(
      expect.objectContaining({
        folder: null,
        tag: null,
        search: null,
        collectionId: null,
        favorite: true,
        offset: 0,
      }),
    );
    api.assetsList.mockResolvedValue(page([]));
    api.assetsToggleFavorite.mockResolvedValue(0);
    await useGalleryStore.getState().toggleFavorite(5);
    expect(api.assetsToggleFavorite).toHaveBeenCalledWith(5);
    expect(api.assetsList).toHaveBeenCalledTimes(2);
    expect(useGalleryStore.getState().assets).toEqual([]);
  });

  it("clears filters when returning to all images and exits favorites on a tag", async () => {
    useGalleryStore.setState({
      favoritesOnly: true,
      selectedTag: "t",
      search: "x",
      activeCollection: 3,
    });
    await useGalleryStore.getState().selectFolder(null);
    expect(useGalleryStore.getState()).toMatchObject({
      favoritesOnly: false,
      selectedFolder: null,
      selectedTag: null,
      search: "",
      activeCollection: null,
    });
    expect(api.assetsList).toHaveBeenLastCalledWith(
      expect.objectContaining({
        folder: null,
        tag: null,
        search: null,
        collectionId: null,
        favorite: null,
      }),
    );
    useGalleryStore.setState({ favoritesOnly: true });
    await useGalleryStore.getState().selectTag("t");
    expect(useGalleryStore.getState()).toMatchObject({
      favoritesOnly: false,
      selectedTag: "t",
    });
  });
});
