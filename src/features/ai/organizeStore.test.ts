import { beforeEach, describe, expect, it, vi } from "vitest";

const api = vi.hoisted(() => ({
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

const round = {
  id: 1,
  root_id: 1,
  title: "本轮整理",
  status: "active",
  created_at: 1,
  updated_at: 1,
  total: 2,
  active: true,
};
const stateDto = {
  round,
  counts: { archived: 0, pending_name: 0, deferred: 0, conflict: 0, unprocessed: 2 },
  reviewed: 0,
  new_since_start: 0,
  docs_saved_at: null,
  docs_error: null,
  can_start: false,
  feedback_pending: 0,
  ai_pending: 2,
};

function item(id: number) {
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
    candidates: [{ char: "Alice", score: 0.9 }],
    rejected_candidates: [],
  };
}

beforeEach(() => {
  vi.clearAllMocks();
  api.organizeState.mockResolvedValue(stateDto);
  api.organizeReview.mockResolvedValue({ groups: [], manual: [] });
  api.organizeGroups.mockResolvedValue([]);
  api.organizeList.mockResolvedValue({ items: [], total: 0 });
  api.charactersList.mockResolvedValue({ characters: [], unnamed: 0 });
  useUiStore.setState({ job: null });
  useOrganizeStore.getState().reset();
  useOrganizeStore.setState({
    state: stateDto as never,
    review: {
      groups: [
        {
          key: "char:Alice",
          source: "candidate",
          suggestion_key: "char:Alice",
          suggested_char: "Alice",
          avg_score: 0.9,
          min_score: 0.85,
          items: [item(1), item(2)],
        },
      ],
      manual: [],
    },
    aiRemaining: 2,
  });
});

describe("organizeStore batch confirmation (A11)", () => {
  it("keeps failed items visible and reports per-item conflicts after a partial confirm", async () => {
    api.organizeConfirm.mockResolvedValue({
      op_id: "op-1",
      archived: 1,
      conflicts: 1,
      feedback_failed: 0,
      docs_error: null,
      results: [
        { item_id: 1, asset_id: 101, filename: "1.png", outcome: "archived", reason: null, feedback: "ok", op_id: "op-1" },
        { item_id: 2, asset_id: 102, filename: "2.png", outcome: "conflict", reason: "原位置已被占用", feedback: "none", op_id: "op-1" },
      ],
    });
    const group = useOrganizeStore.getState().review.groups[0];
    const res = await useOrganizeStore.getState().confirmGroup(group, "Alice");
    expect(res?.archived).toBe(1);
    expect(res?.conflicts).toBe(1);
    expect(api.organizeConfirm).toHaveBeenCalledWith(
      1,
      [
        { itemId: 1, char: "Alice", suggested: "Alice", score: 0.9 },
        { itemId: 2, char: "Alice", suggested: "Alice", score: 0.9 },
      ],
    );
    const s = useOrganizeStore.getState();
    expect(s.error).toContain("2.png：原位置已被占用");
    expect(s.message).toBeNull();
    expect(s.acting).toBe(false);
    // State/review reloaded after the batch so the UI shows the real 1 + 1 split.
    expect(api.organizeState).toHaveBeenCalled();
    expect(api.organizeReview).toHaveBeenCalled();
  });

  it("reports feedback write failure separately from a successful move", async () => {
    api.organizeConfirm.mockResolvedValue({
      op_id: "op-2",
      archived: 2,
      conflicts: 0,
      feedback_failed: 1,
      docs_error: null,
      results: [
        { item_id: 1, asset_id: 101, filename: "1.png", outcome: "archived", reason: null, feedback: "ok", op_id: "op-2" },
        { item_id: 2, asset_id: 102, filename: "2.png", outcome: "archived", reason: null, feedback: "failed", op_id: "op-2" },
      ],
    });
    const group = useOrganizeStore.getState().review.groups[0];
    await useOrganizeStore.getState().confirmGroup(group, "Alice");
    const s = useOrganizeStore.getState();
    expect(s.error).toContain("反馈写入失败");
    expect(s.error).not.toContain("未归档");
  });

  it("surfaces reject write failure without announcing success", async () => {
    api.organizeReject.mockResolvedValue({
      docs_error: null,
      results: [
        {
          item_id: 1,
          asset_id: 101,
          filename: "1.png",
          outcome: "failed",
          reason: "拒绝记录写入失败（可重试）：db locked",
          feedback: "failed",
          op_id: null,
        },
      ],
    });
    const ok = await useOrganizeStore.getState().rejectItems([
      { itemId: 1, suggestionChar: "Alice", suggestionKey: "char:Alice" },
    ]);
    expect(ok).toBe(false);
    const s = useOrganizeStore.getState();
    expect(s.error).toContain("可重试");
    expect(s.message).toBeNull();
  });

  it("runs AI batches until remaining is zero and can be stopped", async () => {
    api.organizeRunAi
      .mockResolvedValueOnce({ processed: 1, remaining: 1, cancelled: false, job_id: "j1" })
      .mockResolvedValueOnce({ processed: 1, remaining: 0, cancelled: false, job_id: "j2" });
    await useOrganizeStore.getState().startAiLoop();
    expect(api.organizeRunAi).toHaveBeenCalledTimes(2);
    expect(api.organizeRunAi).toHaveBeenNthCalledWith(1, 1, 100);
    let s = useOrganizeStore.getState();
    expect(s.aiRunning).toBe(false);

    // Stop cancels the current organize-ai job.
    useUiStore.setState({
      job: {
        id: "job-7",
        kind: "organize-ai",
        phase: "identify",
        done: 0,
        total: 10,
        message: null,
        finished: false,
        cancelled: false,
        error: null,
      },
    });
    useOrganizeStore.setState({ aiRunning: true });
    useOrganizeStore.getState().stopAiLoop();
    expect(api.jobCancel).toHaveBeenCalledWith("job-7");
    s = useOrganizeStore.getState();
    expect(s.aiRunning).toBe(false);
  });

  it("stores the restore report with ambiguity listing and messages after refresh", async () => {
    api.organizeRestoreDocs.mockResolvedValue({
      matched: 3,
      applied_groups: 1,
      applied_members: 2,
      applied_deferred: 1,
      applied_rejected: 0,
      docs_error: null,
      ambiguous: [
        { source: "group", rel_path: "未命名/a.png", content_hash: "h", reason: "同名换图" },
      ],
      unmatched: [],
    });
    const res = await useOrganizeStore.getState().restoreDocs();
    expect(res?.applied_members).toBe(2);
    const s = useOrganizeStore.getState();
    expect(s.restoreReport?.ambiguous).toHaveLength(1);
    expect(s.message).toContain("歧义 1");
    expect(s.error).toBeNull();
  });
});
