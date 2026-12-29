import { afterEach, describe, expect, it } from "vitest";
import { blockedReason, runGuarded, taskLabel, useTaskGate } from "./taskGate";

function deferred<T>() {
  let resolve!: (value: T | PromiseLike<T>) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((resolvePromise, rejectPromise) => {
    resolve = resolvePromise;
    reject = rejectPromise;
  });
  return { promise, resolve, reject };
}

afterEach(() => {
  expect(useTaskGate.getState().active).toBeNull();
});

describe("taskGate", () => {
  it("同步占用门禁并拒绝冲突任务，冲突任务不会执行", async () => {
    const scan = deferred<void>();
    let importRan = false;
    const scanTask = runGuarded("scan_library", () => scan.promise);

    expect(useTaskGate.getState().active).toBe("scan_library");

    const conflict = runGuarded("import_run", async () => {
      importRan = true;
      return "imported";
    });

    await expect(conflict).rejects.toThrow(
      /导入图像.*扫描图库.*等待完成或取消再试/,
    );
    expect(importRan).toBe(false);
    expect(useTaskGate.getState().active).toBe("scan_library");

    scan.resolve(undefined);
    await scanTask;
    expect(useTaskGate.getState().active).toBeNull();
  });

  it("对无关读取、标签、评分、收藏、取消和定位始终放行", async () => {
    const scan = deferred<void>();
    const scanTask = runGuarded("scan_library", () => scan.promise);
    const commands = [
      "assets_list",
      "tags_list",
      "asset_tags_set",
      "assets_set_rating",
      "assets_set_rating_many",
      "assets_toggle_favorite",
      "assets_set_favorite_many",
      "job_cancel",
      "reveal_in_explorer",
      "reveal_asset",
    ];

    for (const command of commands) {
      await expect(runGuarded(command, async () => command)).resolves.toBe(
        command,
      );
      expect(useTaskGate.getState().active).toBe("scan_library");
    }

    scan.resolve(undefined);
    await scanTask;
  });

  it("在任务异步或同步异常后恢复门禁", async () => {
    await expect(
      runGuarded("scan_library", async () => {
        throw new Error("扫描失败");
      }),
    ).rejects.toThrow("扫描失败");
    expect(useTaskGate.getState().active).toBeNull();

    await expect(
      runGuarded("dups_detect", () => {
        throw new Error("同步检测失败");
      }),
    ).rejects.toThrow("同步检测失败");
    expect(useTaskGate.getState().active).toBeNull();

    await expect(runGuarded("import_run", async () => "已完成")).resolves.toBe(
      "已完成",
    );
    expect(useTaskGate.getState().active).toBeNull();
  });

  it("一直占用到实际 Promise 结束才释放", async () => {
    const release = deferred<void>();
    let finished = false;
    const task = runGuarded("scan_library", async () => {
      await release.promise;
      finished = true;
      return "done";
    });

    await Promise.resolve();
    expect(finished).toBe(false);
    expect(useTaskGate.getState().active).toBe("scan_library");

    await expect(
      runGuarded("import_run", async () => "blocked"),
    ).rejects.toThrow(/等待完成或取消再试/);

    release.resolve(undefined);
    await expect(task).resolves.toBe("done");
    expect(finished).toBe(true);
    expect(useTaskGate.getState().active).toBeNull();
  });

  it("根据原始命令生成中文任务名和冲突原因", () => {
    expect(taskLabel("scan_library")).toBe("扫描图库");
    expect(taskLabel("organize_run_ai")).toBe("整理 AI");
    expect(blockedReason("assets_list", "scan_library")).toBeNull();
    expect(blockedReason("organize_confirm", "organize_run_ai")).toBeNull();

    const reason = blockedReason("import_run", "scan_library");
    expect(reason).toContain("导入图像");
    expect(reason).toContain("扫描图库");
    expect(reason).toContain("等待完成或取消再试");
  });

  it("整理 AI 运行时仅放行单个人工复核，人工任务未结束前不提前释放", async () => {
    const ai = deferred<void>();
    const confirm = deferred<void>();
    let organizeRan = false;
    let deferRan = false;
    let importRan = false;

    const aiTask = runGuarded("organize_run_ai", () => ai.promise);
    expect(useTaskGate.getState().active).toBe("organize_run_ai");

    await expect(
      runGuarded("organize_start", async () => {
        organizeRan = true;
      }),
    ).rejects.toThrow(/新建整理轮次.*整理 AI.*等待完成或取消再试/);
    expect(organizeRan).toBe(false);

    const confirmTask = runGuarded("organize_confirm", () => confirm.promise);
    expect(useTaskGate.getState().active).toBe("organize_confirm");

    await expect(
      runGuarded("organize_defer", async () => {
        deferRan = true;
      }),
    ).rejects.toThrow(/暂缓整理.*确认整理.*等待完成或取消再试/);
    expect(deferRan).toBe(false);

    ai.resolve(undefined);
    await aiTask;
    expect(useTaskGate.getState().active).toBe("organize_confirm");

    await expect(
      runGuarded("import_run", async () => {
        importRan = true;
      }),
    ).rejects.toThrow(/导入图像.*确认整理.*等待完成或取消再试/);
    expect(importRan).toBe(false);

    confirm.resolve(undefined);
    await confirmTask;
    expect(useTaskGate.getState().active).toBeNull();
  });

  it("人工复核先结束则仍在运行的整理 AI 继续持锁", async () => {
    const ai = deferred<void>();
    const review = deferred<void>();
    const nextReview = deferred<void>();
    const aiTask = runGuarded("organize_run_ai", () => ai.promise);
    const reviewTask = runGuarded("organize_confirm", () => review.promise);

    review.resolve(undefined);
    await reviewTask;
    expect(useTaskGate.getState().active).toBe("organize_run_ai");

    const nextReviewTask = runGuarded(
      "organize_defer",
      () => nextReview.promise,
    );
    expect(useTaskGate.getState().active).toBe("organize_defer");
    nextReview.resolve(undefined);
    await nextReviewTask;
    expect(useTaskGate.getState().active).toBe("organize_run_ai");

    await expect(
      runGuarded("scan_library", async () => "blocked"),
    ).rejects.toThrow(/扫描图库.*整理 AI.*等待完成或取消再试/);

    ai.resolve(undefined);
    await aiTask;
    expect(useTaskGate.getState().active).toBeNull();
  });

  it("整理 AI 失败时仍由未完成的人工复核持锁", async () => {
    const ai = deferred<void>();
    const review = deferred<void>();
    const aiTask = runGuarded("organize_run_ai", () => ai.promise);
    const reviewTask = runGuarded("organize_confirm", () => review.promise);

    ai.reject(new Error("整理 AI 失败"));
    await expect(aiTask).rejects.toThrow("整理 AI 失败");
    expect(useTaskGate.getState().active).toBe("organize_confirm");

    await expect(
      runGuarded("scan_library", async () => "blocked"),
    ).rejects.toThrow(/扫描图库.*确认整理.*等待完成或取消再试/);

    review.resolve(undefined);
    await reviewTask;
    expect(useTaskGate.getState().active).toBeNull();
  });

  it("人工复核进行中拒绝启动整理 AI", async () => {
    const review = deferred<void>();
    let aiRan = false;
    const reviewTask = runGuarded("organize_confirm", () => review.promise);

    await expect(
      runGuarded("organize_run_ai", async () => {
        aiRan = true;
      }),
    ).rejects.toThrow(/整理 AI.*确认整理.*等待完成或取消再试/);
    expect(aiRan).toBe(false);
    expect(useTaskGate.getState().active).toBe("organize_confirm");

    review.resolve(undefined);
    await reviewTask;
    expect(useTaskGate.getState().active).toBeNull();
  });
});

it("reference, system text and cover head checks never acquire or disturb the active task", async () => {
  for (const key of ["ai_reference_status", "system_text_scale", "cover_head_box"]) {
    const check = deferred<void>();
    const task = runGuarded(key, () => check.promise);
    expect(useTaskGate.getState().active).toBeNull();
    expect(blockedReason(key, "ai_build_reference")).toBeNull();
    check.resolve();
    await task;
  }
});
