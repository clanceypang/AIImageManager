import { beforeEach, describe, expect, it, vi } from "vitest";
import type { OrganizeGroupDto, OrganizeItemDto } from "@/lib/ipc";

const api = vi.hoisted(() => ({
  aiBuildReference: vi.fn(),
  charactersList: vi.fn(),
  jobCancel: vi.fn(),
  organizeConfirm: vi.fn(),
  organizeDefer: vi.fn(),
  organizeExclude: vi.fn(),
  organizeGroupAdd: vi.fn(),
  organizeGroupArchive: vi.fn(),
  organizeGroupCreate: vi.fn(),
  organizeGroupSuggestions: vi.fn(),
  organizeGroupUnlock: vi.fn(),
  organizeGroupUpdate: vi.fn(),
  organizeGroups: vi.fn(),
  organizeList: vi.fn(),
  organizeReject: vi.fn(),
  organizeRestoreDocs: vi.fn(),
  organizeRetryConflict: vi.fn(),
  organizeRetryDocs: vi.fn(),
  organizeRetryFeedback: vi.fn(),
  organizeReview: vi.fn(),
  organizeRunAi: vi.fn(),
  organizeStart: vi.fn(),
  organizeState: vi.fn(),
  organizeUndefer: vi.fn(),
}));

vi.mock("@/lib/ipc", () => api);

import { useOrganizeStore } from "./organizeStore";
import { useUiStore } from "@/stores/ui";
import { knownCardKey, pendingGroupKey, unknownGroupKey, buildCardQueue } from "./organizeCards";

const round = {
  id: 7,
  root_id: 1,
  title: "本轮整理",
  status: "active",
  created_at: 1,
  updated_at: 1,
  total: 3,
  active: true,
};

function state(over: Record<string, unknown> = {}) {
  return {
    round,
    counts: {
      archived: 0,
      pending_name: 0,
      deferred: 0,
      conflict: 0,
      unprocessed: 3,
    },
    reviewed: 0,
    new_since_start: 0,
    docs_saved_at: null,
    docs_error: null,
    can_start: false,
    feedback_pending: 0,
    ai_pending: 0,
    unnamed_total: 3,
    reference_state: "ready",
    reference_message: null,
    cluster_pending: false,
    ...over,
  };
}

function item(id: number, over: Partial<OrganizeItemDto> = {}): OrganizeItemDto {
  return {
    id,
    asset_id: 100 + id,
    content_hash: `hash${id}`,
    filename: `${id}.png`,
    folder: "未命名",
    rel_path: `未命名/${id}.png`,
    orig_rel_path: `未命名/${id}.png`,
    state: "unprocessed",
    locked: false,
    group_id: null,
    reason: null,
    actual_rel_path: null,
    archived_folder: null,
    feedback_state: "none",
    feedback_error: null,
    thumb_hash: `hash${id}`,
    ai_state: "ok",
    face: true,
    candidates: [{ char: "美杜莎", score: 0.9 }],
    rejected_candidates: [],
    ...over,
  };
}

function knownReview(extraSuggested: OrganizeItemDto[] = [], omit: number[] = []) {
  const suggested = [
    { item: item(1), score: 0.9, reason: null },
    { item: item(2), score: 0.86, reason: null },
    ...extraSuggested.map((it) => ({ item: it, score: 0.93, reason: null })),
  ].filter((c) => !omit.includes(c.item.id));
  const review = [{ item: item(3), score: 0.52, reason: "分数接近" }].filter(
    (c) => !omit.includes(c.item.id),
  );
  return {
    groups: [],
    manual: [],
    known: [{ char: "美杜莎", suggested, review }],
    unknown: [],
    uncertain: [],
  };
}

function confirmOk(ids: number[]) {
  return {
    op_id: "op-1",
    archived: ids.length,
    conflicts: 0,
    feedback_failed: 0,
    docs_error: null,
    results: ids.map((id) => ({
      item_id: id,
      asset_id: 100 + id,
      filename: `${id}.png`,
      outcome: "archived",
      reason: null,
      feedback: "ok",
      op_id: "op-1",
    })),
  };
}

function pendingGroup(id: number, ids: number[]): OrganizeGroupDto {
  return {
    id,
    label: "",
    target_char: null,
    status: "open",
    origin: "manual",
    items: ids.map((i) =>
      item(i, { state: "pending_name", locked: true }),
    ),
  };
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((res) => {
    resolve = res;
  });
  return { promise, resolve };
}

async function flush() {
  for (let i = 0; i < 8; i++) await Promise.resolve();
}

async function settle() {
  await flush();
  await new Promise((r) => setTimeout(r, 0));
  await flush();
}

beforeEach(() => {
  vi.clearAllMocks();
  api.organizeState.mockResolvedValue(state());
  api.organizeReview.mockResolvedValue(knownReview());
  api.organizeGroups.mockResolvedValue([]);
  api.organizeList.mockResolvedValue({ items: [], total: 0 });
  api.charactersList.mockResolvedValue({ characters: [], unnamed: 0 });
  api.organizeConfirm.mockResolvedValue(confirmOk([1]));
  api.organizeReject.mockResolvedValue({ results: [], docs_error: null });
  useUiStore.setState({ job: null });
  useOrganizeStore.getState().reset();
});

describe("known-person card: cross-batch aggregation and frozen confirmation", () => {
  it("pre-checks reliable suggestions, freezes review scope, and confirms only checked snapshot items", async () => {
    api.organizeReview.mockResolvedValueOnce(knownReview());
    await useOrganizeStore.getState().load();
    expect(useOrganizeStore.getState().knownCards[0].char).toBe("美杜莎");

    const key = knownCardKey("美杜莎");
    const snap = useOrganizeStore.getState().openCard(key);
    expect(snap?.itemIds).toEqual([1, 2, 3]);
    expect(snap?.checkedIds).toEqual([1, 2]);

    // Unchecking only skips this round.
    useOrganizeStore.getState().toggleCardCheck(key, 2);
    expect(useOrganizeStore.getState().snapshots[key].checkedIds).toEqual([1]);

    // New results arrive during review: live card updates, snapshot does not.
    api.organizeState.mockResolvedValue(state({ ai_pending: 0 }));
    api.organizeReview.mockResolvedValue(knownReview([item(4)]));
    await useOrganizeStore.getState().refreshLight();
    expect(useOrganizeStore.getState().knownCards[0].suggested).toHaveLength(3);
    const frozen = useOrganizeStore.getState().snapshots[key];
    expect(frozen.itemIds).toEqual([1, 2, 3]);
    expect(frozen.checkedIds).toEqual([1]);

    // Confirm only sends the checked snapshot item.
    api.organizeReview.mockResolvedValue(knownReview([item(4)], [1]));
    api.organizeConfirm.mockResolvedValueOnce(confirmOk([1]));
    const res = await useOrganizeStore.getState().confirmCard(key);
    expect(res?.archived).toBe(1);
    expect(api.organizeConfirm).toHaveBeenCalledWith(7, [
      {
        itemId: 1,
        char: "美杜莎",
        suggested: "美杜莎",
        score: 0.9,
        assetId: 101,
        contentHash: "hash1",
        state: "unprocessed",
      },
    ]);
    const after = useOrganizeStore.getState();
    expect(after.error).toBeNull();
    expect(after.message).toContain("已归档 1 张");
    expect(after.snapshots[key].itemIds).toEqual([2, 3]);
    expect(after.snapshots[key].checkedIds).toEqual([]);
  });

  it("does not auto-adopt new results until the user explicitly adopts them", async () => {
    api.organizeReview.mockResolvedValueOnce(knownReview());
    await useOrganizeStore.getState().load();
    const key = knownCardKey("美杜莎");
    useOrganizeStore.getState().openCard(key);
    api.organizeReview.mockResolvedValue(knownReview([item(4)]));
    await useOrganizeStore.getState().refreshLight();
    expect(useOrganizeStore.getState().snapshots[key].itemIds).toEqual([1, 2, 3]);

    useOrganizeStore.getState().adoptNewItems(key);
    expect(useOrganizeStore.getState().snapshots[key].itemIds).toEqual([
      1, 2, 3, 4,
    ]);
    expect(useOrganizeStore.getState().snapshots[key].checkedIds).toEqual([
      1, 2, 4,
    ]);
  });

  it("rejects a suggested match with the frozen snapshot item and refresh removes it", async () => {
    api.organizeReview.mockResolvedValueOnce(knownReview());
    await useOrganizeStore.getState().load();
    const key = knownCardKey("美杜莎");
    useOrganizeStore.getState().openCard(key);
    api.organizeReject.mockResolvedValueOnce({
      docs_error: null,
      results: [
        {
          item_id: 3,
          asset_id: 103,
          filename: "3.png",
          outcome: "rejected",
          reason: null,
          feedback: "ok",
          op_id: null,
        },
      ],
    });
    const afterRejectReview = knownReview([], [3]);
    api.organizeReview.mockResolvedValue({
      ...afterRejectReview,
      // Even if the rejected image stays in the review pool (e.g. uncertain),
      // it must leave this person's frozen card.
      uncertain: [item(3)],
    });
    const ok = await useOrganizeStore.getState().rejectCardItems(key, [3]);
    expect(ok).toBe(true);
    expect(api.organizeReject).toHaveBeenCalledWith(7, [
      {
        itemId: 3,
        suggestionChar: "美杜莎",
        suggestionKey: "char:美杜莎",
        score: 0.52,
        assetId: 103,
        contentHash: "hash3",
        state: "unprocessed",
      },
    ]);
    expect(useOrganizeStore.getState().snapshots[key].itemIds).toEqual([1, 2]);
  });

  it("re-targets only the selected single item, or explicitly selected multiple items", async () => {
    api.organizeReview.mockResolvedValueOnce(knownReview());
    await useOrganizeStore.getState().load();
    const key = knownCardKey("美杜莎");
    useOrganizeStore.getState().openCard(key);

    api.organizeConfirm.mockResolvedValueOnce(confirmOk([2]));
    api.organizeReview.mockResolvedValue(knownReview([], [2]));
    await useOrganizeStore.getState().retargetCardItems(key, [2], "鲍勃");
    expect(api.organizeConfirm).toHaveBeenLastCalledWith(7, [
      {
        itemId: 2,
        char: "鲍勃",
        suggested: "美杜莎",
        score: 0.86,
        assetId: 102,
        contentHash: "hash2",
        state: "unprocessed",
      },
    ]);
    expect(useOrganizeStore.getState().snapshots[key].itemIds).toEqual([1, 3]);

    // Explicit multi-item re-target.
    api.organizeConfirm.mockResolvedValueOnce(confirmOk([1, 3]));
    api.organizeReview.mockResolvedValue({
      groups: [],
      manual: [],
      known: [],
      unknown: [],
      uncertain: [],
    });
    await useOrganizeStore.getState().retargetCardItems(key, [1, 3], "卡罗尔");
    expect(api.organizeConfirm).toHaveBeenLastCalledWith(7, [
      {
        itemId: 1,
        char: "卡罗尔",
        suggested: "美杜莎",
        score: 0.9,
        assetId: 101,
        contentHash: "hash1",
        state: "unprocessed",
      },
      {
        itemId: 3,
        char: "卡罗尔",
        suggested: "美杜莎",
        score: 0.52,
        assetId: 103,
        contentHash: "hash3",
        state: "unprocessed",
      },
    ]);
  });
});

describe("unknown-person card: no pre-check, merge, lock, pending confirmation", () => {
  const unknownReview = () => ({
    groups: [],
    manual: [],
    known: [],
    unknown: [
      {
        key: "u1",
        items: [item(11), item(12)],
        similarity: 0.82,
      },
      {
        key: "u2",
        items: [item(13), item(14)],
        similarity: 0.8,
      },
    ],
    uncertain: [item(15)],
  });

  it("defaults to no selection and assigns only explicitly checked items with fixed ids", async () => {
    api.organizeReview.mockResolvedValueOnce(unknownReview());
    await useOrganizeStore.getState().load();
    const key = unknownGroupKey("u1");
    const snap = useOrganizeStore.getState().openCard(key);
    expect(snap?.checkedIds).toEqual([]);
    const refused = await useOrganizeStore.getState().confirmCard(key, "爱丽丝");
    expect(refused).toBeNull();
    expect(useOrganizeStore.getState().error).toContain("请先勾选");
    expect(api.organizeConfirm).not.toHaveBeenCalled();

    useOrganizeStore.getState().setCardChecked(key, snap!.itemIds, true);
    api.organizeConfirm.mockResolvedValueOnce(confirmOk([11, 12]));
    api.organizeReview.mockResolvedValue({
      ...unknownReview(),
      unknown: [unknownReview().unknown[1]],
    });
    const res = await useOrganizeStore.getState().confirmCard(key, "爱丽丝");
    expect(res?.archived).toBe(2);
    expect(api.organizeConfirm).toHaveBeenCalledWith(7, [
      {
        itemId: 11,
        char: "爱丽丝",
        suggested: null,
        score: null,
        assetId: 111,
        contentHash: "hash11",
        state: "unprocessed",
      },
      {
        itemId: 12,
        char: "爱丽丝",
        suggested: null,
        score: null,
        assetId: 112,
        contentHash: "hash12",
        state: "unprocessed",
      },
    ]);
  });

  it("merges selected unknown groups, locks as a pending group, and confirms from a frozen snapshot", async () => {
    api.organizeReview.mockResolvedValueOnce(unknownReview());
    await useOrganizeStore.getState().load();
    const mergedKey = useOrganizeStore.getState().mergeUnknownGroups([
      unknownGroupKey("u1"),
      unknownGroupKey("u2"),
    ]);
    expect(mergedKey).toBe("merged:u1+u2");
    const s = useOrganizeStore.getState();
    expect(s.mergedUnknown).toHaveLength(1);
    const queue = buildCardQueue({
      known: s.knownCards,
      unknown: s.unknownGroups,
      uncertain: s.uncertain,
      mergedUnknown: s.mergedUnknown,
      consumedUnknownItems: s.consumedUnknownItems,
      groups: s.groups,
      snapshots: s.snapshots,
    });
    expect(queue.filter((q) => q.kind === "unknown")).toHaveLength(1);
    expect(queue.find((q) => q.merged)?.count).toBe(4);

    const snap = useOrganizeStore.getState().openCard(mergedKey!);
    expect(snap?.itemIds).toEqual([11, 12, 13, 14]);
    expect(snap?.checkedIds).toEqual([]);

    const group9 = pendingGroup(9, [11, 12, 13, 14]);
    api.organizeGroupCreate.mockResolvedValueOnce(group9);
    api.organizeReview.mockResolvedValue({
      groups: [],
      manual: [],
      known: [],
      unknown: [],
      uncertain: [],
    });
    api.organizeGroups.mockResolvedValue([group9]);
    const created = await useOrganizeStore.getState().lockUnknownCard(mergedKey!);
    expect(created?.id).toBe(9);
    expect(api.organizeGroupCreate).toHaveBeenCalledWith(
      7,
      [11, 12, 13, 14],
      undefined,
    );
    const afterLock = useOrganizeStore.getState();
    expect(afterLock.mergedUnknown).toEqual([]);
    expect(afterLock.activeCardKey).toBe(pendingGroupKey(9));
    const pendingSnap = afterLock.snapshots[pendingGroupKey(9)];
    expect(pendingSnap.itemIds).toEqual([11, 12, 13, 14]);
    expect(pendingSnap.checkedIds).toEqual([11, 12, 13, 14]);

    // Uncheck item 14: confirmation moves only 11-13 with fixed ids.
    useOrganizeStore.getState().toggleCardCheck(pendingGroupKey(9), 14);
    api.organizeConfirm.mockResolvedValueOnce(confirmOk([11, 12, 13]));
    api.organizeGroups.mockResolvedValue([pendingGroup(9, [14])]);
    await useOrganizeStore.getState().confirmCard(pendingGroupKey(9), "新人物");
    expect(api.organizeConfirm).toHaveBeenLastCalledWith(7, [
      {
        itemId: 11,
        char: "新人物",
        suggested: null,
        score: null,
        assetId: 111,
        contentHash: "hash11",
        state: "pending_name",
      },
      {
        itemId: 12,
        char: "新人物",
        suggested: null,
        score: null,
        assetId: 112,
        contentHash: "hash12",
        state: "pending_name",
      },
      {
        itemId: 13,
        char: "新人物",
        suggested: null,
        score: null,
        assetId: 113,
        contentHash: "hash13",
        state: "pending_name",
      },
    ]);
    const remaining = useOrganizeStore.getState().snapshots[pendingGroupKey(9)];
    expect(remaining.itemIds).toEqual([14]);
    expect(remaining.checkedIds).toEqual([]);
  });

  it("adds approved AI suggestions to a locked group only after confirmation and adopts them into the snapshot", async () => {
    const group = pendingGroup(9, [11]);
    api.organizeReview.mockResolvedValueOnce({
      groups: [],
      manual: [],
      known: [],
      unknown: [],
      uncertain: [],
    });
    api.organizeGroups.mockResolvedValueOnce([group]);
    await useOrganizeStore.getState().load();
    const key = pendingGroupKey(9);
    useOrganizeStore.getState().openCard(key);
    expect(useOrganizeStore.getState().snapshots[key].itemIds).toEqual([11]);

    api.organizeGroupAdd.mockResolvedValueOnce(pendingGroup(9, [11, 12]));
    api.organizeGroups.mockResolvedValue([
      pendingGroup(9, [11, 12]),
    ]);
    api.organizeGroupSuggestions.mockResolvedValue([]);
    const ok = await useOrganizeStore.getState().addGroupMembers(9, [12]);
    expect(ok).toBe(true);
    expect(api.organizeGroupAdd).toHaveBeenCalledWith(9, [12]);
    const snap = useOrganizeStore.getState().snapshots[key];
    expect(snap.itemIds).toEqual([11, 12]);
    expect(snap.checkedIds).toEqual([11, 12]);
  });
});

describe("daily start/continue flow and first-batch availability", () => {
  it("loads realtime unnamed count and reference status; missing reference updates before start", async () => {
    const noRound = state({
      round: null,
      unnamed_total: 5,
      reference_state: "missing",
      reference_message: "参照库尚未构建",
      can_start: true,
      ai_pending: 0,
    });
    api.organizeState.mockResolvedValueOnce(noRound);
    await useOrganizeStore.getState().load();
    expect(useOrganizeStore.getState()).toMatchObject({
      unnamedTotal: 5,
      referenceState: "missing",
      referenceMessage: "参照库尚未构建",
    });

    // After update + start the round has no pending identify work but still
    // Missing reference NEVER triggers aiBuildReference; starts directly into
    // conservative similar-face grouping and reports skipped identify cleanly.
    let clusterDone = false;
    api.organizeStart.mockResolvedValueOnce(
      state({
        ai_pending: 0,
        cluster_pending: true,
        reference_state: "missing",
        reference_usable: false,
        unnamed_total: 5,
      }),
    );
    api.organizeState.mockImplementation(async () =>
      state({
        ai_pending: 0,
        cluster_pending: !clusterDone,
        reference_state: "missing",
        reference_usable: false,
        unnamed_total: 5,
      }),
    );
    api.organizeRunAi.mockImplementationOnce(async () => {
      clusterDone = true;
      return {
        processed: 5,
        remaining: 0,
        cancelled: false,
        job_id: "j1",
        identify_skipped: true,
        identify_skipped_reason:
          "未构建可用人物参照，本次已跳过已知人物识图、仅完成相似面孔分组",
      };
    });
    api.organizeReview.mockResolvedValue({
      groups: [],
      manual: [],
      known: [],
      unknown: [{ key: "u1", items: [item(11), item(12)], similarity: 0.82 }],
      uncertain: [],
    });

    await useOrganizeStore.getState().startOrganizeFlow();
    await flush();
    await vi.waitFor(() => {
      expect(useOrganizeStore.getState().aiRunning).toBe(false);
      expect(useOrganizeStore.getState().clusterPending).toBe(false);
    });
    expect(api.aiBuildReference).not.toHaveBeenCalled();
    expect(api.organizeStart).toHaveBeenCalledTimes(1);
    expect(api.organizeRunAi).toHaveBeenCalledWith(7, 100);
    const s = useOrganizeStore.getState();
    expect(s.unknownGroups).toHaveLength(1);
    expect(s.message).toContain("相似面孔分组");
    expect(s.acting).toBe(false);
  });

  it("marks confirmed card as touched/parked when only unchecked remainder stays and auto-advances to next card", async () => {
    const reviewBefore = {
      groups: [],
      manual: [],
      known: [
        {
          char: "美杜莎",
          suggested: [{ item: item(1), score: 0.9, reason: null }],
          review: [{ item: item(2), score: 0.55, reason: "相似度偏低" }],
        },
        {
          char: "云韵",
          suggested: [{ item: item(3), score: 0.88, reason: null }],
          review: [],
        },
      ],
      unknown: [],
      uncertain: [],
    };
    const reviewAfter = {
      groups: [],
      manual: [],
      known: [
        {
          char: "美杜莎",
          suggested: [],
          review: [{ item: item(2), score: 0.55, reason: "相似度偏低" }],
        },
        {
          char: "云韵",
          suggested: [{ item: item(3), score: 0.88, reason: null }],
          review: [],
        },
      ],
      unknown: [],
      uncertain: [],
    };
    api.organizeState.mockResolvedValue(state());
    api.organizeReview
      .mockResolvedValueOnce(reviewBefore)
      .mockResolvedValue(reviewAfter);
    api.organizeConfirm.mockResolvedValueOnce({
      op_id: "op-park",
      results: [
        {
          item_id: 1,
          asset_id: 101,
          filename: "1.png",
          outcome: "archived",
          reason: null,
          feedback: "ok",
          op_id: "op-park",
        },
      ],
      archived: 1,
      conflicts: 0,
      feedback_failed: 0,
      docs_error: null,
    });

    await useOrganizeStore.getState().load();
    const medusaKey = knownCardKey("美杜莎");
    const yunKey = knownCardKey("云韵");
    useOrganizeStore.getState().openCard(medusaKey);

    await useOrganizeStore.getState().confirmCard(medusaKey);
    const s = useOrganizeStore.getState();
    expect(s.touchedCardKeys[medusaKey]).toBe(true);
    expect(s.activeCardKey).toBe(yunKey);
    expect(s.message).toContain("已搁置并后移");
  });

  it("continues an old round whose identification finished but conservative grouping is still pending", async () => {
    api.organizeState.mockResolvedValueOnce(
      state({ ai_pending: 0, cluster_pending: true }),
    );
    await useOrganizeStore.getState().load();
    expect(useOrganizeStore.getState().clusterPending).toBe(true);

    let clusterDone = false;
    api.organizeStart.mockResolvedValueOnce(
      state({ ai_pending: 0, cluster_pending: true }),
    );
    api.organizeState.mockImplementation(async () =>
      state({ ai_pending: 0, cluster_pending: !clusterDone }),
    );
    api.organizeRunAi.mockImplementationOnce(async () => {
      clusterDone = true;
      return { processed: 1, remaining: 0, cancelled: false, job_id: "j2" };
    });
    api.organizeReview.mockResolvedValue({
      groups: [],
      manual: [],
      known: [],
      unknown: [{ key: "u1", items: [item(11), item(12)], similarity: 0.82 }],
      uncertain: [],
    });

    await useOrganizeStore.getState().startOrganizeFlow();
    await flush();
    await vi.waitFor(() => {
      expect(useOrganizeStore.getState().aiRunning).toBe(false);
      expect(useOrganizeStore.getState().clusterPending).toBe(false);
    });
    expect(api.aiBuildReference).not.toHaveBeenCalled();
    expect(api.organizeRunAi).toHaveBeenCalledTimes(1);
    expect(api.organizeRunAi).toHaveBeenCalledWith(7, 100);
  });

  it("stops looping when a batch makes no progress instead of looping forever", async () => {
    api.organizeState.mockResolvedValue(
      state({ ai_pending: 2, cluster_pending: false }),
    );
    await useOrganizeStore.getState().load();
    api.organizeStart.mockResolvedValueOnce(
      state({ ai_pending: 2, cluster_pending: false }),
    );
    api.organizeRunAi.mockResolvedValueOnce({
      processed: 0,
      remaining: 2,
      cancelled: false,
      job_id: "j3",
    });
    await useOrganizeStore.getState().startOrganizeFlow();
    await settle();
    expect(api.aiBuildReference).not.toHaveBeenCalled();
    expect(api.organizeRunAi).toHaveBeenCalledTimes(1);
    expect(useOrganizeStore.getState().aiRunning).toBe(false);
    expect(useOrganizeStore.getState().aiRemaining).toBe(2);
  });

  it("publishes first-batch cards while later batches are still running", async () => {
    const first = deferred<{
      processed: number;
      remaining: number;
      cancelled: boolean;
      job_id: string;
    }>();
    const second = deferred<{
      processed: number;
      remaining: number;
      cancelled: boolean;
      job_id: string;
    }>();
    await useOrganizeStore.getState().load();
    api.organizeState.mockResolvedValue(state({ ai_pending: 1 }));
    api.organizeReview.mockResolvedValue(knownReview());
    api.organizeRunAi
      .mockReturnValueOnce(first.promise)
      .mockReturnValueOnce(second.promise);

    const running = useOrganizeStore.getState().startAiLoop();
    expect(api.organizeRunAi).toHaveBeenCalledTimes(1);
    first.resolve({ processed: 1, remaining: 1, cancelled: false, job_id: "a" });
    await vi.waitFor(() => {
      expect(api.organizeRunAi).toHaveBeenCalledTimes(2);
    });
    const s = useOrganizeStore.getState();
    expect(s.aiRunning).toBe(true);
    expect(s.aiRemaining).toBe(1);
    expect(s.knownCards).toHaveLength(1);
    expect(s.knownCards[0].suggested).toHaveLength(2);
    second.resolve({ processed: 1, remaining: 0, cancelled: false, job_id: "b" });
    await running;
    expect(useOrganizeStore.getState().aiRunning).toBe(false);
    expect(useOrganizeStore.getState().knownCards).toHaveLength(1);
  });
});

it("keeps a frozen known-card snapshot on one page up to 100 and confirms every checked item in the whole range", async () => {
  const extra = Array.from({ length: 120 }, (_, i) => item(i + 4));
  api.organizeReview.mockResolvedValue(knownReview(extra));
  const store = useOrganizeStore.getState;
  await store().load();
  const key = knownCardKey("美杜莎");
  const first = store().openCard(key)!;
  expect(first.entries).toHaveLength(123);
  expect(first.itemIds).toHaveLength(123);
  // Only the initially loaded page (100) gets default suggestion checks;
  // the remaining 23 items are never silently added.
  expect(first.checkedIds).toEqual(first.entries.slice(0, 100).map((e) => e.item.id));
  expect("batches" in first).toBe(false);

  // Explicitly selecting the loaded/whole range covers items past 100.
  store().setCardChecked(key, first.itemIds.slice(100), true);
  expect(store().snapshots[key].checkedIds).toHaveLength(123);
  const removed = [first.itemIds[0], first.itemIds[105], first.itemIds[122]];
  store().setCardChecked(key, removed, false);
  const expected = store().snapshots[key].checkedIds;
  expect(expected).toHaveLength(120);
  expect(expected).not.toContain(first.itemIds[105]);
  expect(new Set(expected).size).toBe(expected.length);

  api.organizeConfirm.mockResolvedValueOnce(confirmOk(expected));
  api.organizeReview.mockResolvedValue(
    knownReview([...extra, item(200)], expected),
  );
  await store().confirmCard(key);
  expect(
    api.organizeConfirm.mock.calls[0][1].map((e: { itemId: number }) => e.itemId),
  ).toEqual(expected);

  // Results arriving during review stay outside the frozen snapshot until adopted.
  const after = store().snapshots[key];
  expect(after.itemIds).not.toContain(200);
  expect(after.checkedIds).not.toContain(200);
  store().adoptNewItems(key);
  expect(store().snapshots[key].itemIds).toContain(200);
  expect(store().snapshots[key].checkedIds).toContain(200);
});

it("pre-checks all suggested candidates when the frozen range is 100 or fewer and stops at 100 (12/13/99/100/101 boundary)", async () => {
  for (const total of [12, 13, 99, 100, 101]) {
    // All suggested, no review item: 2 base suggested + (total - 2) extra.
    const extra = Array.from({ length: total - 2 }, (_, i) => item(i + 4));
    api.organizeReview.mockResolvedValue(knownReview(extra, [3]));
    const store = useOrganizeStore.getState;
    store().reset();
    await store().load();
    const key = knownCardKey("美杜莎");
    const snap = store().openCard(key)!;
    expect(snap.entries).toHaveLength(total);
    expect(snap.itemIds).toHaveLength(total);
    expect(snap.checkedIds).toHaveLength(Math.min(total, 100));
    expect(snap.checkedIds).toEqual(snap.itemIds.slice(0, Math.min(total, 100)));
  }
});
