import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { renderToStaticMarkup } from "react-dom/server";
import type { AssetDto } from "@/lib/ipc";
import { useUiStore } from "@/stores/ui";
import { onLibrarySwitched } from "@/lib/libraryLifecycle";
import {
  createSlideshowController,
  extractArtworkTitle,
  filterFavoriteOnly,
  nextActiveIdAfterRemoval,
  pickNextSlideshowIndex,
  resolveHallKeyAction,
} from "./favoritesHallLogic";

const ipcMocks = vi.hoisted(() => ({
  assetsList: vi.fn(),
  assetsToggleFavorite: vi.fn(),
  collectionsList: vi.fn(),
  collectionsForAsset: vi.fn(),
  collectionsCreateManual: vi.fn(),
  collectionsRenameManual: vi.fn(),
  collectionsDelete: vi.fn(),
  collectionsManualAddAssets: vi.fn(),
  collectionsManualRemoveAssets: vi.fn(),
}));

const galleryLoadMock = vi.hoisted(() => vi.fn(() => Promise.resolve()));
const galleryStateMock = vi.hoisted(() => ({ activeCollection: null as number | null }));
const gallerySetStateMock = vi.hoisted(() =>
  vi.fn((patch: Record<string, unknown>) => Object.assign(galleryStateMock, patch)),
);

vi.mock("@/lib/ipc", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/lib/ipc")>();
  return {
    ...actual,
    assetsList: ipcMocks.assetsList,
    assetsToggleFavorite: ipcMocks.assetsToggleFavorite,
    collectionsList: ipcMocks.collectionsList,
    collectionsForAsset: ipcMocks.collectionsForAsset,
    collectionsCreateManual: ipcMocks.collectionsCreateManual,
    collectionsRenameManual: ipcMocks.collectionsRenameManual,
    collectionsDelete: ipcMocks.collectionsDelete,
    collectionsManualAddAssets: ipcMocks.collectionsManualAddAssets,
    collectionsManualRemoveAssets: ipcMocks.collectionsManualRemoveAssets,
  };
});

vi.mock("@/features/gallery/galleryStore", () => ({
  useGalleryStore: {
    getState: () => ({
      activeCollection: galleryStateMock.activeCollection,
      load: galleryLoadMock,
    }),
    setState: gallerySetStateMock,
  },
}));

import { useFavoritesHallStore } from "./favoritesHallStore";
import { FavoritesHallView } from "./FavoritesHall";

function makeAsset(id: number, favorite: number, kept = 1): AssetDto {
  return {
    id,
    rel_path: `Alice/img_${id}.png`,
    path: `E:/synth/Alice/img_${id}.png`,
    folder: "Alice",
    filename: `img_${id}.png`,
    ext: "png",
    size: 4096,
    mtime: 1000 + id,
    width: 1200,
    height: 1600,
    content_hash: `hash_${id}`,
    rating: 0,
    favorite,
    kept,
  };
}

describe("FavoritesHall logic & store (V3-17 / V3-18)", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    ipcMocks.collectionsList.mockResolvedValue([]);
    ipcMocks.collectionsForAsset.mockResolvedValue([]);
    useFavoritesHallStore.getState().reset();
    useUiStore.setState({ privacy: false });
  });

  it("strictly filters to favorite=1 and never leaks kept-only assets", async () => {
    const mixed = [
      makeAsset(1, 1, 1),
      makeAsset(2, 0, 1),
      makeAsset(3, 1, 1),
      makeAsset(4, 0, 1),
      makeAsset(5, 1, 1),
      makeAsset(6, 0, 1),
    ];
    expect(filterFavoriteOnly(mixed).map((a) => a.id)).toEqual([1, 3, 5]);

    ipcMocks.assetsList.mockResolvedValue({ items: mixed, total: mixed.length });
    await useFavoritesHallStore.getState().openHall();

    expect(ipcMocks.assetsList).toHaveBeenCalledWith(
      expect.objectContaining({ favorite: true }),
    );
    const state = useFavoritesHallStore.getState();
    expect(state.open).toBe(true);
    expect(state.items.map((a) => a.id)).toEqual([1, 3, 5]);
    expect(state.activeId).toBe(1);
  });

  it("advances smoothly on unfavorite 3->2->1->0 and resets cleanly on library switch", async () => {
    const favs = [makeAsset(1, 1, 1), makeAsset(2, 1, 1), makeAsset(3, 1, 1)];
    useFavoritesHallStore.setState({
      open: true,
      items: favs,
      total: 3,
      activeId: 1,
    });
    ipcMocks.assetsToggleFavorite.mockResolvedValue(0);

    await useFavoritesHallStore.getState().toggleFavoriteInHall(1);
    expect(useFavoritesHallStore.getState().items.map((a) => a.id)).toEqual([2, 3]);
    expect(useFavoritesHallStore.getState().activeId).toBe(2);

    await useFavoritesHallStore.getState().toggleFavoriteInHall(2);
    expect(useFavoritesHallStore.getState().items.map((a) => a.id)).toEqual([3]);
    expect(useFavoritesHallStore.getState().activeId).toBe(3);

    await useFavoritesHallStore.getState().toggleFavoriteInHall(3);
    expect(useFavoritesHallStore.getState().items).toEqual([]);
    expect(useFavoritesHallStore.getState().activeId).toBeNull();
    expect(galleryLoadMock).toHaveBeenCalledTimes(3);

    // Library switch safely closes & resets hall
    useFavoritesHallStore.setState({ open: true, items: [makeAsset(9, 1)], activeId: 9 });
    onLibrarySwitched();
    expect(useFavoritesHallStore.getState().open).toBe(false);
    expect(useFavoritesHallStore.getState().items).toEqual([]);
    expect(useFavoritesHallStore.getState().activeId).toBeNull();
  });

  it("hides title when no explicit custom title exists and never fabricates from filename", () => {
    const a = makeAsset(7, 1);
    expect(extractArtworkTitle(a)).toBeNull();
    expect(extractArtworkTitle(a, { 7: "   " })).toBeNull();
    expect(extractArtworkTitle(a, { 7: "月下长亭" })).toBe("月下长亭");
    expect(nextActiveIdAfterRemoval([makeAsset(1, 1), makeAsset(2, 1)], 2)).toBe(1);
  });

  it("computes sequential and non-repeating random slideshow indices and isolates keys", () => {
    expect(pickNextSlideshowIndex(3, 0, "sequential")).toBe(1);
    expect(pickNextSlideshowIndex(3, 2, "sequential")).toBe(0);
    expect(pickNextSlideshowIndex(1, 0, "random")).toBe(0);
    for (let cur = 0; cur < 4; cur++) {
      for (const r of [0, 0.25, 0.5, 0.99]) {
        const next = pickNextSlideshowIndex(4, cur, "random", () => r);
        expect(next).not.toBe(cur);
        expect(next).toBeGreaterThanOrEqual(0);
        expect(next).toBeLessThan(4);
      }
    }

    expect(resolveHallKeyAction({ key: "h", itemCount: 3 })).toBe("toggle_chrome");
    expect(resolveHallKeyAction({ key: "H", itemCount: 3 })).toBe("toggle_chrome");
    expect(resolveHallKeyAction({ key: " ", itemCount: 3 })).toBe("toggle_play");
    expect(resolveHallKeyAction({ key: " ", itemCount: 1 })).toBeNull();
    expect(resolveHallKeyAction({ key: "ArrowRight", itemCount: 1 })).toBeNull();
    expect(resolveHallKeyAction({ key: "ArrowRight", itemCount: 2 })).toBe("next");
    expect(resolveHallKeyAction({ key: "Escape", itemCount: 0 })).toBe("close");
    expect(resolveHallKeyAction({ key: " ", typing: true, itemCount: 3 })).toBeNull();
  });

  it("stops slideshow and clears timers on blur, visibilitychange hidden, and dispose", () => {
    let nextId = 1;
    const activeTimers = new Map<number, () => void>();
    const blurListeners = new Set<() => void>();
    const visListeners = new Set<() => void>();
    let hidden = false;
    const onTick = vi.fn();
    const onAutoStop = vi.fn();

    const ctrl = createSlideshowController(
      {
        setIntervalFn: (fn) => {
          const id = nextId++;
          activeTimers.set(id, fn);
          return id;
        },
        clearIntervalFn: (id) => {
          activeTimers.delete(id);
        },
        addBlurListener: (fn) => blurListeners.add(fn),
        removeBlurListener: (fn) => blurListeners.delete(fn),
        addVisibilityListener: (fn) => visListeners.add(fn),
        removeVisibilityListener: (fn) => visListeners.delete(fn),
        isHidden: () => hidden,
      },
      onTick,
      onAutoStop,
    );

    ctrl.start(4000);
    expect(ctrl.isRunning()).toBe(true);
    expect(activeTimers.size).toBe(1);
    for (const fn of activeTimers.values()) fn();
    expect(onTick).toHaveBeenCalledTimes(1);

    // Window blur stops playback and removes timer + listeners
    for (const fn of Array.from(blurListeners)) fn();
    expect(ctrl.isRunning()).toBe(false);
    expect(activeTimers.size).toBe(0);
    expect(blurListeners.size).toBe(0);
    expect(onAutoStop).toHaveBeenCalledTimes(1);

    // Visibility hidden also stops playback
    ctrl.start(2000);
    hidden = true;
    for (const fn of Array.from(visListeners)) fn();
    expect(ctrl.isRunning()).toBe(false);
    expect(activeTimers.size).toBe(0);
    expect(onAutoStop).toHaveBeenCalledTimes(2);

    // Unmount dispose cleans up unconditionally
    hidden = false;
    ctrl.start(2000);
    expect(activeTimers.size).toBe(1);
    ctrl.dispose();
    expect(ctrl.isRunning()).toBe(false);
    expect(activeTimers.size).toBe(0);
    expect(blurListeners.size).toBe(0);
    expect(visListeners.size).toBe(0);
  });

  it("renders empty state, single-item disabled nav, hidden title, and privacy protection", () => {
    const baseViewProps = {
      open: true,
      loading: false,
      toggling: false,
      error: null,
      privacy: false,
      onClose: () => {},
      onSelectActiveId: () => {},
      onToggleFavorite: () => {},
    };

    // 1. Empty state with kept CTA
    const emptyHtml = renderToStaticMarkup(
      <FavoritesHallView {...baseViewProps} items={[]} activeId={null} />,
    );
    expect(emptyHtml).toContain('data-v3-favorites="true"');
    expect(emptyHtml).toContain('data-testid="hall-empty-state"');
    expect(emptyHtml).toContain('data-testid="hall-go-kept-btn"');
    expect(emptyHtml).toContain("去已保留里挑爱心");

    // 2. Single favorited item (plus kept-only item filtered out) -> prev/next/play disabled, title block auto-hidden
    const singleHtml = renderToStaticMarkup(
      <FavoritesHallView
        {...baseViewProps}
        items={[makeAsset(10, 1, 1), makeAsset(11, 0, 1)]}
        activeId={10}
      />,
    );
    expect(singleHtml).toContain("1 / 1 张");
    expect(singleHtml).not.toContain('data-testid="hall-title-block"');
    expect(singleHtml).toMatch(/data-testid="hall-prev-btn"[^>]*disabled=""/);
    expect(singleHtml).toMatch(/data-testid="hall-next-btn"[^>]*disabled=""/);
    expect(singleHtml).toMatch(/data-testid="hall-play-toggle"[^>]*disabled=""/);
    expect(singleHtml).toContain('data-testid="hall-collection-slot"');

    // 3. Explicit custom title renders only when provided and privacy is off
    const titledHtml = renderToStaticMarkup(
      <FavoritesHallView
        {...baseViewProps}
        items={[makeAsset(10, 1, 1), makeAsset(12, 1, 1)]}
        activeId={10}
        customTitles={{ 10: "月下长亭" }}
      />,
    );
    expect(titledHtml).toContain('data-testid="hall-title-block"');
    expect(titledHtml).toContain("月下长亭");

    // 4. Privacy mode -> data-privacy="true", main/backdrop/filmstrip blur classes & desensitized caption
    const privHtml = renderToStaticMarkup(
      <FavoritesHallView
        {...baseViewProps}
        privacy={true}
        items={[makeAsset(10, 1, 1), makeAsset(12, 1, 1)]}
        activeId={10}
        customTitles={{ 10: "敏感作品标题" }}
      />,
    );
    expect(privHtml).toContain('data-privacy="true"');
    expect(privHtml).toContain('data-testid="hall-privacy-badge"');
    expect(privHtml).toContain("v3-hall-main-img");
    expect(privHtml).toContain("v3-hall-backdrop");
    expect(privHtml).toContain("v3-hall-film-img");
    expect(privHtml).toContain("隐私保护已开启 · 已隐藏人物与文件名");
    expect(privHtml).not.toContain("敏感作品标题");
    expect(privHtml).not.toContain("Alice");

    // Verify CSS strictly blurs all three layers in privacy mode
    const css = readFileSync(
      resolve(import.meta.dirname, "favorites-hall.css"),
      "utf8",
    );
    expect(css).toContain('[data-privacy="true"] .v3-hall-main-img');
    expect(css).toContain('[data-privacy="true"] .v3-hall-backdrop');
    expect(css).toContain('[data-privacy="true"] .v3-hall-film-img');
    expect(css).toContain("prefers-reduced-motion: reduce");
  });

  it("supports V3-19 manual collection switching, multi-collection membership, and Strategy A UI", async () => {
    const manualCols = [
      { id: 101, name: "精选立绘", kind: "manual", rules_json: "", count: 2, favorite_count: 1 },
      { id: 102, name: "壁纸候选", kind: "manual", rules_json: "", count: 1, favorite_count: 1 },
      { id: 201, name: "智能规则集", kind: "smart", rules_json: "{}", count: 5, favorite_count: 2 },
    ];
    ipcMocks.collectionsList.mockResolvedValue(manualCols);
    ipcMocks.collectionsForAsset.mockResolvedValue([101, 102]);
    ipcMocks.assetsList.mockResolvedValue({ items: [makeAsset(10, 1, 1)], total: 1 });
    ipcMocks.collectionsManualRemoveAssets.mockResolvedValue(1);
    ipcMocks.collectionsCreateManual.mockResolvedValue(103);

    await useFavoritesHallStore.getState().openHall(10, 101);
    expect(ipcMocks.assetsList).toHaveBeenCalledWith(
      expect.objectContaining({ favorite: true, collectionId: 101 }),
    );
    expect(useFavoritesHallStore.getState().collections.map((c) => c.id)).toEqual([101, 102]);
    expect(useFavoritesHallStore.getState().activeMembershipIds).toEqual([101, 102]);

    // Removing from currently viewed collection 101 removes it from stage without affecting 102
    ipcMocks.collectionsForAsset.mockResolvedValue([102]);
    await useFavoritesHallStore.getState().toggleAssetMembership(101, 10);
    expect(ipcMocks.collectionsManualRemoveAssets).toHaveBeenCalledWith(101, [10]);
    expect(useFavoritesHallStore.getState().items).toEqual([]);

    // Deleting the collection active in Gallery clears Gallery's stale activeCollection filter
    galleryStateMock.activeCollection = 101;
    ipcMocks.collectionsDelete.mockResolvedValue(undefined);
    ipcMocks.collectionsList.mockResolvedValue([manualCols[1], manualCols[2]]);
    await useFavoritesHallStore.getState().deleteManualCollection(101);
    expect(gallerySetStateMock).toHaveBeenCalledWith({
      activeCollection: null,
      selectedIds: [],
    });
    expect(useFavoritesHallStore.getState().selectedCollectionId).toBeNull();

    // SSR renders manual collection chips, rename/delete controls, membership button, and Strategy A empty state
    const html = renderToStaticMarkup(
      <FavoritesHallView
        open={true}
        items={[]}
        activeId={null}
        collections={manualCols}
        selectedCollectionId={101}
        activeMembershipIds={[]}
        loading={false}
        toggling={false}
        error={null}
        privacy={false}
        onClose={() => {}}
        onSelectActiveId={() => {}}
        onToggleFavorite={() => {}}
        onSelectCollection={() => {}}
        onCreateManualCollection={() => Promise.resolve(103)}
        onRenameManualCollection={() => Promise.resolve()}
        onDeleteManualCollection={() => Promise.resolve()}
        onToggleAssetMembership={() => {}}
      />,
    );
    expect(html).toContain('data-testid="hall-col-all"');
    expect(html).toContain("精选立绘");
    expect(html).toContain("壁纸候选");
    expect(html).not.toContain("智能规则集");
    expect(html).toContain('data-testid="hall-col-rename-btn"');
    expect(html).toContain('data-testid="hall-col-delete-btn"');
    expect(html).toContain('data-testid="hall-back-all-favs-btn"');
    expect(html).toContain("成员归属仍保留在图库中");
  });
});
