import { beforeEach, describe, expect, it, vi } from "vitest";
import { renderToStaticMarkup } from "react-dom/server";
import Gallery from "@/features/gallery/Gallery";
import Characters from "@/features/characters/Characters";
import Duplicates from "@/features/duplicates/Duplicates";
import Lightbox, { computeLightboxFittedBox } from "@/features/lightbox/Lightbox";
import TaskBlockedBanner from "@/components/TaskBlockedBanner";
import type { AssetDto, CharacterDto, DupGroup } from "@/lib/ipc";

/**
 * SSR smoke tests for the break-ui parity fixes.
 * Zustand v5 serves its initial state to SSR snapshots, so the stores are
 * replaced with plain state holders that each test can fill.
 */
const holder = vi.hoisted(() => ({
  gallery: { current: {} as Record<string, unknown> },
  characters: { current: {} as Record<string, unknown> },
  duplicates: { current: {} as Record<string, unknown> },
}));

vi.mock("@/features/gallery/galleryStore", () => ({
  useGalleryStore: Object.assign(() => holder.gallery.current, {
    setState: (p: Record<string, unknown>) =>
      Object.assign(holder.gallery.current, p),
    getState: () => holder.gallery.current,
  }),
}));
vi.mock("@/features/characters/charactersStore", () => ({
  useCharactersStore: Object.assign(() => holder.characters.current, {
    setState: (p: Record<string, unknown>) =>
      Object.assign(holder.characters.current, p),
    getState: () => holder.characters.current,
  }),
}));
vi.mock("@/features/duplicates/duplicatesStore", () => ({
  useDuplicatesStore: Object.assign(() => holder.duplicates.current, {
    setState: (p: Record<string, unknown>) =>
      Object.assign(holder.duplicates.current, p),
    getState: () => holder.duplicates.current,
  }),
}));

const baseAsset: AssetDto = {
  id: 1,
  rel_path: "dana/IMG_0001.jpg",
  path: "E:/lib/dana/IMG_0001.jpg",
  folder: "dana",
  filename: "IMG_0001.jpg",
  ext: "jpg",
  size: 1536,
  mtime: 0,
  width: 1920,
  height: 1080,
  content_hash: "hash",
  rating: 0,
  favorite: 0,
};

function asset(over: Partial<AssetDto> = {}): AssetDto {
  return { ...baseAsset, ...over };
}

const baseChar: CharacterDto = {
  name: "dana",
  count: 12,
  display_name: "",
  source: "某作品",
  author: "",
  rating: 0,
  note: "",
  cover_hash: null,
  favorite_count: 0,
};

function char(over: Partial<CharacterDto> = {}): CharacterDto {
  return { ...baseChar, ...over };
}

const baseDup = {
  asset_id: 1,
  filename: "IMG_0001.jpg",
  folder: "dana",
  width: 1920,
  height: 1080,
  size: 1536,
  content_hash: "hash",
  distance_bits: 3,
  is_keeper: true,
  rel_path: "dana/IMG_0001.jpg",
};

beforeEach(() => {
  holder.gallery.current = {
    assets: [],
    folders: [],
    chars: [],
    tags: [],
    collections: [],
    selectedFolder: null,
    selectedTag: null,
    activeCollection: null,
    search: "",
    total: 0,
    loading: false,
    error: null,
    selectedIds: [],
    anchor: null,
    toast: null,
    loaded: true,
    favoritesOnly: false,
    load: () => Promise.resolve(),
    clearSelection: () => {},
  };
  holder.characters.current = {
    characters: [],
    unnamed: 0,
    detail: null,
    detailAssets: [],
    detailTotal: 0,
    detailName: null,
    wallScrollTop: 0,
    setWallScrollTop: () => {},
    loading: false,
    error: null,
    toast: null,
  };
  holder.duplicates.current = {
    groups: [],
    kind: "exact",
    threshold: 6,
    loading: false,
    error: null,
    lastRun: null,
    toast: null,
  };
});

describe("Gallery", () => {
  it("shows onboarding copy only for a truly empty library", () => {
    const html = renderToStaticMarkup(<Gallery />);
    expect(html).toContain("还没有可浏览的图片");
    expect(html).toContain("选择图库目录");
    expect(html).not.toContain("没有找到匹配的图片");
  });

  it("shows filtered-empty copy with a clear-filters action when the library has images", () => {
    Object.assign(holder.gallery.current, { total: 10, search: "不存在" });
    const html = renderToStaticMarkup(<Gallery />);
    expect(html).toContain("没有找到匹配的图片");
    expect(html).toContain("清除筛选");
    expect(html).not.toContain("还没有可浏览的图片");
  });

  it("formats counts, guards 0×0 dims, hides blank tags and labels blank folders", () => {
    Object.assign(holder.gallery.current, {
      assets: [
        asset({
          id: 7,
          folder: "   ",
          filename: "微信图片_20250914183022_最终版_修复_修复.jpg",
          width: 0,
          height: 0,
          size: 3.7 * 1024 * 1024 * 1024,
        }),
      ],
      total: 1284,
      folders: [{ name: "   ", count: 1284 }],
      tags: [
        { name: "   ", count: 3 },
        { name: "夜景", count: 1284 },
      ],
      selectedIds: [7],
    });
    const html = renderToStaticMarkup(<Gallery />);
    expect(html).toContain("1 / 1,284 张");
    expect(html).toContain("已选 1 张");
    expect(html).toContain("（无名称）");
    expect(html).toContain("#夜景");
    expect(html).not.toContain("#   ");
    expect(html).toContain("未知");
    expect(html).toContain("3.7 GB");
    expect(html).toContain(
      'title="微信图片_20250914183022_最终版_修复_修复.jpg · （无名称）"',
    );
  });

  it("keeps the right-hand preview mounted during multi-select and exposes select-all/invert/clear controls", () => {
    Object.assign(holder.gallery.current, {
      assets: [
        asset({ id: 7, filename: "first.jpg" }),
        asset({ id: 8, filename: "second.jpg" }),
        asset({ id: 9, filename: "third.jpg" }),
      ],
      total: 3,
      selectedIds: [7, 8],
    });
    const html = renderToStaticMarkup(<Gallery />);
    expect(html).toContain('data-testid="gallery-inspector"');
    expect(html).toContain("已选 2 张");
    expect(html).toContain("second.jpg");
    expect(html).toContain("移入回收站（当前图）");
    expect(html).toContain("移入回收站（2 张）");
    expect(html).toContain("全选");
    expect(html).toContain("反选");
    expect(html).toContain("清除多选");
  });

  it("mounts the fixed single-line selection bar at 0 selected without opening inspector or duplicating toolbar batch buttons (SCREEN-01 R-01/R-02)", () => {
    Object.assign(holder.gallery.current, {
      assets: [
        asset({ id: 1, filename: "a.jpg" }),
        asset({ id: 2, filename: "b.jpg" }),
      ],
      total: 2,
      selectedIds: [],
    });
    const html = renderToStaticMarkup(<Gallery />);
    expect(html).not.toContain('data-testid="gallery-inspector"');
    expect(html).toContain('data-testid="gallery-toolbar"');
    expect(html).toContain('data-testid="gallery-selection-bar"');
    expect(html).toContain("已选 0 张");
    expect(html).toContain("移入回收站（0 张）");
    // Only one set of select-all/invert/clear buttons exists (no duplicate toolbar row).
    expect(html.match(/>全选</g)?.length ?? 0).toBe(1);
    expect(html.match(/>反选</g)?.length ?? 0).toBe(1);
    expect(html.match(/>清除多选</g)?.length ?? 0).toBe(1);
  });

  it("keeps fixed single-line selection bar classes across counts 0, 1, 10, 100", () => {
    const items = Array.from({ length: 100 }, (_, i) =>
      asset({ id: i + 1, filename: `img_${i + 1}.jpg` }),
    );
    for (const count of [0, 1, 10, 100]) {
      Object.assign(holder.gallery.current, {
        assets: items,
        total: 100,
        selectedIds: items.slice(0, count).map((a) => a.id),
      });
      const html = renderToStaticMarkup(<Gallery />);
      expect(html).toContain('data-testid="gallery-selection-bar"');
      expect(html).toContain(`已选 ${count} 张`);
      expect(html).toContain("h-11 shrink-0 flex-nowrap");
    }
  });

  it("renders V3-14 density slider and V3-15 grid/justified layout toggle inside the 44px toolbar", () => {
    Object.assign(holder.gallery.current, {
      assets: [asset({ id: 1, kept: 1, favorite: 1 })],
      total: 1,
      selectedIds: [],
    });
    const html = renderToStaticMarkup(<Gallery />);
    expect(html).toContain('data-testid="gallery-layout-toggle"');
    expect(html).toContain('data-testid="gallery-layout-grid"');
    expect(html).toContain('data-testid="gallery-layout-justified"');
    expect(html).toContain('data-testid="gallery-density-slider"');
    expect(html).toContain('data-testid="card-kept-badge"');
    expect(html).toContain("focus-visible:opacity-100");
  });

  it("separates V3-19 manual collections from smart collections in Gallery sidebar", () => {
    holder.gallery.current = {
      ...holder.gallery.current,
      collections: [
        { id: 11, name: "精选立绘", kind: "manual", rules_json: "", count: 3, favorite_count: 2 },
        { id: 22, name: "智能四星", kind: "smart", rules_json: "{}", count: 8, favorite_count: 4 },
      ],
      assets: [asset({ id: 1, favorite: 1, kept: 1 })],
      total: 1,
    };
    const html = renderToStaticMarkup(<Gallery />);
    expect(html).toContain('data-testid="gallery-manual-collections-section"');
    expect(html).toContain('data-testid="gallery-smart-collections-section"');
    expect(html).toContain("精选立绘");
    expect(html).toContain("智能四星");
    expect(html).toContain('data-testid="gallery-batch-add-manual-btn"');
  });
});

describe("Characters", () => {
  it("labels whitespace names, formats counts, and has no phantom unnamed card", () => {
    holder.characters.current = {
      ...holder.characters.current,
      characters: [char({ name: "   ", count: 1284 })],
      unnamed: 0,
    };
    const html = renderToStaticMarkup(<Characters />);
    expect(html).toContain("（无名称）");
    expect(html).toContain("1,284 张");
    expect(html).toContain("1 位人物");
    expect(html).not.toContain("未命名");
  });

  it("shows onboarding only when there are no characters and no unnamed images", () => {
    const html = renderToStaticMarkup(<Characters />);
    expect(html).toContain("还没有人物，先扫描一个图库目录。");
  });

  it("renders V3-16 scoped wall tokens, empty-character badge, unnamed card, and accent CTA", () => {
    holder.characters.current = {
      ...holder.characters.current,
      characters: [
        char({ name: "测试空人物", count: 0, cover_hash: null }),
        char({
          name: "超长名称测试人物_防溢出核验专用角色名_0123456789",
          count: 5,
          cover_hash: "h_long",
        }),
      ],
      unnamed: 3,
    };
    const html = renderToStaticMarkup(<Characters />);
    expect(html).toContain('data-v3-characters="true"');
    expect(html).toContain('data-testid="characters-wall-scroll"');
    expect(html).toContain('data-testid="char-card-empty-badge"');
    expect(html).toContain("空人物");
    expect(html).toContain('data-testid="char-card-unnamed"');
    expect(html).toContain("v3-accent-btn");
  });

  it("renders V3-16 missing-cover fallback with reselect-cover entry in detail view", () => {
    holder.characters.current = {
      ...holder.characters.current,
      detailName: "Alice",
      detail: char({ name: "Alice", count: 2, cover_hash: null }),
      detailAssets: [asset({ id: 2, folder: "Alice", content_hash: "h2" })],
      detailTotal: 1,
    };
    const html = renderToStaticMarkup(<Characters />);
    expect(html).toContain('data-v3-characters="true"');
    expect(html).toContain('data-testid="char-detail-cover-fallback"');
    expect(html).toContain('data-testid="char-reselect-cover-btn"');
    expect(html).toContain("重选封面");
  });
});

describe("Duplicates", () => {
  it("formats counts and guards blank folder / unknown dims / GB sizes", () => {
    const group: DupGroup = {
      id: 1,
      run_id: 1,
      keeper_asset_id: 1,
      assets: [
        {
          ...baseDup,
          folder: "   ",
          width: 0,
          height: 0,
          size: 3.7 * 1024 * 1024 * 1024,
        },
      ],
    };
    Object.assign(holder.duplicates.current, { groups: [group] });
    const html = renderToStaticMarkup(<Duplicates />);
    expect(html).toContain("（无名称）");
    expect(html).toContain("未知");
    expect(html).toContain("3.7 GB");
    expect(html).toContain("共 1 组");
    expect(html).toContain("将回收 0 张");
  });

  it("shows a visible explanation banner when disabled by a running AI task", () => {
    const html = renderToStaticMarkup(
      <TaskBlockedBanner
        activeTask="organize_run_ai"
        blocked="正在进行整理 AI"
        actionHint="重复检测与清理按钮"
        currentView="duplicates"
      />,
    );
    expect(html).toContain('data-testid="task-blocked-banner"');
    expect(html).toContain("整理 AI");
    expect(html).toContain("重复检测与清理按钮");
    expect(html).toContain("前往查看进度");
  });
});

describe("Lightbox", () => {
  it("guards unknown dimensions and labels blank folders", () => {
    const html = renderToStaticMarkup(
      <Lightbox
        asset={asset({
          folder: "   ",
          width: 0,
          height: 0,
          size: 2 * 1024 * 1024 * 1024,
        })}
        onClose={() => {}}
        onRate={() => {}}
        onToggleFavorite={() => {}}
        onTagsChanged={() => {}}
      />,
    );
    expect(html).toContain("（无名称）");
    expect(html).toContain("未知");
    expect(html).toContain("2.0 GB");
    expect(html).toContain('title="IMG_0001.jpg"');
    expect(html).not.toContain("aspect-ratio:");
  });

  it("locks 320->1280 fitted box dimensions when image dimensions are known (SCREEN-01 R-04)", () => {
    const html = renderToStaticMarkup(
      <Lightbox
        asset={asset({ width: 900, height: 1600, content_hash: "portrait" })}
        onClose={() => {}}
        onRate={() => {}}
        onToggleFavorite={() => {}}
        onTagsChanged={() => {}}
      />,
    );
    expect(html).toContain("http://thumb.localhost/portrait_320.jpg");
    expect(html).toContain("width:720px");
    expect(html).toContain("aspect-ratio:900 / 1600");

    // Stage-fitted box matches exact 1280px target clamped to stage viewport.
    expect(computeLightboxFittedBox(900, 1600, 2512, 1249.19)).toEqual({
      width: "702.67px",
      height: "1249.19px",
    });
    expect(computeLightboxFittedBox(1600, 900, 2512, 1249.19)).toEqual({
      width: "1280px",
      height: "720px",
    });
    // Smaller images are not upscaled past their natural dimensions.
    expect(computeLightboxFittedBox(600, 400, 2512, 1249.19)).toEqual({
      width: "600px",
      height: "400px",
    });
    // Missing metadata cleanly falls back to null.
    expect(computeLightboxFittedBox(0, 0, 1440, 900)).toBeNull();
  });
});
