import { beforeEach, describe, expect, it, vi } from "vitest";

const api = vi.hoisted(() => ({
  opsUndoLatest: vi.fn(),
  opsRedoLatest: vi.fn(),
  opsUndo: vi.fn(),
  opsRedo: vi.fn(),
}));
const refresh = vi.hoisted(() => ({ refreshAll: vi.fn() }));

vi.mock("@/lib/ipc", () => api);
vi.mock("@/lib/refreshAll", () => refresh);

import { redoLatestOp, redoOp, undoLatestOp, undoOp } from "./historyOps";
import type { OpLogDto } from "@/lib/ipc";

beforeEach(() => {
  vi.clearAllMocks();
});

describe("historyOps (backend-validated latest step)", () => {
  it("undoLatestOp delegates to the backend latest-step command", async () => {
    api.opsUndoLatest.mockResolvedValue({
      op_id: "b",
      kind: "assign",
      summary: "新操作",
      reverted: 2,
    });
    const msg = await undoLatestOp();
    expect(api.opsUndoLatest).toHaveBeenCalledTimes(1);
    expect(refresh.refreshAll).toHaveBeenCalledTimes(1);
    expect(msg).toContain("新操作");
  });

  it("propagates a refused step (e.g. skip-step / cross-library) and refreshes", async () => {
    api.opsUndoLatest.mockRejectedValue(
      new Error("只能按顺序撤销最近一步操作（最近一步：回收 1 张图片）"),
    );
    await expect(undoLatestOp()).rejects.toThrow("只能按顺序撤销最近一步");
    expect(refresh.refreshAll).toHaveBeenCalledTimes(1);
  });

  it("redoLatestOp delegates to the backend redo command and surfaces import errors", async () => {
    api.opsRedoLatest.mockRejectedValue(new Error("导入操作暂不支持重做"));
    await expect(redoLatestOp()).rejects.toThrow("导入操作暂不支持重做");
    expect(api.opsRedoLatest).toHaveBeenCalledTimes(1);

    api.opsRedoLatest.mockResolvedValue({
      op_id: "d",
      kind: "assign",
      summary: "可重做",
      reverted: 1,
    });
    const msg = await redoLatestOp();
    expect(api.opsRedoLatest).toHaveBeenCalledTimes(2);
    expect(msg).toContain("可重做");
    expect(refresh.refreshAll).toHaveBeenCalled();
  });

  it("serializes overlapping undo/redo calls (double Ctrl+Z)", async () => {
    let resolveUndo: (v: unknown) => void = () => {};
    api.opsUndoLatest.mockImplementation(
      () =>
        new Promise((r) => {
          resolveUndo = r;
        }),
    );
    const p1 = undoLatestOp();
    await Promise.resolve();
    await Promise.resolve();
    const p2 = undoLatestOp();
    expect(await p2).toContain("进行中");
    resolveUndo({ op_id: "a", kind: "assign", summary: "操作A", reverted: 1 });
    expect(await p1).toContain("操作A");
    expect(api.opsUndoLatest).toHaveBeenCalledTimes(1);
  });

  it("toast/targeted undo and redo still pass the concrete id to the backend", async () => {
    const op = {
      id: "op-1",
      kind: "assign",
      summary: "指派",
      status: "done",
    } as OpLogDto;
    api.opsUndo.mockResolvedValue(1);
    expect(await undoOp(op)).toContain("指派");
    expect(api.opsUndo).toHaveBeenCalledWith("op-1");
    api.opsRedo.mockResolvedValue(1);
    expect(await redoOp(op)).toContain("指派");
    expect(api.opsRedo).toHaveBeenCalledWith("op-1");
  });
});
