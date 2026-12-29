import { beforeEach, describe, expect, it, vi } from "vitest";
import type { AssetDto } from "@/lib/ipc";

const api = vi.hoisted(() => ({
  listScreeningAssets: vi.fn(),
  trashScreeningAssets: vi.fn(),
  screeningTrashItems: vi.fn(),
  restoreScreeningTrash: vi.fn(),
  assignScreeningAssets: vi.fn(),
  favoriteScreeningAssets: vi.fn(),
  confirmScreeningKeeps: vi.fn(),
  revokeScreeningKeeps: vi.fn(),
  saveScreeningDraft: vi.fn(),
  loadScreeningDraft: vi.fn(),
  clearScreeningDraft: vi.fn(),
  revealScreeningAsset: vi.fn(),
  revealScreeningPath: vi.fn(),
  createScreeningCharacter: vi.fn(),
  readSpaceAdvance: vi.fn(),
  writeSpaceAdvance: vi.fn(),
}));
vi.mock("./screeningIpc", () => api);

import { SCREEN_PAGE_SIZE, useScreeningStore } from "./screeningStore";
import {
  clampScreeningPaneWidths,
  classifyWorkbenchKey,
  DEFAULT_LEFT_RAIL_WIDTH,
  DEFAULT_RIGHT_RAIL_WIDTH,
  isShortcutOwnedByControl,
  MIN_CENTER_STAGE_WIDTH,
  readScreeningLayout,
  resolveDualCandidate,
  resolveIsolatedDeleteScope,
  resolveQuadSlots,
  shouldDeferCtrlZToWorkbench,
  writeScreeningLayout,
} from "./screeningLogic";

function asset(id: number, over: Partial<AssetDto> = {}): AssetDto {
  return {
    id,
    rel_path: `dana/${id}.jpg`,
    path: `C:/lib/dana/${id}.jpg`,
    folder: "dana",
    filename: `${id}.jpg`,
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

function page(items: AssetDto[], total = items.length) {
  return { items, total };
}

function opItem(
  assetId: number,
  result: string,
  error: string | null = null,
  seq = assetId,
) {
  return {
    seq,
    asset_id: assetId,
    before_path: `C:/lib/dana/${assetId}.jpg`,
    after_path: `C:/lib/_aim_public_trash/op/${assetId}.jpg`,
    before_filename: `${assetId}.jpg`,
    after_filename: `op_${assetId}.jpg`,
    content_hash: `h${assetId}`,
    result,
    error,
    actual_path: null,
  };
}

const store = () => useScreeningStore.getState();

async function openWith(assets: AssetDto[], total = assets.length) {
  api.listScreeningAssets.mockResolvedValueOnce(page(assets, total));
  await store().open("dana");
}

beforeEach(() => {
  vi.clearAllMocks();
  store().close();
  api.readSpaceAdvance.mockResolvedValue(true);
  api.listScreeningAssets.mockResolvedValue(page([], 0));
});

describe("screening selection (docs/13 §1 & §6)", () => {
  it("runs the 2,5 → click 10 → shift 15 → ctrl 12 scenario with 8 then 7 selected", async () => {
    const assets = Array.from({ length: 20 }, (_, i) => asset(i + 1));
    await openWith(assets);
    expect(store().currentId).toBe(1); // right preview defaults to the first image

    store().toggleCheckbox(2);
    store().toggleCheckbox(5);
    expect(store().selectedIds).toEqual([2, 5]);
    expect(store().currentId).toBe(1); // checkbox stays on current image

    store().clickThumb(10);
    expect(store().currentId).toBe(10);
    expect(store().anchorId).toBe(10);
    expect(store().selectedIds).toEqual([2, 5]); // plain click keeps selection

    store().clickThumb(15, { shift: true });
    expect(store().currentId).toBe(15);
    expect(store().selectedIds).toEqual([2, 5, 10, 11, 12, 13, 14, 15]);
    expect(store().selectedIds).toHaveLength(8);

    store().clickThumb(12, { ctrl: true });
    expect(store().selectedIds).toHaveLength(7);
    expect(store().selectedIds).not.toContain(12);
    expect(store().currentId).toBe(12);
  });

  it("shift-click appends a range without duplicating overlaps or dropping outside selection", async () => {
    await openWith(Array.from({ length: 12 }, (_, i) => asset(i + 1)));
    store().toggleCheckbox(2);
    store().toggleCheckbox(5);
    store().clickThumb(10);
    store().clickThumb(3, { shift: true });
    const sel = store().selectedIds;
    expect(new Set(sel).size).toBe(sel.length);
    expect(sel).toEqual([2, 5, 3, 4, 6, 7, 8, 9, 10]);
    expect(sel).toContain(5); // overlap counted once, kept
    expect(sel).not.toContain(1); // outside range untouched
    expect(store().anchorId).toBe(10); // anchor stays the shift start
  });

  it("ctrl-click toggles one item without changing the others and updates anchor", async () => {
    await openWith([asset(1), asset(2), asset(3)]);
    store().clickThumb(1, { ctrl: true });
    store().clickThumb(3, { ctrl: true });
    expect(store().selectedIds).toEqual([1, 3]);
    store().clickThumb(1, { ctrl: true });
    expect(store().selectedIds).toEqual([3]);
    expect(store().currentId).toBe(1);
    expect(store().anchorId).toBe(1);
  });

  it("keeps previewing with zero, one, or many selected", async () => {
    await openWith([asset(1), asset(2), asset(3)]);
    expect(store().selectedIds).toEqual([]);
    expect(store().currentId).toBe(1);
    store().clickThumb(2);
    expect(store().currentId).toBe(2);
    store().toggleCheckbox(1);
    store().toggleCheckbox(2);
    store().toggleCheckbox(3);
    expect(store().selectedIds).toEqual([1, 2, 3]);
    expect(store().currentId).toBe(2); // checkbox never moves the preview
    store().clickThumb(3);
    expect(store().currentId).toBe(3);
    expect(store().selectedIds).toEqual([1, 2, 3]);
  });

  it("arrow navigation moves preview without changing selection or anchor", async () => {
    await openWith([asset(1), asset(2), asset(3)]);
    store().clickThumb(2);
    store().toggleCheckbox(3);
    await store().step(1);
    expect(store().currentId).toBe(3);
    expect(store().selectedIds).toEqual([3]);
    expect(store().anchorId).toBe(2);
    await store().step(1); // bounded at last
    expect(store().currentId).toBe(3);
    await store().step(-1);
    expect(store().currentId).toBe(2);
    await store().step(-1);
    await store().step(-1); // bounded at first
    expect(store().currentId).toBe(1);
    expect(store().selectedIds).toEqual([3]);
  });

  it("space toggles current then advances when the setting is on (default)", async () => {
    await openWith([asset(1), asset(2), asset(3)]);
    expect(store().spaceAdvance).toBe(true);
    store().clickThumb(2);
    await store().toggleCurrent();
    expect(store().selectedIds).toEqual([2]);
    expect(store().currentId).toBe(3);
    await store().toggleCurrent();
    expect(store().selectedIds).toEqual([2, 3]);
    expect(store().currentId).toBe(3); // last image: stays bounded
    store().clickThumb(3);
    await store().toggleCurrent(); // uncheck also advances when possible
    expect(store().selectedIds).toEqual([2]);
    expect(store().currentId).toBe(3);
  });

  it("space stays on the current image when 空格勾选后自动前进 is off", async () => {
    api.readSpaceAdvance.mockResolvedValue(false);
    await openWith([asset(1), asset(2), asset(3)]);
    expect(store().spaceAdvance).toBe(false);
    store().clickThumb(2);
    await store().toggleCurrent();
    expect(store().selectedIds).toEqual([2]);
    expect(store().currentId).toBe(2);
    await store().toggleCurrent();
    expect(store().selectedIds).toEqual([]);
    expect(store().currentId).toBe(2);
  });

  it("fullscreen open/close keeps selection and current intact", async () => {
    await openWith([asset(1), asset(2)]);
    store().clickThumb(2);
    store().toggleCheckbox(2);
    store().toggleFullscreen(true);
    expect(store().fullscreen).toBe(true);
    await store().step(-1);
    await store().toggleCurrent();
    expect(store().selectedIds).toEqual([2, 1]);
    store().toggleFullscreen(false);
    expect(store().fullscreen).toBe(false);
    expect(store().selectedIds).toEqual([2, 1]);
    expect(store().currentId).toBe(2); // space toggled 1 then advanced to 2
  });
});

describe("screening pagination and scope changes", () => {
  it("loads pages on demand, de-duplicates, keeps selection, and advances across page boundaries", async () => {
    const first = Array.from({ length: 3 }, (_, i) => asset(i + 1));
    const second = [asset(3), asset(4), asset(5)];
    api.listScreeningAssets
      .mockResolvedValueOnce(page(first, 5))
      .mockResolvedValueOnce(page(second, 5));
    await store().open("dana");
    expect(store().assets.map((a) => a.id)).toEqual([1, 2, 3]);
    expect(store().total).toBe(5);

    store().toggleCheckbox(1);
    store().clickThumb(3);
    await store().step(1);
    expect(api.listScreeningAssets).toHaveBeenLastCalledWith({
      folder: "dana",
      favorite: null,
      minRating: null,
      limit: SCREEN_PAGE_SIZE,
      offset: 3,
    });
    expect(store().assets.map((a) => a.id)).toEqual([1, 2, 3, 4, 5]);
    expect(store().currentId).toBe(4);
    expect(store().selectedIds).toEqual([1]);

    store().clickThumb(5);
    store().clickThumb(1, { shift: true });
    expect(store().selectedIds).toEqual([1, 2, 3, 4, 5]);
  });

  it("switching filter scope clears selection/anchor and reloads from the first image", async () => {
    await openWith([asset(1), asset(2)]);
    store().toggleCheckbox(1);
    store().clickThumb(2);
    api.listScreeningAssets.mockResolvedValueOnce(
      page([asset(9, { favorite: 1 }), asset(10, { favorite: 1 })]),
    );
    await store().setScope("favorite");
    expect(api.listScreeningAssets).toHaveBeenLastCalledWith({
      folder: "dana",
      favorite: true,
      minRating: null,
      limit: SCREEN_PAGE_SIZE,
      offset: 0,
    });
    expect(store().scope).toBe("favorite");
    expect(store().selectedIds).toEqual([]);
    expect(store().anchorId).toBeNull();
    expect(store().currentId).toBe(9);

    api.listScreeningAssets.mockResolvedValueOnce(page([asset(3, { rating: 4 })]));
    await store().setScope("rating4");
    expect(api.listScreeningAssets).toHaveBeenLastCalledWith({
      folder: "dana",
      favorite: null,
      minRating: 4,
      limit: SCREEN_PAGE_SIZE,
      offset: 0,
    });
    expect(store().currentId).toBe(3);
  });

  it("opening another character clears the previous selection", async () => {
    await openWith([asset(1), asset(2)]);
    store().clickThumb(1, { ctrl: true });
    api.listScreeningAssets.mockResolvedValueOnce(page([asset(21), asset(22)]));
    await store().open("bob");
    expect(store().character).toBe("bob");
    expect(store().selectedIds).toEqual([]);
    expect(store().anchorId).toBeNull();
    expect(store().currentId).toBe(21);
    expect(api.listScreeningAssets).toHaveBeenLastCalledWith(
      expect.objectContaining({ folder: "bob", offset: 0 }),
    );
  });

  it("discards stale page responses after a scope switch", async () => {
    let resolveSlow: (v: { items: AssetDto[]; total: number }) => void = () => {};
    const slow = new Promise<{ items: AssetDto[]; total: number }>((resolve) => {
      resolveSlow = resolve;
    });
    api.listScreeningAssets
      .mockResolvedValueOnce(page([asset(1)], 10)) // open
      .mockReturnValueOnce(slow) // setScope("favorite") — slow
      .mockResolvedValueOnce(page([asset(7, { rating: 4 })], 1)); // setScope("rating4")
    await store().open("dana");
    const slowScope = store().setScope("favorite");
    await store().setScope("rating4");
    expect(store().scope).toBe("rating4");
    expect(store().assets.map((a) => a.id)).toEqual([7]);
    resolveSlow(page([asset(1, { favorite: 1 })], 1));
    await slowScope;
    expect(store().scope).toBe("rating4");
    expect(store().assets.map((a) => a.id)).toEqual([7]);
  });

  it("loadMore reports errors without dropping loaded assets", async () => {
    await openWith([asset(1), asset(2)], 4);
    api.listScreeningAssets.mockRejectedValueOnce(new Error("分页读取失败"));
    await store().loadMore();
    expect(store().error).toBe("分页读取失败");
    expect(store().assets.map((a) => a.id)).toEqual([1, 2]);
    expect(store().loadingMore).toBe(false);
  });
});

describe("screening delete scope and confirmation (docs/13 §2)", () => {
  it("right-clicking an unselected image targets only that image and keeps the 8 checked", async () => {
    const assets = Array.from({ length: 12 }, (_, i) => asset(i + 1));
    await openWith(assets);
    for (const id of [1, 2, 3, 4, 5, 6, 7, 8]) store().toggleCheckbox(id);
    store().clickThumb(9); // current is 9, unselected
    expect(store().selectedIds).toEqual([1, 2, 3, 4, 5, 6, 7, 8]);

    store().requestDeleteFromContext(9);
    expect(store().pendingDelete).toEqual({ ids: [9], scope: "single" });
    expect(store().selectedIds).toEqual([1, 2, 3, 4, 5, 6, 7, 8]);

    store().cancelDelete();
    expect(store().pendingDelete).toBeNull();
    expect(api.trashScreeningAssets).not.toHaveBeenCalled();
    expect(store().selectedIds).toEqual([1, 2, 3, 4, 5, 6, 7, 8]);

    store().requestDeleteFromContext(9);
    api.trashScreeningAssets.mockResolvedValueOnce("op-single");
    api.screeningTrashItems.mockResolvedValueOnce([opItem(9, "done")]);
    await store().confirmDelete();
    expect(api.trashScreeningAssets).toHaveBeenCalledWith([9]);
    expect(store().selectedIds).toEqual([1, 2, 3, 4, 5, 6, 7, 8]);
    expect(store().assets.map((a) => a.id)).not.toContain(9);
    expect(store().currentId).toBe(10); // moved current → next image
    expect(store().outcome).toMatchObject({
      kind: "trash",
      tone: "success",
      message: "已将 1 张移入回收站",
      opId: "op-single",
    });

    // Then Delete / bottom button targets the original 8 checked images.
    store().requestDeleteSelected();
    expect(store().pendingDelete).toEqual({
      ids: [1, 2, 3, 4, 5, 6, 7, 8],
      scope: "selected",
    });
    api.trashScreeningAssets.mockResolvedValueOnce("op-eight");
    api.screeningTrashItems.mockResolvedValueOnce(
      [1, 2, 3, 4, 5, 6, 7, 8].map((id) => opItem(id, "done")),
    );
    await store().confirmDelete();
    expect(api.trashScreeningAssets).toHaveBeenLastCalledWith([1, 2, 3, 4, 5, 6, 7, 8]);
    expect(store().selectedIds).toEqual([]);
    expect(store().outcome?.message).toBe("已将 8 张移入回收站");
  });

  it("right-clicking a selected image targets the whole selection", async () => {
    await openWith([asset(1), asset(2), asset(3), asset(4)]);
    store().toggleCheckbox(1);
    store().toggleCheckbox(2);
    store().toggleCheckbox(4);
    store().requestDeleteFromContext(2);
    expect(store().pendingDelete).toEqual({ ids: [1, 2, 4], scope: "selected" });
  });

  it("does nothing when Delete is pressed with no selection", async () => {
    await openWith([asset(1), asset(2)]);
    store().requestDeleteSelected();
    expect(store().pendingDelete).toBeNull();
    await store().confirmDelete();
    expect(api.trashScreeningAssets).not.toHaveBeenCalled();
  });

  it("freezes delete targets at request time (later selection changes are not moved)", async () => {
    await openWith([asset(1), asset(2), asset(3), asset(4)]);
    store().toggleCheckbox(1);
    store().toggleCheckbox(2);
    store().requestDeleteSelected();
    store().toggleCheckbox(3); // changed after the confirm dialog opened
    api.trashScreeningAssets.mockResolvedValueOnce("op-freeze");
    api.screeningTrashItems.mockResolvedValueOnce([
      opItem(1, "done"),
      opItem(2, "done"),
    ]);
    await store().confirmDelete();
    expect(api.trashScreeningAssets).toHaveBeenCalledWith([1, 2]);
    expect(store().assets.map((a) => a.id)).toEqual([3, 4]);
    expect(store().selectedIds).toEqual([3]);
  });

  it("advances to the first item of the next page when the last loaded current image is moved", async () => {
    await openWith([asset(1), asset(2)], 4);
    store().clickThumb(2); // current = last loaded item of page 1
    store().requestDeleteFromContext(2);
    api.trashScreeningAssets.mockResolvedValueOnce("op-page");
    api.screeningTrashItems.mockResolvedValueOnce([opItem(2, "done")]);
    api.listScreeningAssets.mockResolvedValueOnce(page([asset(3), asset(4)], 3));
    await store().confirmDelete();
    await new Promise((r) => setTimeout(r, 0));
    expect(store().assets.map((a) => a.id)).toEqual([1, 3, 4]);
    expect(store().currentId).toBe(3); // next image lives on the following page
  });

  it("partial trash failure keeps failed items selected and explains reasons", async () => {
    await openWith([asset(1), asset(2), asset(3), asset(4)]);
    for (const id of [1, 2, 3]) store().toggleCheckbox(id);
    store().clickThumb(2); // current is a selected item that will fail
    store().requestDeleteSelected();
    api.trashScreeningAssets.mockResolvedValueOnce("op-partial");
    api.screeningTrashItems.mockResolvedValueOnce([
      opItem(1, "done"),
      opItem(2, "failed", "文件被占用"),
      opItem(3, "conflict", null),
    ]);
    await store().confirmDelete();
    expect(store().pendingDelete).toBeNull();
    expect(store().busy).toBeNull();
    expect(store().assets.map((a) => a.id)).toEqual([2, 3, 4]);
    expect(store().selectedIds).toEqual([2, 3]);
    expect(store().currentId).toBe(2); // failed current image stays current
    const outcome = store().outcome;
    expect(outcome?.tone).toBe("partial");
    expect(outcome?.message).toBe(
      "已移入回收站 1 张，2 张未移动并保留勾选",
    );
    expect(outcome?.issues).toEqual([
      { id: 2, reason: "文件被占用" },
      { id: 3, reason: "目标位置存在冲突" },
    ]);
  });

  it("shows the next image when the current image was moved away", async () => {
    await openWith([asset(1), asset(2), asset(3), asset(4)]);
    store().clickThumb(2);
    store().requestDeleteFromContext(2); // single delete of the current image
    api.trashScreeningAssets.mockResolvedValueOnce("op-cur");
    api.screeningTrashItems.mockResolvedValueOnce([opItem(2, "done")]);
    await store().confirmDelete();
    expect(store().currentId).toBe(3);
    expect(store().selectedIds).toEqual([]);
  });

  it("reports a total trash failure, keeps selection, and closes the dialog", async () => {
    await openWith([asset(1), asset(2), asset(3)]);
    store().toggleCheckbox(1);
    store().toggleCheckbox(2);
    store().requestDeleteSelected();
    api.trashScreeningAssets.mockRejectedValueOnce(new Error("文件被占用"));
    await store().confirmDelete();
    expect(store().pendingDelete).toBeNull();
    expect(store().busy).toBeNull();
    expect(store().selectedIds).toEqual([1, 2]);
    expect(store().assets).toHaveLength(3);
    expect(store().outcome?.tone).toBe("error");
    expect(store().outcome?.message).toBe("移入回收站失败：文件被占用");
    expect(store().outcome?.issues).toEqual([
      { id: 1, reason: "文件被占用" },
      { id: 2, reason: "文件被占用" },
    ]);
  });

  it("keeps the original selection when a right-click single delete fails", async () => {
    await openWith([asset(1), asset(2), asset(3)]);
    store().toggleCheckbox(1);
    store().toggleCheckbox(2);
    store().requestDeleteFromContext(3);
    api.trashScreeningAssets.mockResolvedValueOnce("op-one-fail");
    api.screeningTrashItems.mockResolvedValueOnce([
      opItem(3, "failed", "文件被占用"),
    ]);
    await store().confirmDelete();
    expect(store().selectedIds).toEqual([1, 2]);
    expect(store().assets.map((a) => a.id)).toEqual([1, 2, 3]);
    expect(store().outcome?.tone).toBe("error");
    expect(store().outcome?.message).toBe(
      "1 张未能移入回收站，已保留原来的勾选",
    );
    expect(store().outcome?.issues).toEqual([{ id: 3, reason: "文件被占用" }]);
  });

  it("journal failure + re-list treats missing items as unknown, not moved (only present items are known failures)", async () => {
    await openWith([asset(1), asset(2), asset(3)]);
    store().toggleCheckbox(1);
    store().toggleCheckbox(2);
    store().requestDeleteSelected();
    api.trashScreeningAssets.mockResolvedValueOnce("op-fallback");
    api.screeningTrashItems.mockRejectedValueOnce(new Error("journal busy"));
    api.listScreeningAssets.mockResolvedValueOnce(page([asset(2), asset(3)], 2));
    await store().confirmDelete();
    // Absence from the list does not prove the file moved: keep it selected
    // and visible, report its outcome as unknown, and keep the op id for undo.
    expect(store().assets.map((a) => a.id)).toEqual([1, 2, 3]);
    expect(store().total).toBe(3);
    expect(store().selectedIds).toEqual([1, 2]);
    expect(store().outcome).toMatchObject({
      kind: "trash",
      tone: "error",
      opId: "op-fallback",
      message:
        "已提交移入回收站请求，但 1 张结果未知，已保留勾选；请刷新或撤销确认，勿重复操作",
    });
    expect(store().outcome?.issues).toEqual([
      {
        id: 1,
        reason:
          "结果未知：操作明细不可用，当前列表也未找到该图片，请刷新或撤销确认",
      },
      { id: 2, reason: "仍在原处（未移动）" },
    ]);
  });

  it("journal failure + list failure reports every target as unknown, preserving selection and busy cleanup", async () => {
    await openWith([asset(1), asset(2), asset(3)]);
    store().toggleCheckbox(1);
    store().toggleCheckbox(3);
    store().clickThumb(3);
    store().requestDeleteSelected();
    api.trashScreeningAssets.mockResolvedValueOnce("op-unknown");
    api.screeningTrashItems.mockRejectedValueOnce(new Error("journal busy"));
    api.listScreeningAssets.mockRejectedValueOnce(new Error("list busy"));
    await store().confirmDelete();
    expect(store().assets.map((a) => a.id)).toEqual([1, 2, 3]);
    expect(store().total).toBe(3);
    expect(store().selectedIds).toEqual([1, 3]);
    expect(store().currentId).toBe(3);
    expect(store().busy).toBeNull();
    expect(store().pendingDelete).toBeNull();
    expect(store().outcome).toMatchObject({
      kind: "trash",
      tone: "error",
      opId: "op-unknown",
      message:
        "已提交移入回收站请求，但 2 张结果未知，已保留勾选；请刷新或撤销确认，勿重复操作",
    });
    expect(
      store().outcome?.issues.every(
        (it) =>
          it.reason ===
          "结果未知：操作明细与图片列表均无法读取，请刷新或撤销确认",
      ),
    ).toBe(true);
    // Nothing was re-executed after the ambiguous outcome.
    expect(api.trashScreeningAssets).toHaveBeenCalledTimes(1);
  });

  it("stale trash completion does not overwrite a newer person's busy / pendingDelete", async () => {
    await openWith([asset(1), asset(2)]);
    store().toggleCheckbox(1);
    store().requestDeleteSelected();
    let resolveTrash: (v: string) => void = () => {};
    api.trashScreeningAssets.mockReturnValueOnce(
      new Promise<string>((resolve) => {
        resolveTrash = resolve;
      }),
    );
    const pending = store().confirmDelete();
    expect(store().busy).toBe("trash");

    // User switches to another person while the old delete is still running.
    api.listScreeningAssets.mockResolvedValueOnce(page([asset(10), asset(11)]));
    await store().open("bob");
    store().toggleCheckbox(10);
    store().requestDeleteFromContext(11);
    useScreeningStore.setState({ busy: "assign" });

    resolveTrash("op-old");
    await pending;
    expect(api.screeningTrashItems).not.toHaveBeenCalled();
    expect(store()).toMatchObject({
      character: "bob",
      busy: "assign",
      pendingDelete: { ids: [11], scope: "single" },
      selectedIds: [10],
      assets: [expect.objectContaining({ id: 10 }), expect.objectContaining({ id: 11 })],
      outcome: null,
    });
  });

  it("stale journal lookup does not overwrite a newer person's busy / pendingDelete", async () => {
    await openWith([asset(1), asset(2)]);
    store().toggleCheckbox(1);
    store().requestDeleteSelected();
    api.trashScreeningAssets.mockResolvedValueOnce("op-old");
    let resolveItems: (v: ReturnType<typeof opItem>[]) => void = () => {};
    api.screeningTrashItems.mockReturnValueOnce(
      new Promise<ReturnType<typeof opItem>[]>((resolve) => {
        resolveItems = resolve;
      }),
    );
    const pending = store().confirmDelete();
    await Promise.resolve();
    await Promise.resolve();

    api.listScreeningAssets.mockResolvedValueOnce(page([asset(20)]));
    await store().open("bob");
    store().toggleCheckbox(20);
    store().requestDeleteSelected();
    useScreeningStore.setState({ busy: "favorite" });

    resolveItems([opItem(1, "done")]);
    await pending;
    expect(store()).toMatchObject({
      character: "bob",
      busy: "favorite",
      pendingDelete: { ids: [20], scope: "selected" },
      selectedIds: [20],
      assets: [expect.objectContaining({ id: 20 })],
      outcome: null,
    });
  });

  it("stale favorite / assign completions leave a newer person's state untouched", async () => {
    await openWith([asset(1), asset(2)]);
    store().toggleCheckbox(1);
    let resolveFav: () => void = () => {};
    api.favoriteScreeningAssets.mockReturnValueOnce(
      new Promise<void>((resolve) => {
        resolveFav = resolve;
      }),
    );
    const fav = store().favoriteSelected();
    expect(store().busy).toBe("favorite");

    api.listScreeningAssets.mockResolvedValueOnce(page([asset(30), asset(31)]));
    await store().open("bob");
    store().toggleCheckbox(30);
    api.assignScreeningAssets.mockReturnValueOnce(new Promise(() => {}));
    const assign = store().assignSelected("carol");
    expect(store().busy).toBe("assign");

    resolveFav();
    await fav;
    expect(store()).toMatchObject({
      character: "bob",
      busy: "assign",
      selectedIds: [30],
      outcome: null,
      assets: [expect.objectContaining({ id: 30 }), expect.objectContaining({ id: 31 })],
    });
    void assign;
  });
});

describe("screening favorite / assign / reveal / undo", () => {
  it("favorite marks every selected asset and keeps the selection", async () => {
    await openWith([asset(1), asset(2), asset(3)]);
    store().toggleCheckbox(1);
    store().toggleCheckbox(3);
    api.favoriteScreeningAssets.mockResolvedValueOnce(undefined);
    await store().favoriteSelected();
    expect(api.favoriteScreeningAssets).toHaveBeenCalledWith([1, 3]);
    expect(store().selectedIds).toEqual([1, 3]);
    expect(store().assets.filter((a) => a.favorite === 1).map((a) => a.id)).toEqual([
      1, 3,
    ]);
    expect(store().outcome).toMatchObject({
      kind: "favorite",
      tone: "success",
      message: "已收藏 2 张",
    });
  });

  it("favorite skips IPC when every selected asset is already favorited", async () => {
    await openWith([asset(1, { favorite: 1 })]);
    store().toggleCheckbox(1);
    await store().favoriteSelected();
    expect(api.favoriteScreeningAssets).not.toHaveBeenCalled();
    expect(store().outcome?.message).toBe("所选图片均已收藏");
  });

  it("favorite failure keeps selection and surfaces the error", async () => {
    await openWith([asset(1), asset(2)]);
    store().toggleCheckbox(1);
    store().toggleCheckbox(2);
    api.favoriteScreeningAssets.mockRejectedValueOnce(new Error("只读数据库"));
    await store().favoriteSelected();
    expect(store().selectedIds).toEqual([1, 2]);
    expect(store().assets.every((a) => a.favorite === 0)).toBe(true);
    expect(store().outcome?.tone).toBe("error");
    expect(store().outcome?.message).toBe("收藏失败：只读数据库");
  });

  it("assign reports partial failure, keeps unmoved items selected, and moves current to next", async () => {
    await openWith([asset(1), asset(2), asset(3), asset(4)]);
    for (const id of [1, 2, 3]) store().toggleCheckbox(id);
    store().clickThumb(1);
    api.assignScreeningAssets.mockResolvedValueOnce({
      op_id: "op-assign",
      moved: 1,
      skipped: ["3.jpg"],
      failed: ["目标文件被占用"],
      moved_ids: [1],
      skipped_ids: [3],
      failed_ids: [2],
    });
    await store().assignSelected(" bob ");
    expect(api.assignScreeningAssets).toHaveBeenCalledWith([1, 2, 3], "bob");
    expect(store().assets.map((a) => a.id)).toEqual([2, 3, 4]);
    expect(store().selectedIds).toEqual([2, 3]);
    expect(store().currentId).toBe(2);
    expect(store().outcome).toMatchObject({
      kind: "assign",
      tone: "partial",
      message: "已指派 1 张到「bob」，2 项未移动并保留勾选",
    });
    expect(store().outcome?.issues).toEqual([
      { id: 2, reason: "目标文件被占用" },
      { id: 3, reason: "已跳过：3.jpg" },
    ]);
  });

  it("assign success clears moved items from selection", async () => {
    await openWith([asset(1), asset(2), asset(3)]);
    store().toggleCheckbox(1);
    store().toggleCheckbox(2);
    api.assignScreeningAssets.mockResolvedValueOnce({
      op_id: "op-ok",
      moved: 2,
      skipped: [],
      failed: [],
      moved_ids: [1, 2],
      skipped_ids: [],
      failed_ids: [],
    });
    await store().assignSelected("bob");
    expect(store().assets.map((a) => a.id)).toEqual([3]);
    expect(store().selectedIds).toEqual([]);
    expect(store().outcome?.tone).toBe("success");
    expect(store().outcome?.message).toBe("已将 2 张指派到「bob」");
  });

  it("assign failure keeps everything selected and explains the error", async () => {
    await openWith([asset(1), asset(2)]);
    store().toggleCheckbox(1);
    store().toggleCheckbox(2);
    api.assignScreeningAssets.mockRejectedValueOnce(new Error("指派失败：没有图片被移动"));
    await store().assignSelected("bob");
    expect(store().assets).toHaveLength(2);
    expect(store().selectedIds).toEqual([1, 2]);
    expect(store().outcome?.tone).toBe("error");
    expect(store().outcome?.message).toContain("指派失败");
    expect(store().outcome?.issues).toHaveLength(2);
  });

  it("assign with a new character creates it first, then assigns the frozen confirmation-time ids", async () => {
    await openWith([asset(1), asset(2), asset(3)]);
    store().toggleCheckbox(1);
    store().toggleCheckbox(2);
    let resolveCreate: (v: string) => void = () => {};
    api.createScreeningCharacter.mockReturnValueOnce(
      new Promise<string>((resolve) => {
        resolveCreate = resolve;
      }),
    );
    api.assignScreeningAssets.mockResolvedValueOnce({
      op_id: "op-new",
      moved: 2,
      skipped: [],
      failed: [],
      moved_ids: [1, 2],
      skipped_ids: [],
      failed_ids: [],
    });
    const pending = store().assignSelected("carol", { createCharacter: true });
    expect(store().busy).toBe("assign");
    expect(api.createScreeningCharacter).toHaveBeenCalledWith("carol");
    expect(api.assignScreeningAssets).not.toHaveBeenCalled();

    // Re-selecting while the new person is being created must not change the
    // already-confirmed target list ([1, 2]).
    store().toggleCheckbox(1);
    store().toggleCheckbox(3);
    expect(store().selectedIds).toEqual([2, 3]);

    resolveCreate("carol");
    await pending;
    expect(api.assignScreeningAssets).toHaveBeenCalledWith([1, 2], "carol");
    expect(store().assets.map((a) => a.id)).toEqual([3]);
    expect(store().selectedIds).toEqual([3]);
    expect(store().outcome).toMatchObject({
      kind: "assign",
      tone: "success",
      message: "已将 2 张指派到「carol」",
    });
  });

  it("assign with a new character aborts when the person changes while creating", async () => {
    await openWith([asset(1), asset(2)]);
    store().toggleCheckbox(1);
    let resolveCreate: (v: string) => void = () => {};
    api.createScreeningCharacter.mockReturnValueOnce(
      new Promise<string>((resolve) => {
        resolveCreate = resolve;
      }),
    );
    const pending = store().assignSelected("carol", { createCharacter: true });
    api.listScreeningAssets.mockResolvedValueOnce(page([asset(10), asset(11)]));
    await store().open("bob");
    resolveCreate("carol");
    await pending;
    expect(api.assignScreeningAssets).not.toHaveBeenCalled();
    expect(store()).toMatchObject({
      character: "bob",
      busy: null,
      selectedIds: [],
      outcome: null,
    });
    expect(store().assets.map((a) => a.id)).toEqual([10, 11]);
  });

  it("assign with a new character aborts when the filter scope changes while creating", async () => {
    await openWith([asset(1), asset(2)]);
    store().toggleCheckbox(1);
    let resolveCreate: (v: string) => void = () => {};
    api.createScreeningCharacter.mockReturnValueOnce(
      new Promise<string>((resolve) => {
        resolveCreate = resolve;
      }),
    );
    const pending = store().assignSelected("carol", { createCharacter: true });
    api.listScreeningAssets.mockResolvedValueOnce(
      page([asset(5, { favorite: 1 })]),
    );
    await store().setScope("favorite");
    resolveCreate("carol");
    await pending;
    expect(api.assignScreeningAssets).not.toHaveBeenCalled();
    expect(store()).toMatchObject({
      scope: "favorite",
      busy: null,
      selectedIds: [],
      currentId: 5,
      outcome: null,
    });
  });

  it("assign reports new-character creation failure accurately and does not call ops_assign", async () => {
    await openWith([asset(1), asset(2)]);
    store().toggleCheckbox(1);
    api.createScreeningCharacter.mockRejectedValueOnce(new Error("名称不能包含路径分隔符"));
    await store().assignSelected("bad/name", { createCharacter: true });
    expect(api.assignScreeningAssets).not.toHaveBeenCalled();
    expect(store().selectedIds).toEqual([1]);
    expect(store().busy).toBeNull();
    expect(store().assets).toHaveLength(2);
    expect(store().outcome).toEqual({
      kind: "assign",
      tone: "error",
      message: "新建人物「bad/name」失败：名称不能包含路径分隔符",
      issues: [],
    });
  });

  it("assign proceeds when character creation reports that it already exists", async () => {
    await openWith([asset(1), asset(2)]);
    store().toggleCheckbox(1);
    api.createScreeningCharacter.mockRejectedValueOnce(new Error("该人物已存在"));
    api.assignScreeningAssets.mockResolvedValueOnce({
      op_id: "op-exists",
      moved: 1,
      skipped: [],
      failed: [],
      moved_ids: [1],
      skipped_ids: [],
      failed_ids: [],
    });
    await store().assignSelected("carol", { createCharacter: true });
    expect(api.assignScreeningAssets).toHaveBeenCalledWith([1], "carol");
    expect(store().outcome?.tone).toBe("success");
    expect(store().assets.map((a) => a.id)).toEqual([2]);
  });

  it("stale assign completion does not overwrite a newer person's busy / pendingDelete", async () => {
    await openWith([asset(1), asset(2)]);
    store().toggleCheckbox(1);
    let resolveAssign: (v: Record<string, unknown>) => void = () => {};
    api.assignScreeningAssets.mockReturnValueOnce(
      new Promise((resolve) => {
        resolveAssign = resolve;
      }),
    );
    const pending = store().assignSelected("bob");
    api.listScreeningAssets.mockResolvedValueOnce(page([asset(30)]));
    await store().open("bob2");
    store().requestDeleteFromContext(30);
    useScreeningStore.setState({ busy: "trash" });
    resolveAssign({
      op_id: "op-old",
      moved: 1,
      skipped: [],
      failed: [],
      moved_ids: [1],
      skipped_ids: [],
      failed_ids: [],
    });
    await pending;
    expect(store()).toMatchObject({
      character: "bob2",
      busy: "trash",
      pendingDelete: { ids: [30], scope: "single" },
      outcome: null,
    });
    expect(store().assets.map((a) => a.id)).toEqual([30]);
  });

  it("reveal uses asset id + hash, falls back to path, and surfaces errors", async () => {
    const a = asset(5);
    api.revealScreeningAsset.mockResolvedValueOnce(undefined);
    await store().reveal(a);
    expect(api.revealScreeningAsset).toHaveBeenCalledWith(5, "h5");
    expect(store().outcome).toBeNull();

    const noHash = asset(6, { content_hash: null });
    api.revealScreeningPath.mockResolvedValueOnce(undefined);
    await store().reveal(noHash);
    expect(api.revealScreeningPath).toHaveBeenCalledWith(noHash.path);

    api.revealScreeningAsset.mockRejectedValueOnce(new Error("原图文件不存在"));
    await store().reveal(a);
    expect(store().outcome).toMatchObject({
      kind: "reveal",
      tone: "error",
      message: "在资源管理器中定位失败：原图文件不存在",
    });
  });

  it("undoes a trash op and refreshes the list", async () => {
    await openWith([asset(1), asset(2), asset(3)]);
    store().requestDeleteFromContext(2);
    api.trashScreeningAssets.mockResolvedValueOnce("op-undo");
    api.screeningTrashItems.mockResolvedValueOnce([opItem(2, "done")]);
    await store().confirmDelete();
    expect(store().assets.map((a) => a.id)).toEqual([1, 3]);

    api.restoreScreeningTrash.mockResolvedValueOnce(1);
    api.listScreeningAssets.mockResolvedValueOnce(page([asset(1), asset(2), asset(3)], 3));
    await store().undoTrash("op-undo");
    expect(api.restoreScreeningTrash).toHaveBeenCalledWith("op-undo");
    expect(store().assets.map((a) => a.id)).toEqual([1, 2, 3]);
    expect(store().outcome).toMatchObject({
      kind: "undo",
      tone: "success",
      message: "已撤销移入，恢复 1 张",
    });
  });

  it("undo failure keeps the current list and reports the reason", async () => {
    await openWith([asset(1)]);
    api.restoreScreeningTrash.mockRejectedValueOnce(new Error("文件缺失"));
    await store().undoTrash("op-x");
    expect(store().assets.map((a) => a.id)).toEqual([1]);
    expect(store().outcome).toMatchObject({
      kind: "undo",
      tone: "error",
      message: "撤销失败：文件缺失",
    });
  });

  it("close resets every screening field", async () => {
    await openWith([asset(1), asset(2)]);
    store().toggleCheckbox(1);
    store().toggleFullscreen(true);
    store().close();
    expect(store()).toMatchObject({
      character: null,
      assets: [],
      total: 0,
      currentId: null,
      selectedIds: [],
      anchorId: null,
      fullscreen: false,
      pendingDelete: null,
      outcome: null,
      busy: null,
    });
  });

  it("supports selectAll and invertSelection across loaded screening items", async () => {
    await openWith([asset(1), asset(2), asset(3), asset(4)]);
    store().toggleCheckbox(2);
    store().invertSelection();
    expect(store().selectedIds).toEqual([1, 3, 4]);
    store().selectAll();
    expect(store().selectedIds).toEqual([1, 2, 3, 4]);
    store().clearSelection();
    expect(store().selectedIds).toEqual([]);
  });
});

describe("V3-01 / V3-03: good-image pick draft isolation & undo history", () => {
  it("picks 2, 5 and Shift-range 10..15 into 8 deduplicated picks without touching file-op targets", async () => {
    await openWith(Array.from({ length: 20 }, (_, i) => asset(i + 1)));
    store().togglePick(2);
    store().togglePick(5);
    store().pickThumb(10);
    expect(store().pickedIds).toEqual([2, 5]);
    expect(store().currentId).toBe(10);
    expect(store().anchorId).toBe(10);

    store().pickThumb(15, { shift: true });
    expect(store().pickedIds).toEqual([2, 5, 10, 11, 12, 13, 14, 15]);
    expect(store().pickedIds).toHaveLength(8);
    expect(new Set(store().pickedIds).size).toBe(8);
    // Viewing another image keeps picks intact; duplicate overlap counts once.
    store().pickThumb(12);
    store().pickThumb(15, { shift: true });
    expect(store().pickedIds).toHaveLength(8);
    // New picks NEVER populate file-op / delete targets.
    expect(store().selectedIds).toEqual([]);
  });

  it("updates range anchor on corner-checkbox togglePick so checkbox #10 + Shift #15 yields 8 deduplicated picks", async () => {
    await openWith(Array.from({ length: 20 }, (_, i) => asset(i + 1)));
    store().togglePick(2);
    store().togglePick(5);
    store().togglePick(10);
    expect(store().anchorId).toBe(10);
    store().pickThumb(15, { shift: true });
    expect(store().pickedIds).toEqual([2, 5, 10, 11, 12, 13, 14, 15]);
    expect(store().pickedIds).toHaveLength(8);
    // Also works when Shift-clicking the corner checkbox directly.
    store().clearPicks();
    store().togglePick(2);
    store().togglePick(5);
    store().togglePick(10);
    store().togglePick(15, { shift: true });
    expect(store().pickedIds).toEqual([2, 5, 10, 11, 12, 13, 14, 15]);
    expect(store().pickedIds).toHaveLength(8);
  });

  it("stepwise undoPick reverses single pick, Shift range, clear, and shows info notice on empty stack", async () => {
    await openWith(Array.from({ length: 20 }, (_, i) => asset(i + 1)));
    // Empty history undo returns false, shows info notice, and never calls backend IPC.
    expect(store().undoPick()).toBe(false);
    expect(store().outcome).toMatchObject({
      kind: "undo",
      tone: "info",
      message: "本轮无可撤销的挑选",
    });

    store().togglePick(2);
    store().togglePick(5);
    store().pickThumb(10);
    store().pickThumb(15, { shift: true });
    expect(store().pickedIds).toEqual([2, 5, 10, 11, 12, 13, 14, 15]);

    store().clearPicks();
    expect(store().pickedIds).toEqual([]);

    // Undo clear -> restores 8 picks
    expect(store().undoPick()).toBe(true);
    expect(store().pickedIds).toEqual([2, 5, 10, 11, 12, 13, 14, 15]);
    // Undo Shift range 10..15 -> restores [2, 5]
    expect(store().undoPick()).toBe(true);
    expect(store().pickedIds).toEqual([2, 5]);
    // Undo pick 5 -> [2]
    expect(store().undoPick()).toBe(true);
    expect(store().pickedIds).toEqual([2]);
    // Undo pick 2 -> []
    expect(store().undoPick()).toBe(true);
    expect(store().pickedIds).toEqual([]);
    // Stack now empty -> returns false, no IPC
    expect(store().undoPick()).toBe(false);
    expect(api.trashScreeningAssets).not.toHaveBeenCalled();
    expect(api.restoreScreeningTrash).not.toHaveBeenCalled();
  });

  it("V3-03: picking & favoriting 15 good images then pressing Delete NEVER recycles those 15", async () => {
    await openWith(Array.from({ length: 20 }, (_, i) => asset(i + 1)));
    for (let id = 1; id <= 15; id++) store().togglePick(id);
    expect(store().pickedIds).toHaveLength(15);
    expect(store().selectedIds).toEqual([]);

    api.favoriteScreeningAssets.mockResolvedValueOnce(undefined);
    await store().favoritePicked();
    expect(api.favoriteScreeningAssets).toHaveBeenCalledWith(
      Array.from({ length: 15 }, (_, i) => i + 1),
    );
    expect(store().pickedIds).toHaveLength(15);
    expect(store().selectedIds).toEqual([]);

    // Pressing Delete does NOT open delete confirmation or invoke trash IPC!
    store().requestDeleteSelected();
    expect(store().pendingDelete).toBeNull();
    expect(store().outcome).toMatchObject({
      kind: "guard",
      tone: "info",
    });
    await store().confirmDelete();
    expect(api.trashScreeningAssets).not.toHaveBeenCalled();
  });

  it("V3-03: covers all 4 legacy delete paths (empty, right-click selected 8, right-click unselected 1, cancel = 0 moves)", async () => {
    await openWith(Array.from({ length: 15 }, (_, i) => asset(i + 1)));
    // 1. Empty file-op selection (even with 5 good picks) -> null / no-op
    for (const id of [1, 2, 3, 4, 5]) store().togglePick(id);
    expect(resolveIsolatedDeleteScope(store().selectedIds)).toBeNull();
    store().requestDeleteSelected();
    expect(store().pendingDelete).toBeNull();

    // 2. Right-click an image that is in pickedIds (NOT in fileOpIds) -> targets ONLY that 1 image
    store().requestDeleteFromContext(3);
    expect(store().pendingDelete).toEqual({ ids: [3], scope: "single" });
    // Cancel -> zero IPC moves, picks untouched
    store().cancelDelete();
    expect(store().pendingDelete).toBeNull();
    expect(api.trashScreeningAssets).not.toHaveBeenCalled();
    expect(store().pickedIds).toEqual([1, 2, 3, 4, 5]);

    // 3. Explicit 8 file-op targets: right-click one of the 8 -> targets all 8; right-click unselected 9 -> targets only 9
    for (let id = 1; id <= 8; id++) store().toggleCheckbox(id);
    store().requestDeleteFromContext(4);
    expect(store().pendingDelete).toEqual({
      ids: [1, 2, 3, 4, 5, 6, 7, 8],
      scope: "selected",
    });
    store().cancelDelete();
    store().requestDeleteFromContext(9);
    expect(store().pendingDelete).toEqual({ ids: [9], scope: "single" });
    // Later picks do not widen frozen pendingDelete targets
    store().togglePick(10);
    expect(store().pendingDelete).toEqual({ ids: [9], scope: "single" });
    store().cancelDelete();
    expect(api.trashScreeningAssets).not.toHaveBeenCalled();
  });

  it("D1: switching character or scope clears old picks & undo stack so nothing leaks across characters", async () => {
    await openWith([asset(1), asset(2), asset(3)]);
    store().togglePick(1);
    store().togglePick(2);
    expect(store().pickedIds).toEqual([1, 2]);
    expect(store().pickHistory).toHaveLength(2);

    api.listScreeningAssets.mockResolvedValueOnce(page([asset(21), asset(22)]));
    await store().open("bob");
    expect(store().character).toBe("bob");
    expect(store().pickedIds).toEqual([]);
    expect(store().pickHistory).toEqual([]);
  });
});

describe("V3-02: workbench keyboard scope, Ctrl+Z isolation, and Space repeat suppression", () => {
  it("defers Ctrl+Z exclusively to workbench when active and restores global undo after leaving", () => {
    expect(
      shouldDeferCtrlZToWorkbench({
        screeningActive: true,
        ctrlOrMeta: true,
        shiftKey: false,
        key: "z",
      }),
    ).toBe(true);
    expect(
      shouldDeferCtrlZToWorkbench({
        screeningActive: true,
        ctrlOrMeta: true,
        shiftKey: false,
        key: "Z",
      }),
    ).toBe(true);
    // Leaving screening restores global App Ctrl+Z file history immediately
    expect(
      shouldDeferCtrlZToWorkbench({
        screeningActive: false,
        ctrlOrMeta: true,
        shiftKey: false,
        key: "z",
      }),
    ).toBe(false);
    // Ctrl+Shift+Z (redo) is not swallowed as pick undo
    expect(
      shouldDeferCtrlZToWorkbench({
        screeningActive: true,
        ctrlOrMeta: true,
        shiftKey: true,
        key: "z",
      }),
    ).toBe(false);
  });

  it("suppresses held Space repeat, respects IME/modal/input/separator controls, and routes Ctrl+Z to undo-pick", () => {
    const base = {
      key: " ",
      code: "Space",
      ctrlOrMeta: false,
      shiftKey: false,
      altKey: false,
      repeat: false,
      isComposing: false,
      defaultPrevented: false,
      modalOpen: false,
      ctxOpen: false,
      controlOwnsKey: false,
      interactiveNonTileButton: false,
    };
    // Single Space triggers toggle-pick-current; held Space repeat is suppressed (prevent-only)
    expect(classifyWorkbenchKey(base)).toBe("toggle-pick-current");
    expect(classifyWorkbenchKey({ ...base, repeat: true })).toBe("prevent-only");
    // Input / IME / modal / separator / non-tile button own their keys
    expect(classifyWorkbenchKey({ ...base, isComposing: true })).toBe("none");
    expect(classifyWorkbenchKey({ ...base, modalOpen: true })).toBe("none");
    expect(classifyWorkbenchKey({ ...base, controlOwnsKey: true })).toBe("none");
    expect(classifyWorkbenchKey({ ...base, interactiveNonTileButton: true })).toBe("none");
    // Ctrl+Z routes to undo-pick (repeat suppressed)
    expect(
      classifyWorkbenchKey({ ...base, key: "z", code: "KeyZ", ctrlOrMeta: true }),
    ).toBe("undo-pick");
    expect(
      classifyWorkbenchKey({
        ...base,
        key: "z",
        code: "KeyZ",
        ctrlOrMeta: true,
        repeat: true,
      }),
    ).toBe("prevent-only");
    // Control ownership helper covers inputs, selects, contentEditable, separators, sliders
    expect(
      isShortcutOwnedByControl({
        tagName: "INPUT",
        isContentEditable: false,
        getAttribute: () => null,
      }),
    ).toBe(true);
    expect(
      isShortcutOwnedByControl({
        tagName: "DIV",
        isContentEditable: false,
        getAttribute: (name) => (name === "role" ? "separator" : null),
      }),
    ).toBe(true);
    expect(
      isShortcutOwnedByControl({
        tagName: "BUTTON",
        isContentEditable: false,
        getAttribute: () => null,
      }),
    ).toBe(false);
  });
});

describe("V3-05 / V3-06: ordinary keep confirmation, retry, revoke & library reset", () => {
  it("confirms reviewed picks into ordinary keep without setting favorite and clears draft", async () => {
    await openWith(Array.from({ length: 15 }, (_, i) => asset(i + 1)));
    store().selectAllPicks();
    api.confirmScreeningKeeps.mockResolvedValueOnce({
      root_id: 1,
      batch_id: "b-1",
      requested: 15,
      effective_total: 15,
      newly_kept: 15,
      already_kept: 0,
      rejected: [],
    });
    const res = await store().confirmPickedKeeps();
    expect(res?.effective_total).toBe(15);
    expect(api.confirmScreeningKeeps).toHaveBeenCalledWith(
      expect.arrayContaining([
        { asset_id: 1, expected_hash: "h1" },
        { asset_id: 15, expected_hash: "h15" },
      ]),
      "char:dana|scope:all",
      null,
    );
    expect(store().pickedIds).toEqual([]);
    expect(store().pickHistory).toEqual([]);
    expect(store().assets.every((a) => a.kept === 1 && a.favorite === 0)).toBe(true);
    expect(store().outcome).toMatchObject({ kind: "keep", tone: "success" });
  });

  it("preserves pick draft on rejected content_changed or write error so user can retry", async () => {
    await openWith([asset(1), asset(2)]);
    store().togglePick(1);
    store().togglePick(2);
    api.confirmScreeningKeeps.mockResolvedValueOnce({
      root_id: 1,
      batch_id: "",
      requested: 2,
      effective_total: 0,
      newly_kept: 0,
      already_kept: 0,
      rejected: [
        { asset_id: 2, reason: "content_changed", message: "原文件内容已变化" },
      ],
    });
    const rej = await store().confirmPickedKeeps();
    expect(rej?.rejected).toHaveLength(1);
    expect(store().pickedIds).toEqual([1, 2]);
    expect(store().outcome?.tone).toBe("error");

    api.confirmScreeningKeeps.mockRejectedValueOnce(new Error("database is locked"));
    await expect(store().confirmPickedKeeps()).rejects.toThrow("database is locked");
    expect(store().pickedIds).toEqual([1, 2]);
    expect(store().outcome?.message).toContain("本轮草稿已保留");
  });

  it("explicitly revokes ordinary keep without altering favorite and rejects empty confirm", async () => {
    await openWith([asset(1, { kept: 1, favorite: 1 }), asset(2, { kept: 1, favorite: 0 })]);
    expect(await store().confirmPickedKeeps([])).toBeNull();
    expect(api.confirmScreeningKeeps).not.toHaveBeenCalled();

    api.revokeScreeningKeeps.mockResolvedValueOnce({
      root_id: 1,
      requested: 2,
      revoked: 2,
      still_favorited_ids: [1],
    });
    await store().revokeKeep([1, 2]);
    expect(store().assets[0]).toMatchObject({ id: 1, kept: 0, favorite: 1 });
    expect(store().assets[1]).toMatchObject({ id: 2, kept: 0, favorite: 0 });
    expect(store().outcome?.message).toContain("仍保留爱心");
  });

  it("onLibrarySwitched closes screeningStore to prevent cross-library draft leaks", async () => {
    await openWith([asset(1), asset(2)]);
    store().togglePick(1);
    const { onLibrarySwitched } = await import("@/lib/libraryLifecycle");
    onLibrarySwitched();
    expect(store().character).toBeNull();
    expect(store().pickedIds).toEqual([]);
    expect(store().assets).toEqual([]);
  });
});

describe("V3-07: single-scope resume drafts, cross-page load, external issues & stale guard", () => {
  it("resumes cross-page 100/101 draft with recommended_limit, cursor, scrollTop and exact picked IDs", async () => {
    const all150 = Array.from({ length: 150 }, (_, i) => asset(i + 1));
    api.readSpaceAdvance.mockResolvedValue(true);
    api.loadScreeningDraft.mockResolvedValueOnce({
      root_id: 1,
      scope_key: "char:dana|scope:all",
      found: true,
      version: 3,
      valid_picked_ids: [2, 5, 101, 120],
      resolved_current_id: 101,
      resolved_current_index: 100,
      recommended_limit: 200,
      anchor_asset_id: 101,
      scroll_top: 1820,
      updated_at: 1700000100,
      issues: [],
    });
    api.listScreeningAssets
      .mockResolvedValueOnce({
        items: all150.slice(0, 100),
        total: 150,
      })
      .mockResolvedValueOnce({
        items: all150,
        total: 150,
      });

    await store().open("dana");
    expect(api.listScreeningAssets).toHaveBeenLastCalledWith(
      expect.objectContaining({ folder: "dana", limit: 200, offset: 0 }),
    );
    expect(store().currentId).toBe(101);
    expect(store().pickedIds).toEqual([2, 5, 101, 120]);
    expect(store().anchorId).toBe(101);
    expect(store().draftVersion).toBe(3);
    expect(store().restoredScrollTop).toBe(1820);
    expect(store().outcome).toMatchObject({ kind: "draft", tone: "info" });
    expect(store().outcome?.message).toContain("第 101 张");
    store().consumeRestoredScrollTop();
    expect(store().restoredScrollTop).toBeNull();
  });

  it("reports missing/changed/relocated external issues without mis-pointing currentId", async () => {
    api.readSpaceAdvance.mockResolvedValue(true);
    api.loadScreeningDraft.mockResolvedValueOnce({
      root_id: 1,
      scope_key: "char:dana|scope:all",
      found: true,
      version: 2,
      valid_picked_ids: [2, 5],
      resolved_current_id: null,
      resolved_current_index: null,
      recommended_limit: 100,
      anchor_asset_id: null,
      scroll_top: 0,
      updated_at: 1700000200,
      issues: [
        { asset_id: 1, filename: "1.jpg", rel_path: "dana/1.jpg", kind: "missing", message: "1.jpg 已缺失" },
        { asset_id: 2, filename: "2_new.jpg", rel_path: "dana/2_new.jpg", kind: "relocated", message: "2.jpg 已改名为 2_new.jpg" },
        { asset_id: 4, filename: "4.jpg", rel_path: "dana/4.jpg", kind: "content_changed", message: "4.jpg 原文件内容已被外部替换" },
      ],
    });
    api.listScreeningAssets.mockResolvedValueOnce({
      items: [asset(2), asset(4), asset(5)],
      total: 3,
    });

    await store().open("dana");
    expect(store().pickedIds).toEqual([2, 5]);
    // Falls back cleanly to first available asset, never mis-pointing to excluded content_changed #4.
    expect(store().currentId).toBe(2);
    expect(store().outcome).toMatchObject({ kind: "draft", tone: "partial" });
    expect(store().outcome?.issues).toHaveLength(3);
  });

  it("saves draft with expected_version, handles VERSION_CONFLICT, discards stale save, and clears on confirm", async () => {
    api.loadScreeningDraft.mockResolvedValue({
      root_id: 1,
      scope_key: "char:dana|scope:all",
      found: false,
      version: 0,
      valid_picked_ids: [],
      resolved_current_id: null,
      resolved_current_index: null,
      recommended_limit: 100,
      anchor_asset_id: null,
      scroll_top: 0,
      updated_at: null,
      issues: [],
    });
    await openWith([asset(1), asset(2), asset(3)]);
    store().togglePick(1);
    store().togglePick(3);

    api.saveScreeningDraft.mockResolvedValueOnce({
      root_id: 1,
      scope_key: "char:dana|scope:all",
      version: 1,
      saved_count: 2,
      updated_at: 1700000300,
    });
    expect(await store().saveDraft(420)).toBe(true);
    expect(store().draftVersion).toBe(1);
    expect(api.saveScreeningDraft).toHaveBeenCalledWith(
      expect.objectContaining({
        scope_key: "char:dana|scope:all",
        expected_version: null,
        scroll_top: 420,
      }),
    );

    // VERSION_CONFLICT preserves local picks and surfaces error outcome.
    api.saveScreeningDraft.mockRejectedValueOnce(new Error("VERSION_CONFLICT: 草稿已被更新"));
    expect(await store().saveDraft(420)).toBe(false);
    expect(store().pickedIds).toEqual([1, 3]);
    expect(store().outcome).toMatchObject({ kind: "draft", tone: "error" });

    // Confirming keeps clears the persisted draft automatically.
    api.confirmScreeningKeeps.mockResolvedValueOnce({
      root_id: 1,
      batch_id: "b-clear",
      requested: 2,
      effective_total: 2,
      newly_kept: 2,
      already_kept: 0,
      rejected: [],
    });
    api.clearScreeningDraft.mockResolvedValueOnce(true);
    await store().confirmPickedKeeps();
    expect(api.clearScreeningDraft).toHaveBeenCalledWith("char:dana|scope:all");
    expect(store().draftVersion).toBeNull();

    // Stale in-flight save response after closing/switching character is discarded.
    await openWith([asset(1), asset(2)]);
    store().togglePick(1);
    let resolveLate: (v: unknown) => void = () => {};
    api.saveScreeningDraft.mockImplementationOnce(
      () =>
        new Promise((r) => {
          resolveLate = r;
        }),
    );
    const pendingSave = store().saveDraft(100);
    store().close();
    resolveLate({
      root_id: 1,
      scope_key: "char:dana|scope:all",
      version: 9,
      saved_count: 1,
      updated_at: 1700000999,
    });
    expect(await pendingSave).toBe(false);
    expect(store().draftVersion).toBeNull();
  });

  it("V3-09: reviews picked #2 and #5 from #80, removes one with undo, exits via Esc to exact #80 + scrollTop, and exits cleanly on 0 picks", async () => {
    const items155 = Array.from({ length: 155 }, (_, i) => asset(i + 1));
    await openWith(items155.slice(0, 100), 155);
    // Pick #2, #5, #12 then browse to #80 (id=80, index=79)
    store().togglePick(2);
    store().togglePick(5);
    store().togglePick(12);
    store().setCurrent(80);
    expect(store().currentId).toBe(80);

    // Enter right-rail review on #2 from scrollTop=2480
    store().enterReview(2, 2480);
    expect(store().reviewSession).toEqual({
      originAssetId: 80,
      originIndex: 79,
      originScrollTop: 2480,
      activeId: 2,
    });

    // Switch to #5 inside right-rail review -> preserves #80 / 2480 origin
    store().enterReview(5, 9999);
    expect(store().reviewSession).toEqual({
      originAssetId: 80,
      originIndex: 79,
      originScrollTop: 2480,
      activeId: 5,
    });

    // Step inside picked review list
    store().stepReview(1);
    expect(store().reviewSession?.activeId).toBe(12);
    store().stepReview(-1);
    expect(store().reviewSession?.activeId).toBe(5);

    // Remove #5 from review -> stays in review on next picked item (#12), records undo
    store().removeFromReview(5);
    expect(store().pickedIds).toEqual([2, 12]);
    expect(store().reviewSession).toEqual({
      originAssetId: 80,
      originIndex: 79,
      originScrollTop: 2480,
      activeId: 12,
    });

    // Ctrl+Z undo restores #5 without losing review origin
    expect(store().undoPick()).toBe(true);
    expect(store().pickedIds).toEqual([2, 5, 12]);
    expect(store().reviewSession?.originAssetId).toBe(80);

    // Remove #5 again, then exit review (Esc) -> exact return to #80 & scrollTop 2480
    store().removeFromReview(5);
    const exited = store().exitReview();
    expect(exited).toEqual({ originAssetId: 80, originScrollTop: 2480 });
    expect(store().reviewSession).toBeNull();
    expect(store().currentId).toBe(80);
    expect(store().restoredScrollTop).toBe(2480);
    expect(store().pickedIds).toEqual([2, 12]);

    // Removing down to 0 items during review returns cleanly to origin & empty state
    store().consumeRestoredScrollTop();
    store().enterReview(2, 2480);
    store().removeFromReview(2);
    expect(store().reviewSession?.activeId).toBe(12);
    store().removeFromReview(12);
    expect(store().pickedIds).toEqual([]);
    expect(store().reviewSession).toBeNull();
    expect(store().currentId).toBe(80);
    expect(store().restoredScrollTop).toBe(2480);
  });

  it("V3-10: classifies Q/W/Home shortcuts, clamps narrow windows, persists layout, and jumps cross-page without marking skipped items", async () => {
    const base = {
      key: "q",
      code: "KeyQ",
      ctrlOrMeta: false,
      shiftKey: false,
      altKey: false,
      repeat: false,
      isComposing: false,
      defaultPrevented: false,
      modalOpen: false,
      ctxOpen: false,
      controlOwnsKey: false,
      interactiveNonTileButton: false,
    };
    expect(classifyWorkbenchKey(base)).toBe("toggle-left-rail");
    expect(classifyWorkbenchKey({ ...base, key: "W", code: "KeyW" })).toBe(
      "toggle-right-rail",
    );
    expect(classifyWorkbenchKey({ ...base, key: "Home", code: "Home" })).toBe(
      "reset-layout",
    );
    // Respects repeat, inputs/sliders/separators, modals, and IME
    expect(classifyWorkbenchKey({ ...base, repeat: true })).toBe("prevent-only");
    expect(classifyWorkbenchKey({ ...base, controlOwnsKey: true })).toBe("none");
    expect(classifyWorkbenchKey({ ...base, modalOpen: true })).toBe("none");
    expect(classifyWorkbenchKey({ ...base, isComposing: true })).toBe("none");

    // Narrow window clamp guarantees center preview >= MIN_CENTER_STAGE_WIDTH
    const narrow = clampScreeningPaneWidths({
      containerWidth: 968,
      leftWidth: 480,
      rightWidth: 380,
      leftOpen: true,
      rightOpen: true,
    });
    expect(narrow.center).toBeGreaterThanOrEqual(MIN_CENTER_STAGE_WIDTH);
    expect(narrow.left).toBeLessThan(480);
    expect(narrow.right).toBeLessThan(380);

    // Collapsed rails give full space to center
    const collapsed = clampScreeningPaneWidths({
      containerWidth: 968,
      leftWidth: 300,
      rightWidth: 260,
      leftOpen: false,
      rightOpen: false,
    });
    expect(collapsed).toEqual({ left: 0, right: 0, center: 968 });

    // localStorage round-trip & invalid JSON fallback
    const mem = new Map<string, string>();
    const fakeStorage = {
      getItem: (k: string) => mem.get(k) ?? null,
      setItem: (k: string, v: string) => {
        mem.set(k, v);
      },
    };
    expect(readScreeningLayout(fakeStorage)).toEqual({
      leftOpen: true,
      rightOpen: true,
      leftWidth: DEFAULT_LEFT_RAIL_WIDTH,
      rightWidth: DEFAULT_RIGHT_RAIL_WIDTH,
    });
    writeScreeningLayout(
      { leftOpen: false, rightOpen: true, leftWidth: 340, rightWidth: 280 },
      fakeStorage,
    );
    expect(readScreeningLayout(fakeStorage)).toEqual({
      leftOpen: false,
      rightOpen: true,
      leftWidth: 340,
      rightWidth: 280,
    });
    mem.set("aiimage.screening.layout.v1", "{bad-json");
    expect(readScreeningLayout(fakeStorage).leftWidth).toBe(
      DEFAULT_LEFT_RAIL_WIDTH,
    );

    // Cross-page progress bar jump loads page 2 without picking or mutating skipped items
    const all155 = Array.from({ length: 155 }, (_, i) => asset(i + 1));
    await openWith(all155.slice(0, 100), 155);
    store().togglePick(3);
    const historyLenBefore = store().pickHistory.length;
    api.listScreeningAssets.mockResolvedValueOnce({
      items: all155,
      total: 155,
    });
    const jumpedId = await store().jumpToIndex(129);
    expect(jumpedId).toBe(130);
    expect(store().currentId).toBe(130);
    expect(store().assets.length).toBe(155);
    // Skipped items are NEVER marked picked or pushed to pick history
    expect(store().pickedIds).toEqual([3]);
    expect(store().pickHistory.length).toBe(historyLenBefore);
  });

  it("V3-12: dual compare pins left, A/D steps right only, sync zoom toggles, E replaces draft without touching kept/favorite, and Ctrl+Z restores slots + picks", async () => {
    const baseKey = {
      key: "2",
      code: "Digit2",
      ctrlOrMeta: false,
      shiftKey: false,
      altKey: false,
      repeat: false,
      isComposing: false,
      defaultPrevented: false,
      modalOpen: false,
      ctxOpen: false,
      controlOwnsKey: false,
      interactiveNonTileButton: false,
    };
    expect(classifyWorkbenchKey({ ...baseKey, key: "1" })).toBe("mode-single");
    expect(classifyWorkbenchKey({ ...baseKey, key: "2" })).toBe("mode-dual");
    expect(classifyWorkbenchKey({ ...baseKey, key: "4" })).toBe("mode-quad");
    expect(classifyWorkbenchKey({ ...baseKey, key: "a" })).toBe("compare-prev");
    expect(classifyWorkbenchKey({ ...baseKey, key: "D" })).toBe("compare-next");
    expect(classifyWorkbenchKey({ ...baseKey, key: "e" })).toBe("compare-replace");
    expect(classifyWorkbenchKey({ ...baseKey, key: "e", controlOwnsKey: true })).toBe("none");

    const items = [
      asset(1, { kept: 1, favorite: 1 }),
      asset(2),
      asset(3),
      asset(4),
      asset(5),
    ];
    await openWith(items, 5);
    store().togglePick(1);
    store().togglePick(5);
    store().setCurrent(1);

    // Enter dual mode: left pinned = 1, right candidate = 2
    store().setCompareMode("dual");
    expect(store().compareMode).toBe("dual");
    expect(store().comparePinnedId).toBe(1);
    expect(store().compareCandidateId).toBe(2);
    expect(store().compareSyncZoom).toBe(true);

    // Toggle sync zoom off & back on
    store().toggleCompareSyncZoom();
    expect(store().compareSyncZoom).toBe(false);
    store().toggleCompareSyncZoom();
    expect(store().compareSyncZoom).toBe(true);

    // D steps right candidate 2 -> 3 while left pinned stays 1
    await store().stepCompareCandidate(1);
    expect(store().comparePinnedId).toBe(1);
    expect(store().compareCandidateId).toBe(3);

    // A steps right candidate 3 -> 2, and another A does not collide with pinned 1
    await store().stepCompareCandidate(-1);
    expect(store().compareCandidateId).toBe(2);
    await store().stepCompareCandidate(-1);
    expect(store().compareCandidateId).toBe(2);
    await store().stepCompareCandidate(1);
    expect(store().compareCandidateId).toBe(3);

    // E replace: candidate 3 enters pickedIds & becomes pinned, old pinned 1 leaves pickedIds,
    // right advances to 4, and persisted kept/favorite on asset 1 stay 100% untouched!
    api.revokeScreeningKeeps.mockClear();
    api.favoriteScreeningAssets.mockClear();
    api.trashScreeningAssets.mockClear();
    const ok = await store().replacePinnedWithCandidate();
    expect(ok).toBe(true);
    expect(store().comparePinnedId).toBe(3);
    expect(store().compareCandidateId).toBe(4);
    expect(store().pickedIds).toEqual([5, 3]);
    expect(store().assets.find((a) => a.id === 1)).toMatchObject({
      kept: 1,
      favorite: 1,
    });
    expect(api.revokeScreeningKeeps).not.toHaveBeenCalled();
    expect(api.favoriteScreeningAssets).not.toHaveBeenCalled();
    expect(api.trashScreeningAssets).not.toHaveBeenCalled();

    // Ctrl+Z undo restores BOTH original dual slots (1 & 3) AND original pickedIds ([1, 5])!
    expect(store().undoPick()).toBe(true);
    expect(store().compareMode).toBe("dual");
    expect(store().comparePinnedId).toBe(1);
    expect(store().compareCandidateId).toBe(3);
    expect(store().pickedIds).toEqual([1, 5]);
  });

  it("V3-13: quad compare never duplicates on 1/2/3 images and keeps unique IDs across page 100/101", async () => {
    expect(resolveDualCandidate([asset(1)], 1, null)).toBeNull();
    expect(resolveQuadSlots([asset(1)], 0, 1)).toEqual([1, null, null, null]);
    expect(resolveQuadSlots([asset(1), asset(2)], 0, 1)).toEqual([
      1,
      2,
      null,
      null,
    ]);
    expect(resolveQuadSlots([asset(1), asset(2), asset(3)], 0, 1)).toEqual([
      1,
      2,
      3,
      null,
    ]);

    const all105 = Array.from({ length: 105 }, (_, i) => asset(i + 1));
    await openWith(all105.slice(0, 100), 105);
    store().setCurrent(1);
    store().setCompareMode("quad");
    expect(store().compareMode).toBe("quad");
    const first4 = resolveQuadSlots(
      store().assets,
      store().compareQuadStart,
      store().comparePinnedId,
    );
    expect(first4).toEqual([1, 2, 3, 4]);
    expect(new Set(first4.filter(Boolean)).size).toBe(4);

    // Jump quadStart near page 100/101 boundary and step forward -> triggers loadMore and stays unique
    useScreeningStore.setState({ compareQuadStart: 96 });
    api.listScreeningAssets.mockResolvedValueOnce({
      items: all105.slice(100),
      total: 105,
    });
    await store().stepCompareCandidate(1);
    expect(store().assets.length).toBe(105);
    const crossPage4 = resolveQuadSlots(
      store().assets,
      store().compareQuadStart,
      store().comparePinnedId,
    );
    expect(crossPage4[0]).toBe(1);
    expect(new Set(crossPage4.filter(Boolean)).size).toBe(4);
    expect(crossPage4.some((id) => id !== null && id > 100)).toBe(true);
  });
});
