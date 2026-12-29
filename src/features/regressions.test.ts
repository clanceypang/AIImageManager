import { beforeEach, describe, expect, it, vi } from "vitest";

/**
 * Store-level regression tests for the 2026-12-20 audit fixes:
 * - duplicates selection is only auto-selected once per new run
 * - import preview sequencing / preview error / cancelled import result
 * - AI assignment: move-then-feedback, per-id feedback, cross-mode cleanup,
 *   double-submit guard
 * - gallery actions rethrow errors (dialogs stay open) + loadingMore reset
 * - characters detail refresh keeps content, setCover refreshes list, paging
 */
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
  assetsSetRatingMany: vi.fn(),
  assetsToggleFavorite: vi.fn(),
  assetsSetFavoriteMany: vi.fn(),
  trashAssets: vi.fn(),
  trashRestore: vi.fn(),
  charactersCreate: vi.fn(),
  charactersDelete: vi.fn(),
  charactersDetail: vi.fn(),
  charactersList: vi.fn(),
  charactersMerge: vi.fn(),
  charactersRename: vi.fn(),
  charactersSetCover: vi.fn(),
  charactersUpdate: vi.fn(),
  dupsDetect: vi.fn(),
  dupsList: vi.fn(),
  dupsProcess: vi.fn(),
  dupsSetIgnored: vi.fn(),
  dupsSetKeeper: vi.fn(),
  importPreview: vi.fn(),
  importRun: vi.fn(),
  importUndo: vi.fn(),
  aiBuildReference: vi.fn(),
  aiCalibrate: vi.fn(),
  aiCluster: vi.fn(),
  aiFeedbackAdd: vi.fn(),
  aiFeedbackStats: vi.fn(),
  aiIdentify: vi.fn(),
  aiLatestRuns: vi.fn(),
  aiStatus: vi.fn(),
}));

vi.mock("@/lib/ipc", () => api);

import { useGalleryStore } from "@/features/gallery/galleryStore";
import { useCharactersStore } from "@/features/characters/charactersStore";
import { useDuplicatesStore } from "@/features/duplicates/duplicatesStore";
import { useImportStore } from "@/features/import/importStore";
import { useAiStore } from "@/features/ai/aiStore";

function asset(id: number) {
  return {
    id,
    rel_path: `p/${id}.jpg`,
    path: `C:/lib/p/${id}.jpg`,
    folder: "p",
    filename: `${id}.jpg`,
    ext: "jpg",
    size: 10,
    mtime: 0,
    width: 10,
    height: 10,
    content_hash: `h${id}`,
    rating: 0,
    favorite: 0,
  };
}

function char(name: string, over: Record<string, unknown> = {}) {
  return {
    name,
    count: 0,
    display_name: "",
    source: "",
    author: "",
    rating: 1,
    note: "",
    cover_hash: null,
    favorite_count: 0,
    ...over,
  };
}

beforeEach(() => {
  vi.clearAllMocks();
  api.foldersList.mockResolvedValue([]);
  api.charsList.mockResolvedValue([]);
  api.tagsList.mockResolvedValue([]);
  api.collectionsList.mockResolvedValue([]);
  api.aiFeedbackStats.mockResolvedValue({
    total: 0,
    accepted: 0,
    corrected: 0,
    rejected: 0,
  });
  useGalleryStore.setState({
    assets: [],
    selectedIds: [],
    anchor: null,
    loading: false,
    loadingMore: false,
    error: null,
    toast: null,
    loaded: false,
  });
  useCharactersStore.setState({
    characters: [],
    unnamed: 0,
    detail: null,
    detailAssets: [],
    detailTotal: 0,
    detailName: null,
    loading: false,
    error: null,
    toast: null,
  });
  useDuplicatesStore.setState({
    groups: [],
    run: null,
    kind: "exact",
    threshold: 6,
    selectedGroupIds: [],
    loading: false,
    error: null,
    lastRun: null,
    initializedRunId: null,
    toast: null,
  });
  useImportStore.setState({
    source: null,
    targetChar: "",
    copy: true,
    chars: [],
    preview: null,
    previewing: false,
    previewError: null,
    result: null,
    loading: false,
    error: null,
  });
  useAiStore.setState({
    assets: [],
    poolTotal: 0,
    selectedIds: [],
    results: [],
    groups: [],
    resultAssets: {},
    loading: false,
    scopeLoading: false,
    assigning: false,
    message: null,
    error: null,
  });
});

describe("duplicatesStore selection", () => {
  const group = (id: number) => ({ id, run_id: 1, keeper_asset_id: null, assets: [] });
  const run = (id: number) => ({ id, kind: "exact", threshold: 6, created_at: 0 });

  it("auto-selects all only for a new run; keeps an intentional clear / subset", async () => {
    api.dupsList.mockResolvedValueOnce({ run: run(1), groups: [group(1), group(2)] });
    await useDuplicatesStore.getState().load();
    expect(useDuplicatesStore.getState().selectedGroupIds).toEqual([1, 2]);

    // User clears selection, then ignores group 2 (same run): selection stays empty.
    useDuplicatesStore.getState().clearGroupSelection();
    api.dupsSetIgnored.mockResolvedValue(undefined);
    api.dupsList.mockResolvedValueOnce({ run: run(1), groups: [group(1)] });
    await useDuplicatesStore.getState().setIgnored(2, true);
    expect(useDuplicatesStore.getState().selectedGroupIds).toEqual([]);

    // A new detection run auto-selects all groups again.
    api.dupsDetect.mockResolvedValue({
      run_id: 2,
      kind: "exact",
      group_count: 2,
      asset_count: 2,
    });
    api.dupsList.mockResolvedValueOnce({ run: run(2), groups: [group(3), group(4)] });
    await useDuplicatesStore.getState().detect();
    expect(useDuplicatesStore.getState().selectedGroupIds).toEqual([3, 4]);
  });
});

describe("importStore sequencing and states", () => {
  it("drops a stale preview that resolves after a newer selection", async () => {
    let resolveA: (v: unknown) => void = () => {};
    let resolveB: (v: unknown) => void = () => {};
    api.importPreview
      .mockImplementationOnce(() => new Promise((r) => (resolveA = r)))
      .mockImplementationOnce(() => new Promise((r) => (resolveB = r)));

    const pA = useImportStore.getState().setSource("A");
    await Promise.resolve();
    const pB = useImportStore.getState().setSource("B");
    await Promise.resolve();
    resolveB({ total: 2, new: 2, duplicate: 0, files: [] });
    await pB;
    expect(useImportStore.getState().preview?.total).toBe(2);

    resolveA({ total: 99, new: 99, duplicate: 0, files: [] });
    await pA;
    expect(useImportStore.getState().preview?.total).toBe(2);
    expect(useImportStore.getState().previewing).toBe(false);
  });

  it("surfaces preview failure and keeps a cancelled import result", async () => {
    api.importPreview.mockRejectedValueOnce(new Error("源文件夹不存在"));
    await useImportStore.getState().setSource("bad");
    const s = useImportStore.getState();
    expect(s.preview).toBeNull();
    expect(s.previewing).toBe(false);
    expect(s.previewError).toContain("源文件夹不存在");

    api.importRun.mockResolvedValue({
      imported: 2,
      skipped_dup: 1,
      op_id: "op-1",
      cancelled: true,
      failed: 0,
    });
    await useImportStore.getState().runImport();
    expect(useImportStore.getState().result?.cancelled).toBe(true);
    expect(useImportStore.getState().result?.imported).toBe(2);
  });
});

describe("aiStore assignment flows", () => {
  beforeEach(() => {
    useAiStore.setState({
      assets: [asset(1), asset(2), asset(3)],
      selectedIds: [],
      poolTotal: 3,
      results: [{ id: 1, face: true, candidates: [{ char: "A", score: 0.9 }] }],
      groups: [{ items: [1, 2, 3], size: 3 }],
    });
    api.aiFeedbackAdd.mockResolvedValue(undefined);
  });

  it("moves first, records feedback only for the moved id, and syncs both modes", async () => {
    api.opsAssign.mockResolvedValue({
      op_id: "o1",
      moved: 1,
      skipped: [],
      moved_ids: [1],
      skipped_ids: [],
      failed_ids: [],
      failed: [],
    });
    await useAiStore.getState().assignOne(1, "B", "A", 0.9);

    expect(api.opsAssign).toHaveBeenCalledWith([1], "B");
    expect(api.aiFeedbackAdd).toHaveBeenCalledWith(1, "A", "B", "corrected", 0.9);
    expect(api.opsAssign.mock.invocationCallOrder[0]).toBeLessThan(
      api.aiFeedbackAdd.mock.invocationCallOrder[0],
    );
    const s = useAiStore.getState();
    expect(s.results).toEqual([]);
    expect(s.groups).toEqual([{ items: [2, 3], size: 2 }]);
    expect(s.assets.map((a) => a.id)).toEqual([2, 3]);
    expect(s.poolTotal).toBe(2);
    expect(s.assigning).toBe(false);
  });

  it("group assignment only records feedback for moved ids and keeps partial groups", async () => {
    api.opsAssign.mockResolvedValue({
      op_id: "o2",
      moved: 1,
      skipped: ["x"],
      moved_ids: [2],
      skipped_ids: [3],
      failed_ids: [],
      failed: [],
    });
    await useAiStore.getState().assignGroup([2, 3], "C");
    expect(api.aiFeedbackAdd).toHaveBeenCalledTimes(1);
    expect(api.aiFeedbackAdd).toHaveBeenCalledWith(2, null, "C", "accepted", null);
    const s = useAiStore.getState();
    expect(s.groups).toEqual([{ items: [1, 3], size: 2 }]);
    expect(s.assets.map((a) => a.id)).toEqual([1, 3]);
    expect(s.poolTotal).toBe(2);
  });

  it("ignores a double-submit while an assignment is in flight", async () => {
    let resolveAssign: (v: unknown) => void = () => {};
    api.opsAssign.mockImplementationOnce(
      () => new Promise((r) => (resolveAssign = r)),
    );
    const p1 = useAiStore.getState().assignOne(1, "B", null, null);
    const p2 = useAiStore.getState().assignOne(1, "B", null, null);
    expect(api.opsAssign).toHaveBeenCalledTimes(1);
    resolveAssign({ op_id: "o3", moved: 1, skipped: [], moved_ids: [1] });
    await Promise.all([p1, p2]);
    expect(api.opsAssign).toHaveBeenCalledTimes(1);
    expect(api.aiFeedbackAdd).toHaveBeenCalledTimes(1);
  });
});

describe("galleryStore error propagation", () => {
  it("rethrows assign/collection errors and keeps selection", async () => {
    useGalleryStore.setState({ selectedIds: [1], assets: [asset(1)] });
    api.opsAssign.mockRejectedValueOnce(new Error("磁盘被占用"));
    await expect(useGalleryStore.getState().assign("云韵")).rejects.toThrow("磁盘被占用");
    expect(useGalleryStore.getState().error).toContain("磁盘被占用");
    expect(useGalleryStore.getState().selectedIds).toEqual([1]);

    useGalleryStore.setState({ selectedIds: [] });
    await expect(useGalleryStore.getState().assign("云韵")).rejects.toThrow("请先选择");

    api.collectionsCreate.mockRejectedValueOnce(new Error("bad rules"));
    await expect(
      useGalleryStore.getState().createCollection("x", { min_rating: 5 }),
    ).rejects.toThrow("bad rules");
    expect(useGalleryStore.getState().error).toContain("bad rules");
  });

  it("resets loadingMore when an overlapping load fails", async () => {
    useGalleryStore.setState({ loadingMore: true, assets: [asset(1)], total: 2 });
    api.assetsList.mockRejectedValueOnce(new Error("db busy"));
    await useGalleryStore.getState().load();
    expect(useGalleryStore.getState().loadingMore).toBe(false);
    expect(useGalleryStore.getState().loading).toBe(false);
    expect(useGalleryStore.getState().error).toContain("db busy");
  });
});

describe("charactersStore detail refresh and paging", () => {
  it("keeps the detail rendered while refreshing the same character", async () => {
    const d = char("dana", { count: 1 });
    api.charactersDetail.mockResolvedValueOnce(d);
    api.assetsList.mockResolvedValueOnce({ items: [asset(1)], total: 1 });
    await useCharactersStore.getState().openDetail("dana");
    expect(useCharactersStore.getState().detail).not.toBeNull();

    let resolveDetail: (v: unknown) => void = () => {};
    api.charactersDetail.mockImplementationOnce(
      () => new Promise((r) => (resolveDetail = r)),
    );
    api.assetsList.mockResolvedValueOnce({ items: [asset(1)], total: 1 });
    const p = useCharactersStore.getState().openDetail("dana");
    expect(useCharactersStore.getState().detail).not.toBeNull();
    expect(useCharactersStore.getState().detailName).toBe("dana");
    resolveDetail({ ...d, display_name: "新名字" });
    await p;
    expect(useCharactersStore.getState().detail?.display_name).toBe("新名字");
  });

  it("setCover refreshes both the detail and the character list", async () => {
    api.charactersDetail.mockResolvedValue(char("dana", { count: 1 }));
    api.assetsList.mockResolvedValue({ items: [asset(1)], total: 1 });
    api.charactersList.mockResolvedValue({ characters: [char("dana")], unnamed: 0 });
    api.charactersSetCover.mockResolvedValue(undefined);
    await useCharactersStore.getState().openDetail("dana");
    const before = api.charactersList.mock.calls.length;
    await useCharactersStore.getState().setCover("dana", 1);
    expect(api.charactersSetCover).toHaveBeenCalledWith("dana", 1);
    expect(api.charactersList.mock.calls.length).toBe(before + 1);
  });

  it("loadMoreDetail requests the next page with the right offset", async () => {
    useCharactersStore.setState({
      detailName: "dana",
      detailAssets: [asset(1)],
      detailTotal: 501,
    });
    api.assetsList.mockResolvedValueOnce({ items: [asset(2)], total: 501 });
    await useCharactersStore.getState().loadMoreDetail();
    expect(api.assetsList).toHaveBeenLastCalledWith({
      folder: "dana",
      limit: 500,
      offset: 1,
    });
    expect(useCharactersStore.getState().detailAssets.map((a) => a.id)).toEqual([
      1, 2,
    ]);
  });
});
