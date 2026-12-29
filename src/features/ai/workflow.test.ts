import { beforeEach, describe, expect, it, vi } from "vitest";
const api = vi.hoisted(() => ({
  charactersList: vi.fn(),
  jobCancel: vi.fn(),
  organizeGroups: vi.fn(),
  organizeList: vi.fn(),
  organizeReview: vi.fn(),
  organizeRunAi: vi.fn(),
  organizeState: vi.fn(),
}));
vi.mock("@/lib/ipc", () => api);
import { useOrganizeStore } from "./organizeStore";
import { useUiStore } from "@/stores/ui";
const state = {
  round: {
    id: 1,
    root_id: 1,
    title: "本轮整理",
    status: "active",
    created_at: 1,
    updated_at: 1,
    total: 2,
    active: true,
  },
  counts: {
    archived: 0,
    pending_name: 0,
    deferred: 0,
    conflict: 0,
    unprocessed: 2,
  },
  reviewed: 0,
  new_since_start: 0,
  docs_saved_at: null,
  docs_error: null,
  can_start: false,
  feedback_pending: 0,
  ai_pending: 2,
};
const batch = (remaining: number, cancelled = false) => ({
  processed: 1,
  remaining,
  cancelled,
  job_id: "j",
});
function deferred() {
  let resolve!: (value: ReturnType<typeof batch>) => void;
  const promise = new Promise<ReturnType<typeof batch>>((res) => {
    resolve = res;
  });
  return { promise, resolve };
}
const job = {
  id: "job-1",
  kind: "organize-ai",
  phase: "identify",
  done: 0,
  total: 2,
  message: null,
  finished: false,
  cancelled: false,
  error: null,
} as const;
beforeEach(() => {
  vi.clearAllMocks();
  api.organizeState.mockResolvedValue(state);
  api.organizeReview.mockResolvedValue({ groups: [], manual: [] });
  api.organizeGroups.mockResolvedValue([]);
  api.organizeList.mockResolvedValue({ items: [], total: 0 });
  api.charactersList.mockResolvedValue({ characters: [], unnamed: 0 });
  useUiStore.setState({ job });
  useOrganizeStore.getState().reset();
  useOrganizeStore.setState({ state: state, aiRemaining: 2 });
});
describe("AI 整理停止流程", () => {
  it("真实等待时停止不可重入，返回后可再次运行", async () => {
    const first = deferred();
    api.organizeRunAi
      .mockReturnValueOnce(first.promise)
      .mockResolvedValueOnce(batch(0));
    const running = useOrganizeStore.getState().startAiLoop();
    useOrganizeStore.getState().stopAiLoop();
    expect(api.jobCancel).toHaveBeenCalledWith("job-1");
    expect(useOrganizeStore.getState()).toMatchObject({
      aiRunning: true,
      aiStopping: true,
    });
    useOrganizeStore.getState().stopAiLoop();
    await useOrganizeStore.getState().startAiLoop();
    expect(api.jobCancel).toHaveBeenCalledTimes(1);
    expect(api.organizeRunAi).toHaveBeenCalledTimes(1);
    first.resolve(batch(1, true));
    await running;
    expect(useOrganizeStore.getState()).toMatchObject({
      aiRunning: false,
      aiStopping: false,
      message: "AI 批次已停止",
    });
    await useOrganizeStore.getState().startAiLoop();
    expect(api.organizeRunAi).toHaveBeenCalledTimes(2);
    expect(useOrganizeStore.getState()).toMatchObject({
      aiRunning: false,
      aiStopping: false,
    });
  });
  it("jobCancel 失败仍释放", async () => {
    const first = deferred();
    api.organizeRunAi.mockReturnValueOnce(first.promise);
    api.jobCancel.mockRejectedValueOnce(new Error("cancel failed"));
    const running = useOrganizeStore.getState().startAiLoop();
    useOrganizeStore.getState().stopAiLoop();
    first.resolve(batch(1, true));
    await running;
    expect(useOrganizeStore.getState()).toMatchObject({
      aiRunning: false,
      aiStopping: false,
      message: "AI 批次已停止",
    });
  });
  it("服务异常释放并保留错误", async () => {
    api.organizeRunAi.mockRejectedValueOnce(new Error("boom"));
    await useOrganizeStore.getState().startAiLoop();
    expect(useOrganizeStore.getState()).toMatchObject({
      aiRunning: false,
      aiStopping: false,
      error: "boom",
    });
  });
});
