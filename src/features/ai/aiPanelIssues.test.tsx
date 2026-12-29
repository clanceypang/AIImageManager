import { beforeEach, describe, expect, it, vi } from "vitest";
import { renderToStaticMarkup } from "react-dom/server";

const aiHolder = vi.hoisted(() => ({
  state: {} as Record<string, unknown>,
}));

vi.mock("./aiStore", () => {
  const hook = (selector?: (s: Record<string, unknown>) => unknown) =>
    selector ? selector(aiHolder.state) : aiHolder.state;
  return {
    useAiStore: Object.assign(hook, {
      getState: () => aiHolder.state,
      setState: (patch: Record<string, unknown>) =>
        Object.assign(aiHolder.state, patch),
      subscribe: () => () => {},
    }),
  };
});

vi.mock("./OrganizePanel", () => ({ default: () => null }));
vi.mock("@/features/lightbox/GroupViewer", () => ({ default: () => null }));
vi.mock("@/lib/ipc", () => ({
  thumbUrl: (hash: string, size: number) =>
    `http://thumb.localhost/${hash}_${size}.jpg`,
  revealAsset: vi.fn().mockResolvedValue(undefined),
}));

import { ToolsPanel } from "./AiPanel";
import { emptyClusterIssues } from "./aiStatus";

function baseAi(over: Record<string, unknown> = {}) {
  return {
    status: {
      available: true,
      python: "python",
      models: "models",
      reason: null,
      model_version: "v2",
    },
    reference: {
      state: "ready",
      usable: true,
      action: "none",
      message: null,
    },
    epoch: 1,
    resultsToken: 1,
    groupsToken: 1,
    assets: [],
    poolTotal: 5,
    selectedIds: [],
    scope: "unnamed",
    scopeFolder: null,
    chars: [],
    resultAssets: {
      "1": { filename: "bad.png", folder: "未命名", content_hash: "h1" },
      "2": { filename: "noface.png", folder: "未命名", content_hash: "h2" },
      "3": { filename: "legacy.png", folder: "未命名", content_hash: "h3" },
      "4": { filename: "zero.png", folder: "未命名", content_hash: "h4" },
      "5": { filename: "good.png", folder: "未命名", content_hash: "h5" },
    },
    results: [],
    groups: [],
    clusterStats: emptyClusterIssues(),
    calibration: null,
    feedback: null,
    rejected: {},
    mode: "identify",
    loading: false,
    scopeLoading: false,
    assigning: false,
    message: null,
    error: null,
    load: vi.fn(),
    setScope: vi.fn(),
    toggleSelect: vi.fn(),
    selectMany: vi.fn(),
    selectAll: vi.fn(),
    clearSelection: vi.fn(),
    setMode: vi.fn(),
    buildReference: vi.fn(),
    runIdentify: vi.fn(),
    runCluster: vi.fn(),
    runCalibrate: vi.fn(),
    assignOne: vi.fn(),
    assignGroup: vi.fn(),
    rejectOne: vi.fn(),
    dismissMessage: vi.fn(),
    dismissError: vi.fn(),
    ...over,
  };
}

function renderTools() {
  return renderToStaticMarkup(<ToolsPanel />).replace(/<!-- -->/g, "");
}

beforeEach(() => {
  aiHolder.state = baseAi();
});

describe("on-demand identify status display", () => {
  it("shows decode failures separately from no-face and zero-candidate results", () => {
    aiHolder.state = baseAi({
      results: [
        {
          id: 1,
          face: false,
          status: "error",
          error: { code: "DECODE_ERROR", message: "图片过大，解码失败" },
          candidates: [],
        },
        { id: 2, face: false, status: "no_face", candidates: [] },
        { id: 3, face: false, candidates: [] }, // legacy no-face
        { id: 4, face: true, status: "ok", candidates: [] },
        {
          id: 5,
          face: true,
          status: "ok",
          candidates: [{ char: "Alice", score: 0.92 }],
        },
      ],
    });
    const html = renderTools();
    expect(html).toContain('data-identify-outcome="error"');
    expect(html).toContain("读取/解码失败：");
    expect(html).toContain("DECODE_ERROR：图片过大，解码失败");
    expect(html).toContain("未完成识图，不等同于无人脸");
    expect(html.match(/data-identify-no-face=/g)?.length).toBe(2);
    expect(html).toContain("识别完成但未返回候选人物（并非已拒绝）");
    expect(html).toContain("读取/解码失败 1 张");
    expect(html).toContain("未检测到人脸 2 张");
    expect(html).toContain("无候选 1 张");
    // Legacy result without status still shows ok candidates.
    expect(html).toContain("Alice");
  });
});

describe("cluster overview status display", () => {
  it("shows decode_failed and true no-face counts even when no groups formed", () => {
    aiHolder.state = baseAi({
      mode: "cluster",
      groups: [],
      clusterStats: {
        noFace: [2],
        decodeFailed: [{ id: 1, code: "TOO_LARGE", reason: "超过像素限制" }],
        doubtful: [3, 4],
        reported: true,
      },
    });
    const html = renderTools();
    expect(html).toContain("本次分组概览");
    expect(html).toContain("读取/解码失败 1 张（未参与分组，非无人脸）");
    expect(html).toContain("未检测到人脸 1 张（未参与分组）");
    expect(html).toContain("存疑未入组 2 张");
    expect(html).toContain("#1 TOO_LARGE · 超过像素限制");
    expect(html).toContain("本次未形成相似人物组");
    expect(html).toContain("读取/解码失败和未检测到人脸的图片未参与分组");
  });

  it("shows zero counts when backend explicitly reported empty status lists", () => {
    aiHolder.state = baseAi({
      mode: "cluster",
      groups: [{ items: [4, 5], size: 2 }],
      clusterStats: {
        noFace: [],
        decodeFailed: [],
        doubtful: [],
        reported: true,
      },
    });
    const html = renderTools();
    expect(html).toContain("1 组 · 2 张入组");
    expect(html).toContain("读取/解码失败 0 张（未参与分组，非无人脸）");
    expect(html).toContain("未检测到人脸 0 张（未参与分组）");
  });
});

describe("calibration overview status display", () => {
  it("shows decode_failed and no-face separately from valid samples", () => {
    aiHolder.state = baseAi({
      mode: "calibrate",
      calibration: {
        total: 120,
        chars: 8,
        top1: 0.91,
        top3: 0.97,
        per_char: [],
        curve: [],
        no_face: [11, 12],
        decode_failed: [
          { id: 9, code: "DECODE_ERROR", reason: "像素超过安全上限" },
        ],
      },
    });
    const html = renderTools();
    expect(html).toContain("本次评测状态");
    expect(html).toContain("读取/解码失败 1 张（未参与评测，非无人脸）");
    expect(html).toContain("未检测到人脸 2 张（未参与评测）");
    expect(html).toContain("#9 DECODE_ERROR · 像素超过安全上限");
    expect(html).toContain("只评测，不移动任何图片");
  });

  it("stays compatible with legacy calibration data without status lists", () => {
    aiHolder.state = baseAi({
      mode: "calibrate",
      calibration: {
        total: 120,
        chars: 8,
        top1: 0.7,
        top3: 0.9,
        per_char: [],
        curve: [],
      },
    });
    const html = renderTools();
    expect(html).toContain("识别效果一般");
    expect(html).not.toContain("本次评测状态");
  });
});

it("renders up to 100 identify results on one page with cover and missing-person fallback", () => {
  aiHolder.state = baseAi({
    chars: [{ name: "Alpha", cover_hash: "selected", count: 4 }],
    results: Array.from({ length: 25 }, (_, i) => ({
      id: i + 1, face: true, status: "ok",
      candidates: [{ char: "Alpha", score: .87 }, { char: "Beta", score: .51 }],
    })),
  });
  const html = renderTools();
  expect(html.match(/data-identify-result=/g)).toHaveLength(25);
  expect(html).not.toContain("第 1 / 3 批");
  expect(html).toContain("selected_320.jpg");
  expect(html).toMatch(/data-avatar="empty"/);
  expect(html).toContain('data-results-loaded="25"');
  expect(html).not.toContain("上一批");
  expect(html).not.toContain("下一批");
});

it("keeps ≤100 results fully visible and initially mounts only 100 of 201 results", () => {
  const rows = (n: number) =>
    Array.from({ length: n }, (_, i) => ({
      id: i + 1,
      face: true,
      status: "ok",
      candidates: [{ char: "Alpha", score: 0.87 }],
    }));
  for (const n of [12, 13, 99, 100]) {
    aiHolder.state = baseAi({ results: rows(n) });
    const html = renderTools();
    expect(html.match(/data-identify-result=/g)).toHaveLength(n);
    expect(html).toContain(`data-results-loaded="${n}"`);
    expect(html).toContain(`data-results-total="${n}"`);
    expect(html).not.toContain("data-incremental-footer");
    expect(html).not.toContain("上一批");
    expect(html).not.toContain("下一批");
  }
  aiHolder.state = baseAi({ results: rows(201) });
  const html = renderTools();
  expect(html.match(/data-identify-result=/g)).toHaveLength(100);
  expect(html).toContain('data-results-loaded="100"');
  expect(html).toContain('data-results-total="201"');
  expect(html).toContain("已加载 100 / 共 201 张");
  expect(html).toContain("data-incremental-sentinel");
  expect(html).toContain("继续向下滚动自动续载");
  expect(html).not.toContain("第 1 / 2 批");
});

it("shows the pool as one page up to 100 and increments in 100s for 201 without batch paging", () => {
  const assets = Array.from({ length: 201 }, (_, i) => ({
    id: i + 1,
    filename: `${i + 1}.png`,
    folder: "未命名",
    content_hash: `h${i + 1}`,
  }));
  for (const n of [12, 13, 99, 100]) {
    aiHolder.state = baseAi({ assets: assets.slice(0, n), poolTotal: n });
    const html = renderTools();
    expect(html.match(/data-pool-tile=/g)).toHaveLength(n);
    expect(html).toContain(`data-pool-loaded="${n}"`);
    expect(html).toContain(`data-pool-total="${n}"`);
    expect(html).not.toContain("data-incremental-footer");
    expect(html).toContain(`全选已加载（${n} 张）`);
    expect(html).toContain(`全选整个范围（共 ${n} 张）`);
  }
  aiHolder.state = baseAi({ assets, poolTotal: 201 });
  const html = renderTools();
  expect(html.match(/data-pool-tile=/g)).toHaveLength(100);
  expect(html).toContain('data-pool-loaded="100"');
  expect(html).toContain('data-pool-total="201"');
  expect(html).toContain("全选已加载（100 张）");
  expect(html).toContain("全选整个范围（共 201 张）");
  expect(html).toContain("data-incremental-sentinel");
  expect(html).not.toContain("上一批");
  expect(html).not.toContain("下一批");
});

it("names modes by purpose and blocks identify without a usable reference", () => {
  aiHolder.state = baseAi({
    reference: { state: "missing", usable: false, action: "build", message: "未构建" },
  });
  const html = renderTools();
  expect(html).toContain("识别已有角色");
  expect(html).toContain("未知角色分组");
  expect(html).toContain("识别准确度评估");
  expect(html).not.toContain("识别选中图片");
  expect(html).not.toContain("把相似面孔分组");
  expect(html).not.toContain("检查识别效果");
  expect(html).toContain('data-identify-blocked="reference"');
  expect(html).toContain("前往人物参照");
  expect(html).toContain("尚未构建人物参照");
  // No silent full-library run: run button is disabled without a selection
  // or an explicit range choice.
  expect(html).toMatch(/<button[^>]*disabled=""[^>]*data-run-mode="identify"/);
});

it("requires an explicit range or selection for identify/cluster and never auto-scans everything", () => {
  const assets = [
    { id: 1, filename: "u1.png", folder: "未命名", content_hash: "h1" },
    { id: 2, filename: "u2.png", folder: "未命名", content_hash: "h2" },
    { id: 3, filename: "a1.png", folder: "Alice", content_hash: "h3" },
  ];
  aiHolder.state = baseAi({
    assets,
    poolTotal: 3,
    scope: "all",
    scopeFolder: null,
    mode: "identify",
  });
  let html = renderTools();
  expect(html).toContain('data-explicit-range="true"');
  expect(html).toContain("未勾选时需明确点选处理范围");
  expect(html).toContain("未命名全部（2 张）");
  expect(html).toContain("全部范围（3 张）");
  expect(html).toContain("未选择处理范围");
  expect(html).toMatch(/<button[^>]*disabled=""[^>]*data-run-mode="identify"/);

  aiHolder.state = baseAi({
    assets,
    poolTotal: 3,
    scope: "unnamed",
    scopeFolder: null,
    mode: "cluster",
  });
  html = renderTools();
  expect(html).toContain("仅限未命名（未指定人物）");
  expect(html).toContain("未命名全部（2 张）");
  expect(html).toContain("仅处理未命名；当前池内已归类 1 张不参与");
  expect(html).toContain("未知角色分组（未选范围）");
  expect(html).toMatch(/<button[^>]*disabled=""[^>]*data-run-mode="cluster"/);

  // With selected mixed images, cluster reports how many assigned are skipped.
  aiHolder.state = baseAi({
    assets,
    poolTotal: 3,
    scope: "all",
    scopeFolder: null,
    selectedIds: [1, 3],
    mode: "cluster",
  });
  html = renderTools();
  expect(html).toContain("将处理：所选中的未命名 1 张（已跳过已归类勾选 1 张）");
  expect(html).toContain("未知角色分组（1 张）");
  expect(html).toMatch(/<button[^>]*disabled=""[^>]*data-run-mode="cluster"/);
});

it("summarizes calibration samples (≤24 per person), ignores pool selection and keeps run enabled", () => {
  aiHolder.state = baseAi({
    assets: [
      { id: 1, filename: "u1.png", folder: "未命名", content_hash: "h1" },
    ],
    poolTotal: 1,
    selectedIds: [1],
    mode: "calibrate",
    chars: [
      { name: "Alice", count: 30, cover_hash: null },
      { name: "Bob", count: 5, cover_hash: null },
      { name: "未命名", count: 1, cover_hash: null },
    ],
  });
  const html = renderTools();
  expect(html).toContain("识别准确度评估");
  expect(html).toContain("当前图库已归类样本（2 人 · 共 35 张，每人最多 24 张 → 最多评测 29 张）");
  expect(html).toContain("忽略图片池勾选/范围");
  expect(html).toContain("不自动应用阈值");
  expect(html).toContain("开始识别准确度评估");
  expect(html).not.toMatch(/<button[^>]*disabled=""[^>]*data-run-mode="calibrate"/);
});

it("flags sub-threshold (<45%) identify matches clearly and locks cluster mode to unnamed scope", () => {
  aiHolder.state = baseAi({
    mode: "identify",
    results: [
      {
        id: 5,
        face: true,
        status: "ok",
        candidates: [{ char: "Alice", score: 0.31 }],
      },
    ],
  });
  const identifyHtml = renderTools();
  expect(identifyHtml).toContain("data-identify-low-score");
  expect(identifyHtml).toContain("低于 45% 门槛");
  expect(identifyHtml).toContain("相似度过低（&lt;45%）1 张");

  aiHolder.state = baseAi({
    mode: "cluster",
    chars: [{ name: "Alice", cover_hash: null, count: 4 }],
    groups: [{ items: [4, 5], size: 2 }],
  });
  const clusterHtml = renderTools();
  expect(clusterHtml).toContain('data-cluster-scope-locked="unnamed"');
  expect(clusterHtml).toContain("仅限未命名（未指定人物）");
  expect(clusterHtml).not.toContain("全部图片");
  expect(clusterHtml).not.toContain("人物：Alice");
  expect(clusterHtml).toContain("指派所选（2 张）");
});
