import { beforeEach, describe, expect, it, vi } from "vitest";
import { renderToStaticMarkup } from "react-dom/server";
import type {
  OrganizeGroupDto,
  OrganizeItemDto,
  OrganizeKnownCard,
  OrganizeUnknownGroup,
} from "@/lib/ipc";

const storeHolder = vi.hoisted(() => ({
  current: {} as Record<string, unknown>,
}));

vi.mock("./organizeStore", () => {
  const hook = (selector?: (s: Record<string, unknown>) => unknown) =>
    selector ? selector(storeHolder.current) : storeHolder.current;
  return {
    useOrganizeStore: Object.assign(hook, {
      getState: () => storeHolder.current,
      setState: (patch: Record<string, unknown>) =>
        Object.assign(storeHolder.current, patch),
      subscribe: () => () => {},
    }),
  };
});

vi.mock("@/features/lightbox/GroupViewer", () => ({
  default: () => null,
}));

vi.mock("@/lib/ipc", () => ({
  thumbUrl: (hash: string, size: number) =>
    `http://thumb.localhost/${hash}_${size}.jpg`,
  revealAsset: vi.fn().mockResolvedValue(undefined),
}));

import OrganizeHome from "./OrganizeHome";
import OrganizePanel from "./OrganizePanel";
import CalibrationPanel from "./CalibrationPanel";
import {
  knownCardKey,
  makeSnapshot,
  pendingGroupKey,
  unknownGroupKey,
} from "./organizeCards";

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

function noopActions() {
  return {
    openCard: vi.fn(),
    toggleCardCheck: vi.fn(),
    setCardChecked: vi.fn(),
    adoptNewItems: vi.fn(),
    confirmCard: vi.fn(),
    rejectCardItems: vi.fn(),
    retargetCardItems: vi.fn(),
    mergeUnknownGroups: vi.fn(),
    lockUnknownCard: vi.fn(),
    unlockMember: vi.fn(),
    setZoom: vi.fn(),
    loadSuggestions: vi.fn(),
    addGroupMembers: vi.fn(),
    updateGroup: vi.fn(),
    deferItems: vi.fn(),
    startOrganizeFlow: vi.fn(),
    stopAiLoop: vi.fn(),
    load: vi.fn(),
    loadChars: vi.fn(),
    retryFeedback: vi.fn(),
    retryDocs: vi.fn(),
    restoreDocs: vi.fn(),
    dismissMessage: vi.fn(),
    dismissError: vi.fn(),
  };
}

function baseStore(over: Record<string, unknown> = {}) {
  return {
    knownCards: [],
    unknownGroups: [],
    uncertain: [],
    mergedUnknown: [],
    consumedUnknownItems: {},
    snapshots: {},
    activeCardKey: null,
    groups: [],
    chars: [],
    suggestions: {},
    acting: false,
    loading: false,
    aiRunning: false,
    aiStopping: false,
    aiRemaining: 0,
    clusterPending: false,
    referenceState: "ready",
    referenceMessage: null,
    unnamedTotal: 0,
    message: null,
    error: null,
    restoreReport: null,
    deferred: [],
    conflicts: [],
    zoom: null,
    state: null,
    ...noopActions(),
    ...over,
  };
}

function renderHome() {
  return renderToStaticMarkup(<OrganizeHome />).replace(/<!-- -->/g, "");
}

beforeEach(() => {
  storeHolder.current = baseStore();
});

describe("OrganizeHome known-person card", () => {
  const card: OrganizeKnownCard = {
    char: "美杜莎",
    suggested: [
      { item: item(1), score: 0.9, reason: null },
      { item: item(2), score: 0.86, reason: null },
    ],
    review: [{ item: item(3), score: 0.52, reason: "分数接近" }],
  };

  it("shows one actionable card with task sentence, split sections and exact confirm label", () => {
    const key = knownCardKey("美杜莎");
    const snap = makeSnapshot(
      {
        key,
        kind: "known",
        title: "美杜莎",
        char: "美杜莎",
        count: 3,
        known: card,
      },
      7,
      1,
    );
    storeHolder.current = baseStore({
      knownCards: [card],
      activeCardKey: key,
      snapshots: { [key]: snap },
      chars: [
        {
          name: "美杜莎",
          count: 3,
          display_name: "",
          source: "",
          author: "",
          rating: 0,
          note: "",
          cover_hash: null,
          favorite_count: 0,
        },
      ],
    });
    const html = renderHome();
    expect(html).toContain("当前任务：核对「美杜莎」的候选图片");
    expect(html).toContain("只将已勾选的 2 张（当前冻结范围共 3 张）移入「美杜莎」");
    expect(html).toContain("未命名待处理共 3 张（建议归入 2 · 需核对 1）· 已加载 3 / 3 张");
    expect(html).toContain("待处理 3");
    expect(html).toContain("其余都不是（已加载内未勾选 1）");
    expect(html).not.toContain("第 1 / 1 批");
    expect(html).not.toContain("上一批");
    expect(html).not.toContain("下一批");
    expect(html).toContain("全选整个范围（共 3 张）");
    expect(html).toContain("全选已加载（3 张）");
    expect(html).toContain("定位");
    expect(html).toContain("回收");
    expect(html).toContain("建议归入");
    expect(html).toContain("需要核对");
    expect(html).toContain("2 张可靠候选，已默认勾选");
    expect(html).toContain("1 张存疑候选，默认不勾选");
    expect(html).toContain("将已勾选的 2 张归入美杜莎");
    expect(html).toContain("不是这个人");
    expect(html).toContain("改到其他人");
    expect(html).toContain('data-card-kind="known"');
    expect(html).toContain('data-card-section="suggested"');
    expect(html).toContain('data-card-section="review"');
    // Only reliable suggested candidates are pre-checked (2 of 3 inputs).
    expect(html.match(/checked=""/g)?.length).toBe(2);
    expect(html).toContain('aria-label="选择图片 1.png"');
    expect(html).toContain("http://thumb.localhost/hash1_320.jpg");
  });
});

describe("OrganizeHome unknown / pending cards", () => {
  const u1: OrganizeUnknownGroup = {
    key: "u1",
    items: [item(11), item(12)],
    similarity: 0.82,
  };
  const u2: OrganizeUnknownGroup = {
    key: "u2",
    items: [item(13), item(14)],
    similarity: 0.8,
  };

  it("renders unknown group with no default checks, select-all, merge and lock actions", () => {
    const key = unknownGroupKey("u1");
    const snap = makeSnapshot(
      {
        key,
        kind: "unknown",
        title: "未知人物组",
        char: null,
        count: 2,
        unknown: u1,
      },
      7,
      1,
    );
    storeHolder.current = baseStore({
      unknownGroups: [u1, u2],
      activeCardKey: key,
      snapshots: { [key]: snap },
    });
    const html = renderHome();
    expect(html).toContain("默认不预勾");
    expect(html).toContain("全选本组");
    expect(html).toContain("锁定为待命名组（2 张）");
    expect(html).toContain("选入合并");
    expect(html).toContain("合并所选组（0）");
    expect(html).toContain("将已勾选的 0 张归入所选人物");
    expect(html.match(/checked=""/g)).toBeNull();
  });

  it("renders locked pending group with fixed-snapshot confirmation and AI supplement area", () => {
    const group = pendingGroup(9, [11, 12]);
    const key = pendingGroupKey(9);
    const snap = makeSnapshot(
      {
        key,
        kind: "pending",
        title: "待命名组",
        char: null,
        count: 2,
        pending: group,
      },
      7,
      1,
    );
    storeHolder.current = baseStore({
      groups: [group],
      activeCardKey: key,
      snapshots: { [key]: snap },
    });
    const html = renderHome();
    expect(html).toContain("已锁定");
    expect(html).toContain("确认后只移走已勾选的 2 张");
    expect(html).toContain("将已勾选的 2 张归入所选人物");
    expect(html).toContain("AI 建议补入");
    expect(html).toContain("移出锁定");
    expect(html.match(/checked=""/g)?.length).toBe(2);
  });

  it("lists uncertain images separately with distinct no-face / decode-failure reasons", () => {
    const uncertain = [
      item(21, { ai_state: "no_face" }),
      item(22, { ai_state: "error", ai_error: "图片过大，解码失败" }),
      item(23, { ai_state: "ok", candidates: [], rejected_candidates: [] }),
      item(24, {
        ai_state: "ok",
        candidates: [],
        rejected_candidates: ["美杜莎"],
      }),
    ];
    storeHolder.current = baseStore({
      uncertain,
      snapshots: {},
    });
    const html = renderHome();
    expect(html).toContain("存疑图片（单列）");
    expect(html).toContain("未检测到人脸");
    expect(html).toContain("读取/解码失败：图片过大，解码失败");
    expect(html).toContain("未返回候选人物（并非已拒绝，需人工核对或重新识图）");
    expect(html).toContain("候选已全部被拒绝");
    expect(html).toContain("不会自动移动");
  });
});

describe("OrganizePanel home header", () => {
  function panelState(over: Record<string, unknown> = {}) {
    return {
      round: null,
      counts: {
        archived: 0,
        pending_name: 0,
        deferred: 0,
        conflict: 0,
        unprocessed: 0,
      },
      reviewed: 0,
      new_since_start: 0,
      docs_saved_at: null,
      docs_error: null,
      can_start: true,
      feedback_pending: 0,
      ai_pending: 0,
      unnamed_total: 5,
      reference_state: "missing",
      reference_message: "参照库尚未构建",
      cluster_pending: false,
      ...over,
    };
  }

  it("shows gentle missing-reference notice without blocking primary similar-face grouping action", () => {
    storeHolder.current = baseStore({
      state: panelState({ reference_usable: false }),
      unnamedTotal: 5,
      referenceState: "missing",
      referenceUsable: false,
      referenceMessage: "参照库尚未构建",
    });
    const html = renderToStaticMarkup(
      <OrganizePanel onOpenTool={() => {}} />,
    ).replace(/<!-- -->/g, "");
    expect(html).toContain("当前未命名");
    expect(html).toContain("5");
    expect(html).toContain('data-primary-action="start"');
    expect(html).toContain("开始整理（5 张）");
    expect(html).not.toContain("更新参照并开始");
    expect(html).toContain("前往人物参照");
    expect(html).toContain("不影响相似面孔分组");
    // One single tool entry replaces the three duplicate shortcuts.
    expect(html).toContain("打开识图工具");
    expect(html.match(/data-open-tool=/g)?.length).toBe(1);
    expect(html).not.toContain("识别选中图片");
    expect(html).not.toContain("把相似面孔分组");
    expect(html).not.toContain("检查识别效果");
    expect(html).toContain("不会自动执行");
    expect(html.match(/data-primary-action=/g)?.length).toBe(1);
  });

  it("uses 开始整理 on first use (ready or stale) and 继续整理 when a round exists", () => {
    storeHolder.current = baseStore({
      state: panelState({ reference_state: "stale", reference_usable: true, reference_message: "参照库已过期" }),
      unnamedTotal: 5,
      referenceState: "stale",
      referenceUsable: true,
      referenceMessage: "参照库已过期",
    });
    let html = renderToStaticMarkup(
      <OrganizePanel onOpenTool={() => {}} />,
    ).replace(/<!-- -->/g, "");
    expect(html).toContain('data-primary-action="start"');
    expect(html).toContain("开始整理（5 张）");
    expect(html).toContain("沿用现有旧参照");
    expect(html).not.toContain("更新参照并开始");

    storeHolder.current = baseStore({
      state: panelState({
        reference_state: "ready",
        reference_usable: true,
        reference_message: null,
        round: {
          id: 7,
          root_id: 1,
          title: "本轮整理",
          status: "active",
          created_at: 1,
          updated_at: 1,
          total: 5,
          active: true,
        },
      }),
      unnamedTotal: 5,
      referenceState: "ready",
      referenceUsable: true,
    });
    html = renderToStaticMarkup(
      <OrganizePanel onOpenTool={() => {}} />,
    ).replace(/<!-- -->/g, "");
    expect(html).toContain('data-primary-action="continue"');
    expect(html).toContain("继续整理");
    expect(html).not.toContain("继续识图与分组");
  });

  it("renders a 2-step progress card without reference-update step while AI batches are running", () => {
    storeHolder.current = baseStore({
      state: panelState({
        reference_state: "ready",
        reference_usable: true,
        reference_message: null,
        round: {
          id: 7,
          root_id: 1,
          title: "本轮整理",
          status: "active",
          created_at: 1,
          updated_at: 1,
          total: 200,
          active: true,
        },
      }),
      unnamedTotal: 200,
      referenceState: "ready",
      referenceUsable: true,
      aiRunning: true,
      aiRemaining: 100,
      stageLimit: 0,
      review: {
        groups: [],
        manual: [],
        known: [{ char: "美杜莎", suggested: [], review: [] }],
        unknown: [{ key: "u1", items: [], similarity: 0.8 }],
        uncertain: [],
      },
    });
    const html = renderToStaticMarkup(
      <OrganizePanel onOpenTool={() => {}} />,
    ).replace(/<!-- -->/g, "");
    expect(html).toContain('data-testid="organize-progress-card"');
    expect(html).toContain("每批 100 张");
    expect(html).toContain("100 / 200 张（50%）");
    expect(html).not.toContain("① 参照库");
    expect(html).toContain("① 识别已知人物");
    expect(html).toContain("② 相似面孔分组");
    expect(html).toContain("已可复核：1 位已知人物 · 1 组未知相似图");
    expect(html).toContain("暂停处理");
    expect(html).toContain("每次 300 张（推荐）");
  });
});

describe("CalibrationPanel (识别准确度评估)", () => {
  const calibration = {
    total: 200,
    chars: 12,
    top1: 0.91,
    top3: 0.97,
    per_char: [{ char: "bob", n: 24, threshold: 0.72 }],
    curve: [{ threshold: 0.6, coverage: 0.8, precision: 0.94 }],
    note: "",
  };

  it("states evaluation-only before calibration and on result", () => {
    const intro = renderToStaticMarkup(
      <CalibrationPanel calibration={null} />,
    ).replace(/<!-- -->/g, "");
    expect(intro).toContain("不会移动、删除、修改或归档任何图片");
    expect(intro).toContain("忽略图片池勾选与范围");
    expect(intro).toContain("不会自动应用");
    expect(intro).toContain("每人最多 24 张");
    expect(intro).toContain("开始识别准确度评估");

    const html = renderToStaticMarkup(
      <CalibrationPanel calibration={calibration} />,
    ).replace(/<!-- -->/g, "");
    expect(html).toContain("只评测，不移动任何图片、不自动应用阈值");
    expect(html).toContain("当前图库已归类人物文件夹");
    expect(html).toContain("每人最多 24 张");
    expect(html).toContain("不会自动应用");
    expect(html).toContain("识别效果较稳定：首选命中约 91%");
    expect(html).toContain("查看详细指标与曲线");
    // Details are collapsed by default; metrics live inside <details>.
    expect(html).toContain("<details");
    expect(html).not.toMatch(/<details[^>]*\bopen\b/);
    expect(html).toContain("Top-1 准确率");
    expect(html).toContain("覆盖-精度");
    expect(html).toContain("分人物建议阈值");
  });
});
