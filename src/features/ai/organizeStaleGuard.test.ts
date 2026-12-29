import { beforeEach, describe, expect, it, vi } from "vitest";
import type {
  OrganizeGroupDto,
  OrganizeItemDto,
  OrganizeReviewResult,
} from "@/lib/ipc";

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
import { knownCardKey } from "./organizeCards";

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

function roundOf(id: number) {
  return {
    id,
    root_id: 1,
    title: `轮次 ${id}`,
    status: "active",
    created_at: 1,
    updated_at: 1,
    total: 2,
    active: true,
  };
}

function stateOf(
  roundId: number | null,
  over: Record<string, unknown> = {},
) {
  const round = roundId === null ? null : roundOf(roundId);
  return {
    round,
    counts: {
      archived: 0,
      pending_name: 0,
      deferred: 0,
      conflict: 0,
      unprocessed: round ? 2 : 0,
    },
    reviewed: 0,
    new_since_start: 0,
    docs_saved_at: null,
    docs_error: null,
    can_start: roundId === null,
    feedback_pending: 0,
    ai_pending: 0,
    unnamed_total: roundId === null ? 5 : 2,
    reference_state: "ready",
    reference_message: null,
    cluster_pending: false,
    ...over,
  };
}

function item(id: number, char: string): OrganizeItemDto {
  return {
    id,
    asset_id: 1000 + id,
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
    candidates: [{ char, score: 0.9 }],
    rejected_candidates: [],
  };
}

function reviewFor(char: string, id: number): OrganizeReviewResult {
  return {
    groups: [],
    manual: [],
    known: [
      {
        char,
        suggested: [{ item: item(id, char), score: 0.9, reason: null }],
        review: [],
      },
    ],
    unknown: [],
    uncertain: [],
  };
}

function pendingGroup(id: number, itemId: number): OrganizeGroupDto {
  return {
    id,
    label: "",
    target_char: null,
    status: "open",
    origin: "manual",
    items: [
      {
        ...item(itemId, "待命名"),
        state: "pending_name",
        locked: true,
      },
    ],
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
      asset_id: 1000 + id,
      filename: `${id}.png`,
      outcome: "archived",
      reason: null,
      feedback: "ok",
      op_id: "op-1",
    })),
  };
}

function charDto(name: string) {
  return {
    name,
    count: 1,
    display_name: "",
    source: "",
    author: "",
    rating: 0,
    note: "",
    cover_hash: null,
    favorite_count: 0,
  };
}

beforeEach(() => {
  vi.clearAllMocks();
  api.organizeState.mockResolvedValue(stateOf(7));
  api.organizeReview.mockResolvedValue({
    groups: [],
    manual: [],
    known: [],
    unknown: [],
    uncertain: [],
  } satisfies OrganizeReviewResult);
  api.organizeGroups.mockResolvedValue([]);
  api.organizeList.mockResolvedValue({ items: [], total: 0 });
  api.charactersList.mockResolvedValue({ characters: [], unnamed: 0 });
  api.organizeStart.mockResolvedValue(stateOf(7));
  api.organizeConfirm.mockResolvedValue(confirmOk([]));
  api.organizeRunAi.mockResolvedValue({
    processed: 0,
    remaining: 0,
    cancelled: false,
    job_id: "j",
  });
  useUiStore.setState({ job: null });
  useOrganizeStore.getState().reset();
});

describe("library generation guards", () => {
  it("drops an old-library load that resolves after reset + new library load", async () => {
    const reviewA = deferred<OrganizeReviewResult>();
    const groupsA = deferred<OrganizeGroupDto[]>();
    api.organizeState.mockReset();
    api.organizeState
      .mockResolvedValueOnce(stateOf(11)) // A library
      .mockResolvedValue(stateOf(22)); // B library
    api.charactersList.mockReset();
    api.charactersList
      .mockResolvedValueOnce({ characters: [charDto("Alice")], unnamed: 0 })
      .mockResolvedValue({ characters: [charDto("Bob")], unnamed: 0 });
    let reviewCalls = 0;
    api.organizeReview.mockImplementation(() => {
      reviewCalls++;
      return reviewCalls === 1
        ? reviewA.promise
        : Promise.resolve(reviewFor("Bob", 21));
    });
    let groupCalls = 0;
    api.organizeGroups.mockImplementation(() => {
      groupCalls++;
      return groupCalls === 1
        ? groupsA.promise
        : Promise.resolve([] satisfies OrganizeGroupDto[]);
    });

    const loadA = useOrganizeStore.getState().load();
    await vi.waitFor(() => {
      expect(api.organizeReview).toHaveBeenCalledTimes(1);
    });
    expect(api.organizeReview).toHaveBeenCalledWith(11, 60);

    useOrganizeStore.getState().reset();
    await useOrganizeStore.getState().load();
    expect(useOrganizeStore.getState().state?.round?.id).toBe(22);
    const keyB = knownCardKey("Bob");
    useOrganizeStore.getState().openCard(keyB);
    expect(useOrganizeStore.getState().snapshots[keyB].itemIds).toEqual([21]);

    const stateCallsBefore = api.organizeState.mock.calls.length;
    const reviewCallsBefore = api.organizeReview.mock.calls.length;
    const list300Before = api.organizeList.mock.calls.filter(
      (c) => (c[0] as { limit?: number } | undefined)?.limit === 300,
    ).length;
    expect(list300Before).toBeGreaterThanOrEqual(1);

    // The old library's hanging response finally arrives.
    reviewA.resolve(reviewFor("Alice", 11));
    groupsA.resolve([pendingGroup(77, 41)]);
    await loadA;
    await flush();

    const s = useOrganizeStore.getState();
    expect(s.state?.round?.id).toBe(22);
    expect(s.knownCards.map((c) => c.char)).toEqual(["Bob"]);
    expect(s.groups).toEqual([]);
    expect(s.chars.map((c) => c.name)).toEqual(["Bob"]);
    expect(Object.keys(s.snapshots)).toEqual([keyB]);
    expect(s.snapshots[keyB].itemIds).toEqual([21]);
    expect(s.activeCardKey).toBe(keyB);
    expect(s.loading).toBe(false);
    expect(s.error).toBeNull();
    // The stale load must not reload lists or trigger any further reads.
    expect(api.organizeState.mock.calls.length).toBe(stateCallsBefore);
    expect(api.organizeReview.mock.calls.length).toBe(reviewCallsBefore);
    expect(
      api.organizeList.mock.calls.filter(
        (c) => (c[0] as { limit?: number } | undefined)?.limit === 300,
      ).length,
    ).toBe(list300Before);
  });

  it("drops stale loadReview and loadGroups responses after reset", async () => {
    api.organizeState.mockReset();
    api.organizeReview.mockReset();
    api.organizeGroups.mockReset();

    // A library (round 11) is loaded.
    api.organizeState.mockResolvedValueOnce(stateOf(11));
    api.organizeReview.mockResolvedValueOnce(reviewFor("Alice", 11));
    api.organizeGroups.mockResolvedValueOnce([]);
    await useOrganizeStore.getState().load();
    expect(useOrganizeStore.getState().state?.round?.id).toBe(11);

    const oldReview = deferred<OrganizeReviewResult>();
    api.organizeReview.mockImplementationOnce(() => oldReview.promise);
    const lr = useOrganizeStore.getState().loadReview();
    await vi.waitFor(() => {
      expect(api.organizeReview).toHaveBeenLastCalledWith(11, 60);
    });

    // Switch to B (round 22) while A's review request is still pending.
    useOrganizeStore.getState().reset();
    api.organizeState.mockResolvedValue(stateOf(22));
    api.organizeReview.mockResolvedValue(reviewFor("Bob", 21));
    api.organizeGroups.mockResolvedValue([]);
    await useOrganizeStore.getState().load();
    const keyB = knownCardKey("Bob");
    useOrganizeStore.getState().openCard(keyB);

    oldReview.resolve(reviewFor("Alice", 11));
    await lr;
    await flush();
    let s = useOrganizeStore.getState();
    expect(s.state?.round?.id).toBe(22);
    expect(s.knownCards.map((c) => c.char)).toEqual(["Bob"]);
    expect(Object.keys(s.snapshots)).toEqual([keyB]);

    // loadGroups for B hangs; reset to C (round 33) then resolve B's groups.
    const oldGroups = deferred<OrganizeGroupDto[]>();
    api.organizeGroups.mockImplementationOnce(() => oldGroups.promise);
    const lg = useOrganizeStore.getState().loadGroups();
    await vi.waitFor(() => {
      expect(api.organizeGroups).toHaveBeenLastCalledWith(22);
    });
    useOrganizeStore.getState().reset();
    api.organizeState.mockResolvedValue(stateOf(33));
    api.organizeReview.mockResolvedValue(reviewFor("Carol", 31));
    api.organizeGroups.mockResolvedValue([]);
    await useOrganizeStore.getState().load();
    const keyC = knownCardKey("Carol");
    useOrganizeStore.getState().openCard(keyC);

    oldGroups.resolve([pendingGroup(88, 41)]);
    await lg;
    await flush();
    s = useOrganizeStore.getState();
    expect(s.state?.round?.id).toBe(33);
    expect(s.knownCards.map((c) => c.char)).toEqual(["Carol"]);
    expect(s.groups).toEqual([]);
    expect(Object.keys(s.snapshots)).toEqual([keyC]);
  });

  it("prevents an earlier same-round refresh from overwriting a newer refresh", async () => {
    const oldReview = deferred<OrganizeReviewResult>();
    api.organizeState.mockReset();
    api.organizeReview.mockReset();
    api.organizeGroups.mockReset();
    let stateCalls = 0;
    api.organizeState.mockImplementation(async () => {
      stateCalls++;
      return stateCalls === 1
        ? stateOf(7, { unnamed_total: 4 })
        : stateOf(7, { unnamed_total: 9 });
    });
    let reviewCalls = 0;
    api.organizeReview.mockImplementation(() => {
      reviewCalls++;
      return reviewCalls === 1
        ? oldReview.promise
        : Promise.resolve(reviewFor("Bob", 21));
    });
    api.organizeGroups.mockResolvedValue([]);

    const pOld = useOrganizeStore.getState().refreshLight();
    await vi.waitFor(() => {
      expect(api.organizeReview).toHaveBeenCalledTimes(1);
    });
    const pNew = useOrganizeStore.getState().refreshLight();
    await pNew;
    expect(useOrganizeStore.getState().unnamedTotal).toBe(9);
    expect(useOrganizeStore.getState().knownCards.map((c) => c.char)).toEqual([
      "Bob",
    ]);

    oldReview.resolve(reviewFor("Alice", 11));
    await pOld;
    await flush();
    const s = useOrganizeStore.getState();
    expect(s.unnamedTotal).toBe(9);
    expect(s.knownCards.map((c) => c.char)).toEqual(["Bob"]);
    expect(s.review.known?.[0]?.char).toBe("Bob");
  });

  it("resets startOrganizeFlow midway so old-library steps never start work in the new library", async () => {
    // Variant 1: stale reference does NOT call aiBuildReference; reset while organize_start is pending.
    api.organizeState.mockReset();
    api.organizeState
      .mockResolvedValueOnce(
        stateOf(null, {
          reference_state: "stale",
          reference_message: "参照库已过期",
        }),
      )
      .mockResolvedValue(stateOf(22, { ai_pending: 2, cluster_pending: true }));
    api.organizeReview.mockReset();
    api.organizeReview.mockResolvedValue(reviewFor("Bob", 21));
    api.organizeGroups.mockReset();
    api.organizeGroups.mockResolvedValue([]);
    await useOrganizeStore.getState().load();
    expect(useOrganizeStore.getState().referenceState).toBe("stale");

    const start1 = deferred<ReturnType<typeof stateOf>>();
    api.organizeStart.mockReset();
    api.organizeStart.mockReturnValueOnce(start1.promise);
    api.organizeRunAi.mockReset();
    api.organizeRunAi.mockResolvedValue({
      processed: 1,
      remaining: 0,
      cancelled: false,
      job_id: "stale",
    });

    const flow = useOrganizeStore.getState().startOrganizeFlow();
    await vi.waitFor(() => {
      expect(api.organizeStart).toHaveBeenCalledTimes(1);
    });
    expect(api.aiBuildReference).not.toHaveBeenCalled();
    useOrganizeStore.getState().reset();
    await useOrganizeStore.getState().load();
    const keyB = knownCardKey("Bob");
    useOrganizeStore.getState().openCard(keyB);
    const stateCallsBefore = api.organizeState.mock.calls.length;

    start1.resolve(stateOf(11, { ai_pending: 2, cluster_pending: true }));
    await flow;
    await flush();
    let s = useOrganizeStore.getState();
    expect(api.organizeRunAi).not.toHaveBeenCalled();
    expect(api.organizeState.mock.calls.length).toBe(stateCallsBefore);
    expect(s.state?.round?.id).toBe(22);
    expect(s.knownCards.map((c) => c.char)).toEqual(["Bob"]);
    expect(Object.keys(s.snapshots)).toEqual([keyB]);
    expect(s.acting).toBe(false);
    expect(s.aiRunning).toBe(false);
    expect(s.message).toBeNull();

    // Variant 2: reset while organize_start itself is pending.
    useOrganizeStore.getState().reset();
    api.organizeState.mockReset();
    api.organizeState
      .mockResolvedValueOnce(stateOf(null, { unnamed_total: 5 }))
      .mockResolvedValue(stateOf(33, { ai_pending: 1, cluster_pending: true }));
    api.organizeReview.mockReset();
    api.organizeReview.mockResolvedValue(reviewFor("Carol", 31));
    api.charactersList.mockReset();
    api.charactersList.mockResolvedValue({ characters: [], unnamed: 0 });
    api.organizeList.mockResolvedValue({ items: [], total: 0 });
    await useOrganizeStore.getState().load();

    const start = deferred<ReturnType<typeof stateOf>>();
    api.organizeStart.mockReset();
    api.organizeStart.mockReturnValueOnce(start.promise);
    api.organizeRunAi.mockReset();
    const flow2 = useOrganizeStore.getState().startOrganizeFlow();
    await vi.waitFor(() => {
      expect(api.organizeStart).toHaveBeenCalledTimes(1);
    });
    useOrganizeStore.getState().reset();
    await useOrganizeStore.getState().load();
    const keyC = knownCardKey("Carol");
    useOrganizeStore.getState().openCard(keyC);
    const stateCalls2 = api.organizeState.mock.calls.length;
    const reviewCalls2 = api.organizeReview.mock.calls.length;

    start.resolve(stateOf(11, { ai_pending: 2, cluster_pending: true }));
    await flow2;
    await flush();
    s = useOrganizeStore.getState();
    expect(api.organizeRunAi).not.toHaveBeenCalled();
    expect(api.organizeState.mock.calls.length).toBe(stateCalls2);
    expect(api.organizeReview.mock.calls.length).toBe(reviewCalls2);
    expect(s.state?.round?.id).toBe(33);
    expect(s.knownCards.map((c) => c.char)).toEqual(["Carol"]);
    expect(Object.keys(s.snapshots)).toEqual([keyC]);
    expect(s.acting).toBe(false);
    expect(s.aiRunning).toBe(false);
  });

  it("drops a stale write action result and its follow-up refresh after reset", async () => {
    api.organizeState.mockReset();
    api.organizeState
      .mockResolvedValueOnce(stateOf(11))
      .mockResolvedValue(stateOf(22));
    api.organizeReview.mockReset();
    api.organizeReview
      .mockResolvedValueOnce(reviewFor("Alice", 11))
      .mockResolvedValue(reviewFor("Bob", 21));
    api.organizeGroups.mockReset();
    api.organizeGroups.mockResolvedValue([]);
    api.charactersList.mockReset();
    api.charactersList.mockResolvedValue({ characters: [], unnamed: 0 });
    api.organizeList.mockResolvedValue({ items: [], total: 0 });

    await useOrganizeStore.getState().load();
    const keyA = knownCardKey("Alice");
    useOrganizeStore.getState().openCard(keyA);

    const confirm = deferred<ReturnType<typeof confirmOk>>();
    api.organizeConfirm.mockReturnValueOnce(confirm.promise);
    const pending = useOrganizeStore.getState().confirmCard(keyA);
    await vi.waitFor(() => {
      expect(api.organizeConfirm).toHaveBeenCalledTimes(1);
    });

    useOrganizeStore.getState().reset();
    await useOrganizeStore.getState().load();
    const keyB = knownCardKey("Bob");
    useOrganizeStore.getState().openCard(keyB);
    const stateCallsBefore = api.organizeState.mock.calls.length;
    const reviewCallsBefore = api.organizeReview.mock.calls.length;

    confirm.resolve(confirmOk([11]));
    const res = await pending;
    await flush();
    const s = useOrganizeStore.getState();
    expect(res).toBeNull();
    expect(api.organizeState.mock.calls.length).toBe(stateCallsBefore);
    expect(api.organizeReview.mock.calls.length).toBe(reviewCallsBefore);
    expect(s.state?.round?.id).toBe(22);
    expect(s.knownCards.map((c) => c.char)).toEqual(["Bob"]);
    expect(Object.keys(s.snapshots)).toEqual([keyB]);
    expect(s.activeCardKey).toBe(keyB);
    expect(s.acting).toBe(false);
    expect(s.message).toBeNull();
    expect(s.error).toBeNull();
  });

  it("stops a stale background AI loop from refreshing or setting messages in the new library", async () => {
    api.organizeState.mockReset();
    api.organizeState
      .mockResolvedValueOnce(stateOf(11, { ai_pending: 1 }))
      .mockResolvedValue(stateOf(22));
    api.organizeReview.mockReset();
    api.organizeReview
      .mockResolvedValueOnce(reviewFor("Alice", 11))
      .mockResolvedValue(reviewFor("Bob", 21));
    api.organizeGroups.mockReset();
    api.organizeGroups.mockResolvedValue([]);
    await useOrganizeStore.getState().load();

    const run = deferred<{
      processed: number;
      remaining: number;
      cancelled: boolean;
      job_id: string;
    }>();
    api.organizeRunAi.mockReturnValueOnce(run.promise);
    const loop = useOrganizeStore.getState().startAiLoop();
    expect(api.organizeRunAi).toHaveBeenCalledWith(11, 100);

    useOrganizeStore.getState().reset();
    await useOrganizeStore.getState().load();
    const keyB = knownCardKey("Bob");
    useOrganizeStore.getState().openCard(keyB);
    const stateCallsBefore = api.organizeState.mock.calls.length;

    run.resolve({ processed: 1, remaining: 0, cancelled: false, job_id: "old" });
    await loop;
    await flush();
    const s = useOrganizeStore.getState();
    expect(api.organizeState.mock.calls.length).toBe(stateCallsBefore);
    expect(s.state?.round?.id).toBe(22);
    expect(s.knownCards.map((c) => c.char)).toEqual(["Bob"]);
    expect(Object.keys(s.snapshots)).toEqual([keyB]);
    expect(s.aiRunning).toBe(false);
    expect(s.aiStopping).toBe(false);
    expect(s.message).toBeNull();
  });
});
