import { describe, expect, it } from "vitest";
import type {
  OrganizeGroupDto,
  OrganizeItemDto,
  OrganizeKnownCard,
  OrganizeUnknownGroup,
} from "@/lib/ipc";
import {
  buildCardQueue,
  collectLiveItemIds,
  entriesForKnownCard,
  knownCardKey,
  liveEntriesForQueueEntry,
  makeSnapshot,
  newEntriesForSnapshot,
  normalizeReview,
  pendingGroupKey,
  planMergeUnknownGroups,
  primaryActionInfo,
  reconcileMergedGroups,
  reconcileSnapshots,
  unknownGroupKey,
  type MergedUnknownGroup,
} from "./organizeCards";
import { calibrationVerdict } from "./aiEffect";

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

function knownCard(char = "美杜莎"): OrganizeKnownCard {
  return {
    char,
    suggested: [
      { item: item(1), score: 0.9, reason: null },
      { item: item(2), score: 0.86, reason: null },
    ],
    review: [{ item: item(3), score: 0.52, reason: "分数接近" }],
  };
}

function unknownGroup(key: string, ids: number[]): OrganizeUnknownGroup {
  return {
    key,
    items: ids.map((id) => item(id)),
    similarity: 0.8,
  };
}

function pendingGroup(id: number, ids: number[]): OrganizeGroupDto {
  return {
    id,
    label: "",
    target_char: null,
    status: "open",
    origin: "manual",
    items: ids.map((i) => item(i, { state: "pending_name", locked: true })),
  };
}

describe("normalizeReview", () => {
  it("uses structured known/unknown/uncertain cards when present", () => {
    const norm = normalizeReview({
      groups: [],
      manual: [],
      known: [knownCard()],
      unknown: [unknownGroup("u1", [11, 12])],
      uncertain: [item(20)],
    });
    expect(norm.known).toHaveLength(1);
    expect(norm.unknown[0].key).toBe("u1");
    expect(norm.uncertain.map((i) => i.id)).toEqual([20]);
  });

  it("derives equivalent cards from legacy groups and manual items", () => {
    const norm = normalizeReview({
      groups: [
        {
          key: "char:美杜莎",
          source: "candidate",
          suggestion_key: "char:美杜莎",
          suggested_char: "美杜莎",
          avg_score: 0.88,
          min_score: 0.84,
          items: [item(1), item(2)],
        },
        {
          key: "cluster:abc",
          source: "cluster",
          suggestion_key: "cluster:abc",
          suggested_char: null,
          avg_score: 0.5,
          min_score: 0.7,
          items: [item(11), item(12)],
        },
        {
          key: "single:9:A",
          source: "single",
          suggestion_key: "char:A",
          suggested_char: "A",
          avg_score: 0.55,
          min_score: 0.55,
          items: [item(9)],
        },
        {
          key: "single:10:B",
          source: "single",
          suggestion_key: "char:B",
          suggested_char: "B",
          avg_score: 0.38,
          min_score: 0.38,
          items: [item(10)],
        },
      ],
      manual: [item(30)],
    });
    expect(norm.known.find((c) => c.char === "美杜莎")?.suggested).toHaveLength(2);
    const mid = norm.known.find((c) => c.char === "A");
    expect(mid?.review).toHaveLength(1);
    // Scores below the 0.45 floor are released from known cards into uncertain.
    expect(norm.known.find((c) => c.char === "B")).toBeUndefined();
    expect(norm.unknown[0].key).toBe("cluster:abc");
    expect(norm.unknown[0].items).toHaveLength(2);
    expect(norm.uncertain.map((i) => i.id)).toEqual([10, 30]);
  });
});

describe("card queue and freeze semantics", () => {
  it("builds known / unknown / pending / uncertain cards and excludes consumed unknown items", () => {
    const queue = buildCardQueue({
      known: [knownCard()],
      unknown: [unknownGroup("u1", [11, 12])],
      uncertain: [item(20)],
      mergedUnknown: [],
      consumedUnknownItems: {},
      groups: [pendingGroup(5, [31, 32])],
      snapshots: {},
    });
    expect(queue.map((q) => q.kind)).toEqual([
      "known",
      "unknown",
      "pending",
      "uncertain",
    ]);
    expect(queue[0]).toMatchObject({ key: knownCardKey("美杜莎"), count: 3 });
    expect(queue[1].key).toBe(unknownGroupKey("u1"));

    const consumed = buildCardQueue({
      known: [],
      unknown: [unknownGroup("u1", [11, 12])],
      uncertain: [],
      mergedUnknown: [],
      consumedUnknownItems: { u1: [11] },
      groups: [],
      snapshots: {},
    });
    expect(consumed).toHaveLength(1);
    expect(consumed[0].unknown?.items.map((i) => i.id)).toEqual([12]);
  });

  it("pre-checks reliable suggested candidates and locked groups, not review or unknown items", () => {
    const knownEntry = {
      key: knownCardKey("美杜莎"),
      kind: "known" as const,
      title: "美杜莎",
      char: "美杜莎",
      count: 3,
      known: knownCard(),
    };
    const snap = makeSnapshot(knownEntry, 7, 1000);
    expect(snap.roundId).toBe(7);
    expect(snap.itemIds).toEqual([1, 2, 3]);
    expect(snap.assetIds).toEqual([101, 102, 103]);
    expect(snap.checkedIds).toEqual([1, 2]);

    const unknownEntry = {
      key: unknownGroupKey("u1"),
      kind: "unknown" as const,
      title: "未知组",
      char: null,
      count: 2,
      unknown: unknownGroup("u1", [11, 12]),
    };
    expect(makeSnapshot(unknownEntry, 7, 1000).checkedIds).toEqual([]);

    const pendingEntry = {
      key: pendingGroupKey(5),
      kind: "pending" as const,
      title: "待命名组",
      char: null,
      count: 2,
      pending: pendingGroup(5, [31, 32]),
    };
    expect(makeSnapshot(pendingEntry, 7, 1000).checkedIds).toEqual([31, 32]);
  });

  it("keeps frozen snapshot items out of other cards and counts new arrivals separately", () => {
    const first = buildCardQueue({
      known: [knownCard()],
      unknown: [unknownGroup("u1", [11, 12])],
      uncertain: [],
      mergedUnknown: [],
      consumedUnknownItems: {},
      groups: [],
      snapshots: {},
    });
    const snap = makeSnapshot(first[0], 7, 1);
    // Backend reports a new suggested item 4 for the same known person.
    const updatedCard: OrganizeKnownCard = {
      ...knownCard(),
      suggested: [...knownCard().suggested, { item: item(4), score: 0.93, reason: null }],
    };
    const queue = buildCardQueue({
      known: [updatedCard],
      unknown: [unknownGroup("u1", [11, 12])],
      uncertain: [],
      mergedUnknown: [],
      consumedUnknownItems: {},
      groups: [],
      snapshots: { [snap.key]: snap },
    });
    const live = entriesForKnownCard(queue[0].known!);
    expect(newEntriesForSnapshot(snap, live).map((e) => e.item.id)).toEqual([4]);
    expect(snap.itemIds).toEqual([1, 2, 3]);

    // If a backend regroup renames a live card, frozen items stay only in the
    // orphan snapshot instead of appearing twice.
    const regrouped = buildCardQueue({
      known: [],
      unknown: [unknownGroup("u2", [11, 12, 13])],
      uncertain: [],
      mergedUnknown: [],
      consumedUnknownItems: {},
      groups: [],
      snapshots: {
        [unknownGroupKey("u1")]: makeSnapshot(first[1], 7, 1),
      },
    });
    const liveUnknown = regrouped.find((q) => q.key === unknownGroupKey("u2"));
    expect(liveUnknown?.unknown?.items.map((i) => i.id)).toEqual([13]);
    const orphan = regrouped.find((q) => q.key === unknownGroupKey("u1"));
    expect(orphan?.orphan).toBe(true);
    expect(orphan?.count).toBe(2);
    expect(
      liveEntriesForQueueEntry(orphan!).map((e) => e.item.id),
    ).toEqual([]);
  });

  it("reconciles snapshots against the matching pool and preserves only live checks", () => {
    const knownSnap = makeSnapshot(
      {
        key: knownCardKey("美杜莎"),
        kind: "known",
        title: "美杜莎",
        char: "美杜莎",
        count: 3,
        known: knownCard(),
      },
      7,
      1,
    );
    const pendingSnap = makeSnapshot(
      {
        key: pendingGroupKey(5),
        kind: "pending",
        title: "待命名组",
        char: null,
        count: 2,
        pending: pendingGroup(5, [31, 32]),
      },
      7,
      1,
    );
    const live = collectLiveItemIds({
      known: [knownCard()],
      unknown: [],
      uncertain: [],
      groups: [pendingGroup(5, [31, 32])],
    });
    expect([...live.review].sort()).toEqual([1, 2, 3]);
    expect([...live.pending].sort()).toEqual([31, 32]);

    const next = reconcileSnapshots(
      {
        [knownSnap.key]: knownSnap,
        [pendingSnap.key]: pendingSnap,
        "known:gone": {
          ...knownSnap,
          key: "known:gone",
          entries: knownSnap.entries.filter((e) => e.item.id === 1),
          itemIds: [1],
          assetIds: [101],
          checkedIds: [1],
        },
      },
      { review: new Set([2, 3]), pending: new Set([32]) },
    );
    expect(next[knownSnap.key].itemIds).toEqual([2, 3]);
    expect(next[knownSnap.key].checkedIds).toEqual([2]);
    expect(next[pendingSnap.key].itemIds).toEqual([32]);
    expect(next[pendingSnap.key].checkedIds).toEqual([32]);
    expect(Object.keys(next)).toHaveLength(2);

    // Known-card membership is per person: a rejected image that moves to the
    // separate uncertain list must leave this person's frozen card.
    const byChar = reconcileSnapshots(
      { [knownSnap.key]: knownSnap },
      {
        review: new Set([1, 2, 3]),
        pending: new Set(),
        knownByChar: { 美杜莎: new Set([2]) },
      },
    );
    expect(byChar[knownSnap.key].itemIds).toEqual([2]);
    expect(byChar[knownSnap.key].checkedIds).toEqual([2]);
  });

  it("plans merging unknown groups and keeps consumed items tied to the merged result", () => {
    const queue = buildCardQueue({
      known: [],
      unknown: [
        unknownGroup("u1", [11, 12]),
        unknownGroup("u2", [13, 14]),
      ],
      uncertain: [],
      mergedUnknown: [],
      consumedUnknownItems: {},
      groups: [],
      snapshots: {},
    });
    const plan = planMergeUnknownGroups(queue, []);
    expect(plan?.merged.key).toBe("merged:u1+u2");
    expect(plan?.merged.items.map((i) => i.id)).toEqual([11, 12, 13, 14]);
    expect(plan?.merged.sourceKeys).toEqual(["u1", "u2"]);
    expect(plan?.consumedAdd).toEqual({ u1: [11, 12], u2: [13, 14] });

    // Merging an existing merged card with a third group reports the old key
    // as removed and folds its source keys into the new merged group.
    const existing: MergedUnknownGroup = {
      key: "merged:u1+u2",
      items: [item(11), item(12), item(13), item(14)],
      similarity: null,
      sourceKeys: ["u1", "u2"],
    };
    const more = buildCardQueue({
      known: [],
      unknown: [unknownGroup("u3", [15, 16])],
      uncertain: [],
      mergedUnknown: [existing],
      consumedUnknownItems: { u1: [11, 12], u2: [13, 14] },
      groups: [],
      snapshots: {},
    });
    const plan2 = planMergeUnknownGroups(more, [existing]);
    expect(plan2?.merged.key).toBe("merged:u1+u2+u3");
    expect(plan2?.removedMergedKeys).toEqual(["merged:u1+u2"]);
    expect(plan2?.merged.items).toHaveLength(6);
  });

  it("drops merged groups and consumed entries once items leave the review pool", () => {
    const merged: MergedUnknownGroup[] = [
      {
        key: "merged:u1+u2",
        items: [item(11), item(12), item(13)],
        similarity: null,
        sourceKeys: ["u1", "u2"],
      },
    ];
    const rec = reconcileMergedGroups(
      merged,
      { u1: [11, 12], u2: [13] },
      new Set([13]),
    );
    expect(rec.merged[0].items.map((i) => i.id)).toEqual([13]);
    expect(rec.consumed).toEqual({ u2: [13] });

    const empty = reconcileMergedGroups(merged, { u1: [11] }, new Set());
    expect(empty.merged).toEqual([]);
    expect(empty.consumed).toEqual({});
  });
  it("sinks touched known cards whose remaining items are all unchecked/parked", () => {
    const parkedKnown: OrganizeKnownCard = {
      char: "美杜莎",
      suggested: [],
      review: [
        { item: item(1), score: 0.52, reason: "相似度低" },
        { item: item(2), score: 0.49, reason: "相似度低" },
      ],
    };
    const freshKnown: OrganizeKnownCard = {
      char: "云韵",
      suggested: [{ item: item(3), score: 0.91, reason: null }],
      review: [],
    };
    const parkedKey = knownCardKey("美杜莎");
    const snap = makeSnapshot(
      {
        key: parkedKey,
        kind: "known",
        title: "美杜莎",
        char: "美杜莎",
        count: 2,
        known: parkedKnown,
      },
      7,
      1,
    );
    const queue = buildCardQueue({
      known: [parkedKnown, freshKnown],
      unknown: [unknownGroup("u1", [11, 12])],
      uncertain: [],
      mergedUnknown: [],
      consumedUnknownItems: {},
      groups: [],
      snapshots: { [parkedKey]: snap },
      touchedCardKeys: { [parkedKey]: true },
    });
    expect(queue.map((q) => q.key)).toEqual([
      knownCardKey("云韵"),
      unknownGroupKey("u1"),
      parkedKey,
    ]);
    expect(queue[0].parked).toBe(false);
    expect(queue[2].parked).toBe(true);
  });
});

describe("primaryActionInfo", () => {
  const base = {
    hasRound: false,
    unnamedTotal: 5,
    referenceState: "ready" as const,
    aiRunning: false,
    aiStopping: false,
    aiRemaining: 0,
    busy: false,
  };

  it("offers start with count on first use", () => {
    expect(primaryActionInfo(base)).toMatchObject({
      kind: "start",
      label: "开始整理（5 张）",
      disabled: false,
    });
    expect(primaryActionInfo({ ...base, unnamedTotal: 0 })).toMatchObject({
      kind: "start",
      disabled: true,
    });
  });

  it("prefers continue on existing progress", () => {
    expect(primaryActionInfo({ ...base, hasRound: true })).toMatchObject({
      kind: "continue",
      label: "继续整理",
      disabled: false,
    });
  });

  it("never bundles reference updates: stale uses old reference and missing runs similar-face grouping", () => {
    expect(
      primaryActionInfo({ ...base, referenceState: "stale", referenceUsable: true }),
    ).toMatchObject({
      kind: "start",
      label: "开始整理（5 张）",
      disabled: false,
    });
    expect(
      primaryActionInfo({ ...base, referenceState: "missing", referenceUsable: false }),
    ).toMatchObject({
      kind: "start",
      label: "开始整理（5 张）",
      disabled: false,
    });
    expect(
      primaryActionInfo({
        ...base,
        hasRound: true,
        referenceState: "missing",
        referenceUsable: false,
      }),
    ).toMatchObject({
      kind: "continue",
      label: "继续整理（仅分组）",
      disabled: false,
    });
  });

  it("shows a single stop action while background batches run", () => {
    expect(
      primaryActionInfo({
        ...base,
        hasRound: true,
        aiRunning: true,
        aiRemaining: 12,
      }),
    ).toMatchObject({
      kind: "stop",
      label: "停止整理处理（剩余 12）",
      disabled: false,
    });
    expect(
      primaryActionInfo({
        ...base,
        hasRound: true,
        aiRunning: true,
        aiStopping: true,
      }),
    ).toMatchObject({ kind: "stop", disabled: true });
  });
});

describe("calibrationVerdict", () => {
  const calibration = (top1: number, top3: number, total = 200) => ({
    total,
    chars: 10,
    top1,
    top3,
    per_char: [],
    curve: [],
  });

  it("explains calibration is evaluation-only in plain language", () => {
    const good = calibrationVerdict(calibration(0.92, 0.97));
    expect(good.level).toBe("good");
    expect(good.title).toContain("92%");
    expect(good.detail).toContain("不移动图片");
    expect(calibrationVerdict(calibration(0.72, 0.9)).level).toBe("fair");
    expect(calibrationVerdict(calibration(0.4, 0.6)).level).toBe("weak");
    expect(calibrationVerdict(calibration(0, 0, 0)).level).toBe("empty");
  });
});
