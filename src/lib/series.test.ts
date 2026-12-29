import { expect, it } from "vitest";
import { runGuarded, runSeries, useTaskGate } from "./taskGate";
function gate() {
  let open!: () => void;
  const promise = new Promise<void>((resolve) => {
    open = resolve;
  });
  return { promise, open };
}
it("整轮持锁并等待批间", async () => {
  const wait = gate();
  const seen: number[] = [];
  const task = runSeries("organize_run_ai", async () => {
    await runGuarded("organize_run_ai", async () => {
      seen.push(1);
      await wait.promise;
    });
    await expect(runGuarded("trash_empty", async () => {})).rejects.toThrow(
      "正在进行",
    );
    expect(useTaskGate.getState().active).toBe("organize_run_ai");
    seen.push(2);
  });
  expect(seen).toEqual([1]);
  wait.open();
  await task;
  expect(seen).toEqual([1, 2]);
});
it("失败后释放锁", async () => {
  await expect(
    runSeries("organize_run_ai", () =>
      runGuarded("organize_run_ai", async () => {
        throw new Error("boom");
      }),
    ),
  ).rejects.toThrow("boom");
  expect(useTaskGate.getState().active).toBeNull();
  await expect(
    runSeries("organize_run_ai", () =>
      runGuarded("organize_run_ai", async () => "ok"),
    ),
  ).resolves.toBe("ok");
});
it("禁止第二个系列和并发嵌套", async () => {
  const wait = gate();
  const task = runSeries("organize_run_ai", async () => {
    const batch = runGuarded("organize_run_ai", async () => {
      await wait.promise;
    });
    await expect(runGuarded("organize_run_ai", async () => {})).rejects.toThrow(
      "正在进行",
    );
    await expect(runSeries("other_series", async () => {})).rejects.toThrow(
      "正在进行",
    );
    wait.open();
    await batch;
  });
  await task;
});
it("允许人工并行和只读操作", async () => {
  const wait = gate();
  const task = runSeries("organize_run_ai", () =>
    runGuarded("organize_run_ai", () => wait.promise.then(() => undefined)),
  );
  await expect(
    runGuarded("organize_confirm", async () => "人工"),
  ).resolves.toBe("人工");
  await expect(runGuarded("system_info", async () => "读取")).resolves.toBe(
    "读取",
  );
  wait.open();
  await task;
});
