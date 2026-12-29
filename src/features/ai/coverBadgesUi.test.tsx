import { readFileSync } from "node:fs";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { renderToStaticMarkup } from "react-dom/server";
import type {
  OrganizeItemDto,
  OrganizeKnownCard,
} from "@/lib/ipc";

const aiHolder = vi.hoisted(() => ({ state: {} as Record<string, unknown> }));
const orgHolder = vi.hoisted(() => ({ state: {} as Record<string, unknown> }));

vi.mock("./aiStore", () => {
  const hook = (selector?: (s: Record<string, unknown>) => unknown) =>
    selector ? selector(aiHolder.state) : aiHolder.state;
  return {
    useAiStore: Object.assign(hook, {
      getState: () => aiHolder.state,
      setState: (patch: Record<string, unknown>) => Object.assign(aiHolder.state, patch),
      subscribe: () => () => {},
    }),
  };
});

vi.mock("./organizeStore", () => {
  const hook = (selector?: (s: Record<string, unknown>) => unknown) =>
    selector ? selector(orgHolder.state) : orgHolder.state;
  return {
    useOrganizeStore: Object.assign(hook, {
      getState: () => orgHolder.state,
      setState: (patch: Record<string, unknown>) => Object.assign(orgHolder.state, patch),
      subscribe: () => () => {},
    }),
  };
});

vi.mock("./OrganizePanel", () => ({ default: () => null }));
vi.mock("@/features/lightbox/GroupViewer", () => ({ default: () => null }));
vi.mock("@/lib/ipc", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/lib/ipc")>();
  return {
    ...actual,
    revealAsset: vi.fn().mockResolvedValue(undefined),
    trashAssets: vi.fn().mockResolvedValue("op"),
  };
});

import { ToolsPanel } from "./AiPanel";
import OrganizeHome from "./OrganizeHome";
import { emptyClusterIssues } from "./aiStatus";
import { knownCardKey, makeSnapshot } from "./organizeCards";

function baseAi(over: Record<string, unknown> = {}) {
  return {
    status: {
      available: true,
      python: "python",
      models: "models",
      reason: null,
      model_version: "v2",
    },
    reference: { state: "ready", usable: true, action: "none", message: null },
    epoch: 1,
    resultsToken: 1,
    groupsToken: 1,
    assets: [],
    poolTotal: 0,
    selectedIds: [],
    scope: "unnamed",
    scopeFolder: null,
    chars: [],
    resultAssets: {},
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

const item = (id: number): OrganizeItemDto => ({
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
});

function baseOrg(over: Record<string, unknown> = {}) {
  const noop = vi.fn();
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
    openCard: noop,
    toggleCardCheck: noop,
    setCardChecked: noop,
    adoptNewItems: noop,
    confirmCard: noop,
    rejectCardItems: noop,
    retargetCardItems: noop,
    mergeUnknownGroups: noop,
    lockUnknownCard: noop,
    unlockMember: noop,
    setZoom: noop,
    loadSuggestions: noop,
    addGroupMembers: noop,
    updateGroup: noop,
    deferItems: noop,
    startOrganizeFlow: noop,
    stopAiLoop: noop,
    load: noop,
    loadChars: noop,
    retryFeedback: noop,
    retryDocs: noop,
    restoreDocs: noop,
    dismissMessage: noop,
    dismissError: noop,
    ...over,
  };
}

function renderTools() {
  return renderToStaticMarkup(<ToolsPanel />).replace(/<!-- -->/g, "");
}

function renderHome() {
  return renderToStaticMarkup(<OrganizeHome />).replace(/<!-- -->/g, "");
}

describe("badge/checkbox placement outside images", () => {
  beforeEach(() => {
    aiHolder.state = baseAi();
    orgHolder.state = baseOrg();
  });

  it("renders identify check badges and pool selection state below the image instead of overlaying the top-left corner", () => {
    aiHolder.state = baseAi({
      assets: [
        { id: 1, filename: "a.png", folder: "未命名", content_hash: "h1" },
        { id: 2, filename: "b.png", folder: "未命名", content_hash: "h2" },
      ],
      poolTotal: 2,
      selectedIds: [1],
      resultAssets: {
        "1": { filename: "a.png", folder: "未命名", content_hash: "h1" },
      },
      results: [
        {
          id: 1,
          face: true,
          status: "ok",
          candidates: [{ char: "Alice", score: 0.9 }],
        },
      ],
    });
    const html = renderTools();
    expect(html).toContain('data-ai-thumb-check="false"');
    expect(html).toContain('data-pool-check-state="checked"');
    expect(html).toContain('data-pool-check-state="unchecked"');
    expect(html).toContain("已勾选");
    expect(html).toContain("未勾选");
    expect(html).toContain("object-contain");
    // Old overlays were absolute top-left chips glued onto the image.
    expect(html).not.toContain("pointer-events-none absolute left-1.5 top-1.5");
    expect(html).not.toContain("pointer-events-none absolute left-1 top-1");
    // The status strip follows the image element in DOM order (sibling, not overlay).
    const thumbStart = html.indexOf("data-ai-thumb=");
    const thumbEnd = html.indexOf("data-ai-thumb-check", thumbStart);
    expect(thumbEnd).toBeGreaterThan(thumbStart);
    expect(html.indexOf("h1_320.jpg", thumbStart)).toBeLessThan(thumbEnd);
  });

  it("keeps the organize known-card checkbox outside the image (CSS order below, no absolute overlay)", () => {
    const card: OrganizeKnownCard = {
      char: "美杜莎",
      suggested: [{ item: item(1), score: 0.9, reason: null }],
      review: [],
    };
    const key = knownCardKey("美杜莎");
    const snap = makeSnapshot(
      {
        key,
        kind: "known",
        title: "美杜莎",
        char: "美杜莎",
        count: 1,
        known: card,
      },
      7,
      1,
    );
    orgHolder.state = baseOrg({
      knownCards: [card],
      activeCardKey: key,
      snapshots: { [key]: snap },
      chars: [
        {
          name: "美杜莎",
          count: 1,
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
    expect(html).toContain("data-organize-thumb");
    expect(html).toContain('aria-label="选择图片 1.png"');
    expect(html).toContain("object-contain");
    expect(html).toContain('data-card-kind="known"');
    const css = readFileSync(new URL("./organize-cards.css", import.meta.url), "utf8");
    const knownCheckRule = css.slice(
      css.indexOf('.org-card[data-card-kind="known"] .org-check'),
      css.indexOf(".org-check::after"),
    );
    expect(knownCheckRule).not.toContain("position: absolute");
    expect(knownCheckRule).toContain("order: 2");
  });
});
