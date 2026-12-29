import { beforeEach, describe, expect, it, vi } from "vitest";
import { renderToStaticMarkup } from "react-dom/server";
import type { AssetDto, CharacterDto } from "@/lib/ipc";

const holder = vi.hoisted(() => ({
  state: { current: {} as Record<string, unknown> },
  taskActive: null as string | null,
}));

vi.mock("@/lib/taskGate", async () => {
  const actual = await vi.importActual<typeof import("@/lib/taskGate")>("@/lib/taskGate");
  const useTaskGate = Object.assign(
    (selector?: (s: { active: string | null }) => unknown) => {
      const snap = { active: holder.taskActive };
      return selector ? selector(snap) : snap;
    },
    {
      getState: () => ({ active: holder.taskActive }),
      setState: (patch: { active?: string | null }) => {
        if ("active" in patch) holder.taskActive = patch.active ?? null;
      },
    },
  );
  return { ...actual, useTaskGate };
});

vi.mock("./screeningStore", () => ({
  SCREENING_SCOPES: [
    { value: "all", label: "全部" },
    { value: "favorite", label: "已收藏" },
    { value: "rating4", label: "4 星及以上" },
  ],
  useScreeningStore: Object.assign(
    () => holder.state.current,
    {
      getState: () => holder.state.current,
      setState: (p: Record<string, unknown>) =>
        Object.assign(holder.state.current, p),
    },
  ),
}));

import ScreeningView, { resolveRestoredScrollTop } from "./ScreeningView";
import {
  ScreeningDraftGuardDialog,
  ScreeningKeepReviewDialog,
} from "./ScreeningDialogs";

function asset(id: number, over: Partial<AssetDto> = {}): AssetDto {
  return {
    id,
    rel_path: `dana/${id}.jpg`,
    path: `C:/lib/dana/${id}.jpg`,
    folder: "dana",
    filename: `IMG_${id}.jpg`,
    ext: "jpg",
    size: 10,
    mtime: 0,
    width: 100,
    height: 100,
    content_hash: `h${id}`,
    rating: 0,
    favorite: 0,
    ...over,
  };
}

const characters: CharacterDto[] = [
  {
    name: "bob",
    count: 3,
    display_name: "鲍勃",
    source: "",
    author: "",
    rating: 0,
    note: "",
    cover_hash: null,
    favorite_count: 0,
  },
];

function baseState() {
  return {
    character: "dana",
    scope: "all",
    assets: [asset(1), asset(2), asset(3)],
    total: 3,
    loading: false,
    loadingMore: false,
    error: null,
    currentId: 2,
    pickedIds: [1, 3],
    pickHistory: [{ pickedIds: [1], anchorId: 1, currentId: 1 }],
    selectedIds: [],
    anchorId: 1,
    fullscreen: false,
    spaceAdvance: true,
    busy: null,
    outcome: null,
    pendingDelete: null,
    open: vi.fn(),
    close: vi.fn(),
    setScope: vi.fn(),
    reload: vi.fn(),
    loadMore: vi.fn(),
    setCurrent: vi.fn(),
    step: vi.fn(),
    pickThumb: vi.fn(),
    togglePick: vi.fn(),
    toggleCurrentPick: vi.fn(),
    selectAllPicks: vi.fn(),
    invertPicks: vi.fn(),
    clearPicks: vi.fn(),
    undoPick: vi.fn(),
    favoritePicked: vi.fn(),
    confirmPickedKeeps: vi.fn(),
    revokeKeep: vi.fn(),
    saveDraft: vi.fn(),
    clearSavedDraft: vi.fn(),
    restoredScrollTop: null,
    consumeRestoredScrollTop: vi.fn(),
    assignTargets: vi.fn(),
    clickThumb: vi.fn(),
    toggleCheckbox: vi.fn(),
    toggleCurrent: vi.fn(),
    toggleFullscreen: vi.fn(),
    requestDeleteSelected: vi.fn(),
    requestDeleteFromContext: vi.fn(),
    cancelDelete: vi.fn(),
    confirmDelete: vi.fn(),
    favoriteSelected: vi.fn(),
    assignSelected: vi.fn(),
    undoTrash: vi.fn(),
    reveal: vi.fn(),
    clearError: vi.fn(),
    dismissOutcome: vi.fn(),
    clearSelection: vi.fn(),
  };
}

function render(over: Record<string, unknown> = {}) {
  holder.state.current = { ...baseState(), ...over };
  return renderToStaticMarkup(
    <ScreeningView
      character="dana"
      characters={characters}
      onExit={() => {}}
    />,
  );
}

beforeEach(() => {
  holder.state.current = baseState();
  holder.taskActive = null;
});

describe("ScreeningView", () => {
  it("renders the character's thumbnails, preview, pick draft count and isolated actions", () => {
    const html = render();
    expect(html).toContain("筛图 · dana");
    expect(html).toContain("已显示 3 / 3 张");
    expect(html).toContain("已挑 2 张");
    expect(html).toContain("IMG_1.jpg");
    expect(html).toContain("IMG_2.jpg");
    expect(html).toContain("IMG_3.jpg");
    expect(html).toContain("http://thumb.localhost/h2_320.jpg");
    expect(html).toContain("撤销");
    expect(html).toContain("确认保留");
    expect(html).toContain("收藏");
    expect(html).toContain("指派到…");
    expect(html).toContain("移入回收站");
    expect(html).toContain("全选");
    expect(html).toContain("反选");
    expect(html).toContain("清除多选");
    expect(html).toContain("筛选范围");
    expect(html).toContain("已挑好图受保护");
    // Two tiles are picked (ids 1 and 3), the current tile (id 2) is not.
    expect(html.match(/aria-checked="true"/g)?.length ?? 0).toBeGreaterThanOrEqual(2);
    expect(html).not.toContain("加载更多");
    expect(html).not.toContain("data-screening-fullscreen");
  });

  it("shows pagination count when more images remain", () => {
    const html = render({ total: 5 });
    expect(html).toContain("已显示 3 / 5 张");
    expect(html).toContain("加载更多（剩余 2 张）");
  });

  it("renders loading and empty states", () => {
    expect(render({ assets: [], total: 0, loading: true, currentId: null, selectedIds: [] })).toContain(
      "正在加载该人物的图片…",
    );
    const empty = render({ assets: [], total: 0, currentId: null, selectedIds: [] });
    expect(empty).toContain("该人物还没有图片，或图片已被全部移走。");
    expect(empty).toContain("暂无可预览的图片");
  });

  it("shows the delete confirmation with frozen targets while deleting", () => {
    const html = render({
      pendingDelete: { ids: [1, 3], scope: "selected" },
      busy: "trash",
    });
    expect(html).toContain("将已选的 2 张移入回收站");
    expect(html).toContain("处理中…");
    expect(html).toContain("data-testid=\"delete-thumbs\"");
  });

  it("reports partial failure with filenames, reasons and an undo action", () => {
    const html = render({
      outcome: {
        kind: "trash",
        tone: "partial",
        message: "已移入回收站 1 张，1 张未移动并保留勾选",
        issues: [{ id: 3, reason: "文件被占用" }],
        opId: "op-partial",
      },
    });
    expect(html).toContain("已移入回收站 1 张，1 张未移动并保留勾选");
    expect(html).toContain("IMG_3.jpg：文件被占用");
    expect(html).toContain("撤销移入");
  });

  it("shows the unknown-outcome warning without claiming a move", () => {
    const html = render({
      outcome: {
        kind: "trash",
        tone: "error",
        message:
          "已提交移入回收站请求，但 2 张结果未知，已保留勾选；请刷新或撤销确认，勿重复操作",
        issues: [{ id: 1, reason: "结果未知：操作明细与图片列表均无法读取，请刷新或撤销确认" }],
        opId: "op-unknown",
      },
    });
    expect(html).toContain("结果未知");
    expect(html).toContain("请刷新或撤销确认，勿重复操作");
    expect(html).toContain("IMG_1.jpg：结果未知：操作明细与图片列表均无法读取，请刷新或撤销确认");
  });

  it("renders in-app fullscreen with navigation and selection controls plus the setting hint", () => {
    const html = render({ fullscreen: true, spaceAdvance: false });
    expect(html).toContain('data-screening-fullscreen="true"');
    expect(html).toContain("全屏查看：IMG_2.jpg");
    expect(html).toContain("2 / 3");
    expect(html).toContain("已挑 2 张");
    expect(html).toContain("上一张");
    expect(html).toContain("下一张");
    expect(html).toContain("空格勾选（停留当前图）");
    expect(html).toContain("退出后保留勾选");
  });

  it("shows the auto-advance hint when the setting is on", () => {
    const html = render({ spaceAdvance: true });
    expect(html).toContain("空格入选并前进");
  });

  it("renders the assign dialog when opened", () => {
    // The dialog is rendered only for local state; the shared component is
    // covered in screeningUi.test.tsx. Verify the entry button is enabled.
    const html = render();
    expect(html).toMatch(/<button[^>]*title="将本轮已挑的图片指派到人物"/);
  });

  it("restores saved grid scrollTop only after post-fullscreen layout regains normal width and scroll range (SCREEN-01 R-05)", () => {
    // While still fullscreen (scrollHeight <= clientHeight), wait instead of clamping to 0.
    expect(resolveRestoredScrollTop(520, 650, 1280, false, 1400, 550)).toBeNull();
    // At 125%/150% scale, fullscreen can still have maxScroll >= 520; wait until width shrinks back.
    expect(resolveRestoredScrollTop(520, 2000, 900, false, 950, 550)).toBeNull();
    // Once window exits fullscreen and returns to normal width + scroll range, restore exact pixel offset.
    expect(resolveRestoredScrollTop(520, 2400, 461, false, 550, 550)).toBe(520);
    // Timeout fallback clamps cleanly if content shrank slightly (e.g. item removed).
    expect(resolveRestoredScrollTop(520, 800, 461, true, 550, 550)).toBe(339);
    // Zero or null saved offset needs no restore.
    expect(resolveRestoredScrollTop(0, 2400, 461, false)).toBeNull();
    expect(resolveRestoredScrollTop(null, 2400, 461, true)).toBeNull();
  });

  it("renders stable footer count structure across 0, 1, 10, 100 picked items (SCREEN-01 R-03)", () => {
    const many = Array.from({ length: 100 }, (_, i) => asset(i + 1));
    for (const n of [0, 1, 10, 100]) {
      const html = render({
        assets: many,
        total: 100,
        pickedIds: many.slice(0, n).map((a) => a.id),
      });
      expect(html).toContain(`已挑 ${n} 张`);
      expect(html).toContain('class="screen-footer-count"');
    }
  });

  it("renders the unconfirmed pick-draft guard dialog with stay, save-resume, and discard actions (D1 / V3-01 / V3-07)", () => {
    const html = renderToStaticMarkup(
      <ScreeningDraftGuardDialog
        character="dana"
        pickedCount={8}
        actionLabel="切换到「bob」"
        onStay={() => {}}
        onSaveAndContinue={() => {}}
        onDiscardAndContinue={() => {}}
      />,
    );
    expect(html).toContain('data-testid="screening-draft-guard"');
    expect(html).toContain("本轮挑选草稿尚未确认");
    expect(html).toContain("8");
    expect(html).toContain("留在此处继续");
    expect(html).toContain("暂存断点并切换到「bob」");
    expect(html).toContain("放弃本轮并切换到「bob」");
    expect(html).toContain("不会移动或删除任何原图");

    const savingHtml = renderToStaticMarkup(
      <ScreeningDraftGuardDialog
        character="dana"
        pickedCount={8}
        actionLabel="退出人物筛图"
        saving
        onStay={() => {}}
        onSaveAndContinue={() => {}}
        onDiscardAndContinue={() => {}}
      />,
    );
    expect(savingHtml).toContain("正在暂存…");
  });

  it("renders TaskBlockedBanner when an incompatible background task is active (V3-03)", () => {
    holder.taskActive = "scan_library";
    const html = render();
    expect(html).toContain('data-testid="task-blocked-banner"');
    expect(html).toContain("正在执行");
    expect(html).toContain("扫描图库");
    holder.taskActive = null;
  });

  it("renders distinct kept and favorite badges on tiles and disables keep-review confirm at 0 items (V3-05 / V3-06)", () => {
    const html = render({
      assets: [
        asset(1, { kept: 1, favorite: 0 }),
        asset(2, { kept: 1, favorite: 1 }),
        asset(3, { kept: 0, favorite: 0 }),
      ],
    });
    expect(html).toContain('data-testid="tile-kept-badge"');
    expect(html).toContain('data-testid="tile-fav-badge"');

    const emptyReview = renderToStaticMarkup(
      <ScreeningKeepReviewDialog
        ids={[]}
        assets={[asset(1)]}
        busy={false}
        error={null}
        rejected={[]}
        onRemoveId={() => {}}
        onRemoveRejected={() => {}}
        onCancel={() => {}}
        onConfirm={() => {}}
      />,
    );
    expect(emptyReview).toContain('data-testid="screening-keep-review"');
    expect(emptyReview).toContain("待确认 0 张");
    expect(emptyReview).toMatch(/data-testid="keep-review-confirm-btn"[^>]*disabled=""/);

    const errReview = renderToStaticMarkup(
      <ScreeningKeepReviewDialog
        ids={[1, 2]}
        assets={[asset(1), asset(2)]}
        busy={false}
        error="写入冲突，请重试"
        rejected={[{ asset_id: 2, reason: "content_changed", message: "原文件内容已变化" }]}
        onRemoveId={() => {}}
        onRemoveRejected={() => {}}
        onCancel={() => {}}
        onConfirm={() => {}}
      />,
    );
    expect(errReview).toContain("重试确认（2 张）");
    expect(errReview).toContain("一键移出问题项");
    // V3-08: primary CTA buttons pair --accent-solid with --accent-fg via unlayered .v3-accent-btn.
    expect(errReview).toContain("v3-accent-btn");
  });

  it("renders V3-09 right picked review rail (empty & active review banner) and V3-10 splitters/toggles/progress slider", () => {
    const emptyHtml = render({
      assets: [asset(1), asset(2)],
      total: 2,
      pickedIds: [],
    });
    expect(emptyHtml).toContain('data-testid="screening-toggle-left"');
    expect(emptyHtml).toContain('data-testid="screening-toggle-right"');
    expect(emptyHtml).toContain('data-testid="screening-left-splitter"');
    expect(emptyHtml).toContain('data-testid="screening-right-splitter"');
    expect(emptyHtml).toContain('data-testid="screening-progress-slider"');
    expect(emptyHtml).toContain('data-testid="screening-picked-rail"');
    expect(emptyHtml).toContain('data-testid="screening-picked-empty"');

    const many = Array.from({ length: 85 }, (_, i) => asset(i + 1));
    const reviewHtml = render({
      assets: many,
      total: 155,
      currentId: 80,
      pickedIds: [2, 5],
      reviewSession: {
        originAssetId: 80,
        originIndex: 79,
        originScrollTop: 1800,
        activeId: 2,
      },
    });
    expect(reviewHtml).toContain('data-testid="screening-review-badge"');
    expect(reviewHtml).toContain("复看入选 1/2");
    expect(reviewHtml).toContain('data-testid="screening-review-exit"');
    expect(reviewHtml).toContain("返回第 80 张 (Esc)");
    expect(reviewHtml).toContain('data-testid="picked-rail-item"');
    expect(reviewHtml).toContain('data-testid="picked-rail-remove"');
  });

  it("renders V3-12 dual compare and V3-13 quad compare with empty slots when fewer than 4 images", () => {
    const dualHtml = render({
      assets: [asset(1, { kept: 1, favorite: 1 }), asset(2), asset(3)],
      total: 3,
      currentId: 1,
      compareMode: "dual",
      comparePinnedId: 1,
      compareCandidateId: 2,
      compareSyncZoom: true,
    });
    expect(dualHtml).toContain('data-testid="screening-mode-group"');
    expect(dualHtml).toContain('data-testid="compare-dual-stage"');
    expect(dualHtml).toContain('data-testid="compare-slot-pinned"');
    expect(dualHtml).toContain('data-testid="compare-slot-candidate"');
    expect(dualHtml).toContain('data-testid="compare-sync-toggle"');
    expect(dualHtml).toContain('data-testid="compare-replace-btn"');

    const quad2Html = render({
      assets: [asset(1), asset(2)],
      total: 2,
      currentId: 1,
      compareMode: "quad",
      comparePinnedId: 1,
      compareQuadStart: 0,
    });
    expect(quad2Html).toContain('data-testid="compare-quad-stage"');
    expect(quad2Html.match(/data-testid="compare-quad-slot"/g)?.length).toBe(4);
    expect(quad2Html.match(/data-testid="compare-quad-empty"/g)?.length).toBe(2);
  });
});
