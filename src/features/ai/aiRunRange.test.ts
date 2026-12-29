import { describe, expect, it } from "vitest";
import type { AssetDto } from "@/lib/ipc";
import {
  AI_MODE_META,
  calibrationRangeSummary,
  computeRunRange,
  isUnnamedFolder,
  type RunRangeInput,
} from "./aiRunRange";

function asset(id: number, folder: string): AssetDto {
  return {
    id,
    rel_path: `${folder}/${id}.png`,
    path: `${folder}/${id}.png`,
    folder,
    filename: `${id}.png`,
    ext: "png",
    size: 10,
    mtime: 1,
    width: 10,
    height: 10,
    content_hash: `h${id}`,
    rating: 0,
    favorite: 0,
  };
}

const assets: AssetDto[] = [
  asset(1, "未命名"),
  asset(2, "未命名"),
  asset(3, "未命名"),
  asset(4, "未命名"),
  asset(5, "Alice"),
  asset(6, "Alice"),
  asset(7, "Bob"),
];

function input(over: Partial<RunRangeInput> = {}): RunRangeInput {
  return {
    mode: "identify",
    assets,
    selectedIds: [],
    explicitRange: null,
    rejected: {},
    scope: "all",
    scopeFolder: null,
    referenceState: "ready",
    referenceUsable: true,
    ...over,
  };
}

describe("mode names by purpose", () => {
  it("uses stable purpose labels", () => {
    expect(AI_MODE_META.identify.label).toBe("识别已有角色");
    expect(AI_MODE_META.cluster.label).toBe("未知角色分组");
    expect(AI_MODE_META.calibrate.label).toBe("识别准确度评估");
  });
});

describe("explicit range for identify/cluster", () => {
  it("never silently scans the whole scope when nothing is selected or chosen", () => {
    const res = computeRunRange(input());
    expect(res.ids).toEqual([]);
    expect(res.source).toBe("none");
    expect(res.blockCode).toBe("no-range");
    expect(res.runnable).toBe(false);
    expect(res.summary).toContain("未选择处理范围");
    expect(res.runLabel).toBe("识别已有角色（未选范围）");
    expect(res.options.map((o) => o.key)).toEqual(["unnamed", "pool"]);
    expect(res.options[0].label).toBe("未命名全部（4 张）");
    expect(res.options[1].label).toBe("全部范围（7 张）");
  });

  it("runs only the explicitly chosen unnamed/all range and excludes rejected items from auto ranges", () => {
    const rejected = { 2: ["Alice"] };
    const unnamed = computeRunRange(input({ explicitRange: "unnamed", rejected }));
    expect(unnamed.source).toBe("explicit");
    expect(unnamed.ids).toEqual([1, 3, 4]);
    expect(unnamed.summary).toContain("将处理：未命名全部 3 张");
    expect(unnamed.summary).toContain("已排除已拒绝 1 张");
    expect(unnamed.runnable).toBe(true);
    expect(unnamed.options[0].detail).toContain("已排除已拒绝 1 张");

    const pool = computeRunRange(input({ explicitRange: "pool", rejected }));
    expect(pool.ids).toEqual([1, 3, 4, 5, 6, 7]);
    expect(pool.summary).toContain("全部范围 6 张（未命名 3 · 已归类 3）");
    expect(pool.runnable).toBe(true);
  });

  it("labels a folder scope as the current person and only offers existing pools", () => {
    const folderRes = computeRunRange(
      input({ scope: "folder", scopeFolder: "Alice", assets: assets.slice(4, 6) }),
    );
    expect(folderRes.options.map((o) => o.label)).toEqual([
      "当前人物「Alice」（2 张）",
    ]);
    expect(folderRes.options[0].key).toBe("pool");

    const unnamedScope = computeRunRange(
      input({ scope: "unnamed", assets: assets.slice(0, 4) }),
    );
    expect(unnamedScope.options.map((o) => o.key)).toEqual(["unnamed"]);
  });
});

describe("reference requirement for identify", () => {
  it("blocks identify without a usable reference and guides to 人物参照", () => {
    const missing = computeRunRange(
      input({
        explicitRange: "unnamed",
        referenceState: "missing",
        referenceUsable: false,
      }),
    );
    expect(missing.referenceBlocked).toBe(true);
    expect(missing.blockCode).toBe("reference");
    expect(missing.blockReason).toContain("前往「人物参照」");
    expect(missing.blockReason).toContain("未知角色分组");
    expect(missing.runnable).toBe(false);

    const unknown = computeRunRange(input({ referenceState: null, referenceUsable: false }));
    expect(unknown.referenceBlocked).toBe(true);
    expect(unknown.blockReason).toContain("尚未确认人物参照状态");
  });

  it("allows stale-but-usable reference with a note and does not block cluster", () => {
    const stale = computeRunRange(
      input({
        explicitRange: "unnamed",
        referenceState: "stale",
        referenceUsable: true,
      }),
    );
    expect(stale.referenceBlocked).toBe(false);
    expect(stale.referenceNote).toContain("旧人物参照");
    expect(stale.runnable).toBe(true);

    const cluster = computeRunRange(
      input({
        mode: "cluster",
        explicitRange: "unnamed",
        referenceState: "missing",
        referenceUsable: false,
      }),
    );
    expect(cluster.referenceBlocked).toBe(false);
    expect(cluster.referenceNote).toBeNull();
    expect(cluster.ids).toEqual([1, 2, 3, 4]);
    expect(cluster.runnable).toBe(true);
    expect(cluster.summary).toContain("当前池内另有已归类 3 张不参与");
  });
});

describe("selected items and mixed folders", () => {
  it("identify processes all selected images and reports the unnamed/assigned breakdown", () => {
    const res = computeRunRange(input({ selectedIds: [1, 5, 7] }));
    expect(res.source).toBe("selected");
    expect(res.ids).toEqual([1, 5, 7]);
    expect(res.unnamedSelected).toBe(1);
    expect(res.assignedSelected).toBe(2);
    expect(res.summary).toBe("将处理：已勾选 3 张（未命名 1 · 已归类 2）");
    expect(res.runLabel).toBe("识别已有角色（3 张）");
    expect(res.runnable).toBe(true);
  });

  it("cluster keeps only selected unnamed images and reports skipped assigned count", () => {
    const mixed = computeRunRange(
      input({ mode: "cluster", selectedIds: [1, 2, 5, 6] }),
    );
    expect(mixed.ids).toEqual([1, 2]);
    expect(mixed.skippedAssigned).toBe(2);
    expect(mixed.summary).toBe(
      "将处理：所选中的未命名 2 张（已跳过已归类勾选 2 张）",
    );
    expect(mixed.runnable).toBe(true);
    expect(mixed.options.map((o) => o.key)).toEqual(["unnamed"]);

    const one = computeRunRange(input({ mode: "cluster", selectedIds: [1, 5] }));
    expect(one.ids).toEqual([1]);
    expect(one.blockCode).toBe("too-few");
    expect(one.blockReason).toContain("至少需要 2 张");
    expect(one.blockReason).toContain("已跳过已归类勾选 1 张");
    expect(one.runnable).toBe(false);

    const assignedOnly = computeRunRange(
      input({ mode: "cluster", selectedIds: [5, 6, 7] }),
    );
    expect(assignedOnly.ids).toEqual([]);
    expect(assignedOnly.skippedAssigned).toBe(3);
    expect(assignedOnly.blockCode).toBe("empty");
    expect(assignedOnly.blockReason).toContain("均为已归类角色");
    expect(assignedOnly.summary).toContain("全部跳过");
  });

  it("ignores stale selected ids that are not in the current pool", () => {
    const res = computeRunRange(input({ selectedIds: [999] }));
    expect(res.source).toBe("none");
    expect(res.ids).toEqual([]);
    expect(res.blockCode).toBe("no-range");
  });
});

describe("calibration range summary", () => {
  it("states classified source, people/images, 24-per-person cap, ignores selection and does not auto-apply", () => {
    expect(isUnnamedFolder("未命名")).toBe(true);
    expect(isUnnamedFolder("Alice")).toBe(false);
    const info = calibrationRangeSummary([
      { name: "Alice", count: 30 },
      { name: "Bob", count: 5 },
      { name: "未命名", count: 12 },
      { name: "_trash", count: 3 },
      { name: "Empty", count: 0 },
    ]);
    expect(info.chars).toBe(2);
    expect(info.total).toBe(35);
    expect(info.estimated).toBe(29);
    expect(info.text).toContain("2 人 · 共 35 张");
    expect(info.text).toContain("每人最多 24 张 → 最多评测 29 张");
    expect(info.text).toContain("忽略图片池勾选/范围");
    expect(info.text).toContain("不移动/不归档");
    expect(info.text).toContain("不自动应用阈值");
  });
});
