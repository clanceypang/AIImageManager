import { create } from "zustand";
import { runSeries } from "@/lib/taskGate";
import {
  aiBuildReference,
  aiCalibrate,
  aiCluster,
  aiFeedbackAdd,
  aiFeedbackStats,
  aiIdentify,
  aiLatestRuns,
  aiReferenceStatus,
  aiStatus,
  assetsList,
  charsList,
  opsAssign,
  type AiAssetMap,
  type AiCalibration,
  type AiClusterGroup,
  type AiFeedbackStats,
  type AiIdentifyResult,
  type AiStatus,
  type AssetDto,
  type CharDto,
  type RefDecodeFailure,
  type ReferenceStatus,
} from "@/lib/ipc";
import {
  emptyClusterIssues,
  mergeDecodeFailures,
  mergeIdList,
  type ClusterIssueSummary,
} from "./aiStatus";

export type AiMode = "identify" | "cluster" | "calibrate";
export type AiScope = "unnamed" | "all" | "folder";

const POOL_LIMIT = 500;
/** AI identify/cluster batch size: results appear batch by batch. */
const AI_BATCH = 24;

/** Monotonic guard so stale scope loads / AI responses cannot overwrite a
 * newer scope (or a different library after a root switch). */
let scopeSeq = 0;

function errorText(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

function isCancel(e: unknown): boolean {
  return errorText(e).includes("已取消");
}

/** Rejections keyed by asset id -> rejected suggested chars. */
type RejectedMap = Record<number, string[]>;

function mergeRejected(prev: RejectedMap, stats: AiFeedbackStats | null | undefined): RejectedMap {
  const pairs = stats?.rejected_pairs;
  if (!pairs || pairs.length === 0) return prev;
  const next: RejectedMap = { ...prev };
  for (const p of pairs) {
    if (!next[p.asset_id]) next[p.asset_id] = [];
    const key = p.suggested ?? "";
    if (!next[p.asset_id].includes(key)) next[p.asset_id] = [...next[p.asset_id], key];
  }
  return next;
}

interface AiState {
  status: AiStatus | null;
  /** Reference-library readiness for identify mode (may be missing/stale). */
  reference: ReferenceStatus | null;
  /** Increments on scope/library/load resets; isolates view-only state. */
  epoch: number;
  /** Increments when identify results are replaced (new run/scope/library). */
  resultsToken: number;
  /** Increments when cluster groups are replaced (new run/scope/library). */
  groupsToken: number;
  assets: AssetDto[];
  poolTotal: number;
  selectedIds: number[];
  scope: AiScope;
  scopeFolder: string | null;
  chars: CharDto[];
  resultAssets: AiAssetMap;
  results: AiIdentifyResult[];
  groups: AiClusterGroup[];
  /** Status overview of the current cluster run (decode failures / no-face). */
  clusterStats: ClusterIssueSummary;
  calibration: AiCalibration | null;
  feedback: AiFeedbackStats | null;
  /** asset id -> rejected suggestion chars (persisted via ai_feedback). */
  rejected: RejectedMap;
  mode: AiMode;
  /** Long-running AI command (build / identify / cluster / calibrate). */
  loading: boolean;
  /** Active operation progress for friendly in-panel display. */
  activeOp: {
    kind: "reference" | "identify" | "cluster" | "calibrate";
    total: number;
    completed: number;
    batchDone?: number;
    batchTotal?: number;
  } | null;
  /** Scope pool fetch (kept separate so it can't re-enable run buttons). */
  scopeLoading: boolean;
  /** Per-row assign/reject request in flight (blocks double submits). */
  assigning: boolean;
  message: string | null;
  error: string | null;
  referenceBuildOutcome: {
    ok: boolean;
    cancelled?: boolean;
    message: string;
    warning?: string | null;
    decodeFailedCount: number;
    decodeFailedExamples: RefDecodeFailure[];
  } | null;
  load: () => Promise<void>;
  /** Drop all predictions/selection after a library switch (stale responses
   * are discarded via the sequence guard). */
  reset: () => void;
  setScope: (scope: AiScope, folder?: string | null) => Promise<void>;
  loadScope: () => Promise<void>;
  toggleSelect: (id: number) => void;
  /** Add explicit ids (e.g. currently loaded pool page) without dropping others. */
  selectMany: (ids: number[]) => void;
  selectAll: () => void;
  clearSelection: () => void;
  setMode: (m: AiMode) => void;
  buildReference: () => Promise<void>;
  /** Requires an explicit id list from selection or an explicitly chosen range. */
  runIdentify: (ids: number[]) => Promise<void>;
  /** Requires an explicit id list; any non-unnamed ids are filtered out. */
  runCluster: (ids: number[]) => Promise<void>;
  runCalibrate: () => Promise<void>;
  assignOne: (
    assetId: number,
    char: string,
    suggested: string | null,
    score: number | null,
  ) => Promise<void>;
  assignGroup: (items: number[], char: string) => Promise<void>;
  rejectOne: (
    assetId: number,
    suggested: string | null,
    score: number | null,
  ) => Promise<void>;
  dismissMessage: () => void;
  dismissError: () => void;
  loadFeedback: () => Promise<void>;
}

export const useAiStore = create<AiState>((set, get) => ({
  status: null,
  reference: null,
  epoch: 0,
  resultsToken: 0,
  groupsToken: 0,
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
  activeOp: null,
  scopeLoading: false,
  assigning: false,
  message: null,
  error: null,
  referenceBuildOutcome: null,

  load: async () => {
    if (get().loading || get().assigning) return;
    const seq = scopeSeq;
    try {
      const [status, chars, feedback, latest, reference] = await Promise.all([
        aiStatus(),
        charsList(),
        aiFeedbackStats(),
        aiLatestRuns(),
        aiReferenceStatus(false).catch(() => null),
      ]);
      if (seq !== scopeSeq || get().loading || get().assigning) return;
      const patch: Partial<AiState> = {
        status,
        reference: reference ?? null,
        epoch: get().epoch + 1,
        resultsToken: get().resultsToken + 1,
        groupsToken: get().groupsToken + 1,
        chars,
        feedback,
        rejected: mergeRejected({}, feedback),
        resultAssets: {
          ...(latest.identify?.assets ?? {}),
          ...(latest.cluster?.assets ?? {}),
        },
        results: latest.identify ? (latest.identify.results ?? []) : [],
        groups: latest.cluster ? (latest.cluster.groups ?? []) : [],
      };
      if (latest.cluster) {
        const reported =
          Array.isArray(latest.cluster.no_face) ||
          Array.isArray(latest.cluster.decode_failed);
        patch.clusterStats = {
          noFace: latest.cluster.no_face ?? [],
          decodeFailed: latest.cluster.decode_failed ?? [],
          doubtful: latest.cluster.doubtful ?? [],
          reported,
        };
      } else {
        patch.clusterStats = emptyClusterIssues();
      }
      if (latest.calibrate) patch.calibration = latest.calibrate;
      set(patch);
    } catch (e) {
      if (seq === scopeSeq && !get().loading && !get().assigning)
        set({ error: errorText(e) });
    }
    if (seq === scopeSeq && !get().loading && !get().assigning)
      await get().loadScope();
  },

  reset: () => {
    scopeSeq++;
    set({
      reference: null,
      epoch: get().epoch + 1,
      resultsToken: get().resultsToken + 1,
      groupsToken: get().groupsToken + 1,
      assets: [],
      poolTotal: 0,
      selectedIds: [],
      resultAssets: {},
      results: [],
      groups: [],
      clusterStats: emptyClusterIssues(),
      calibration: null,
      feedback: null,
      rejected: {},
      loading: false,
      activeOp: null,
      scopeLoading: false,
      assigning: false,
      message: null,
      error: null,
      referenceBuildOutcome: null,
    });
  },

  loadScope: async () => {
    if (get().loading || get().assigning) return;
    const { scope, scopeFolder } = get();
    const seq = ++scopeSeq;
    set({ scopeLoading: true, error: null });
    try {
      const folder =
        scope === "unnamed"
          ? "未命名"
          : scope === "folder"
            ? scopeFolder
            : null;
      // Page through the whole scope so the backlog is not capped at the
      // first 500 rows (offset 0 forever); each page is validated against the
      // sequence guard so a stale response cannot overwrite a newer scope.
      const all: AssetDto[] = [];
      let offset = 0;
      let total = 0;
      for (;;) {
        const list = await assetsList({ folder, limit: POOL_LIMIT, offset });
        if (seq !== scopeSeq) return;
        total = list.total;
        all.push(...list.items);
        offset += list.items.length;
        if (list.items.length === 0 || offset >= total) break;
      }
      if (seq !== scopeSeq) return;
      const loadedIds = new Set(all.map((a) => a.id));
      // Refresh persisted rejections too (survives reload/restart); tolerate
      // mocks that only return counts.
      let rejected = get().rejected;
      try {
        const stats = await aiFeedbackStats();
        if (seq !== scopeSeq) return;
        rejected = mergeRejected(rejected, stats);
      } catch {
        // non-fatal
      }
      set({
        assets: all,
        poolTotal: total,
        selectedIds: get().selectedIds.filter((id) => loadedIds.has(id)),
        rejected,
        scopeLoading: false,
      });
    } catch (e) {
      if (seq === scopeSeq) set({ error: errorText(e), scopeLoading: false });
    }
  },

  setScope: async (scope, folder = null) => {
    if (get().loading || get().assigning) return;
    // Similar-face grouping is strictly locked to unnamed photos.
    const nextScope: AiScope = get().mode === "cluster" ? "unnamed" : scope;
    const nextFolder = nextScope === "folder" ? folder : null;
    // Invalidate any in-flight load/identify response for the old scope and
    // clear previous predictions/selection immediately so they can never be
    // acted on while the new scope loads.
    scopeSeq++;
    set({
      scope: nextScope,
      scopeFolder: nextFolder,
      epoch: get().epoch + 1,
      resultsToken: get().resultsToken + 1,
      groupsToken: get().groupsToken + 1,
      assets: [],
      poolTotal: 0,
      selectedIds: [],
      results: [],
      groups: [],
      resultAssets: {},
      scopeLoading: true,
      message: null,
      error: null,
    });
    await get().loadScope();
  },

  toggleSelect: (id) => {
    const cur = get().selectedIds;
    set({
      selectedIds: cur.includes(id)
        ? cur.filter((x) => x !== id)
        : [...cur, id],
    });
  },

  selectMany: (ids) => {
    const allowed = new Set(get().assets.map((a) => a.id));
    const next = new Set(get().selectedIds);
    for (const id of ids) if (allowed.has(id)) next.add(id);
    set({ selectedIds: [...next] });
  },
  selectAll: () => set({ selectedIds: get().assets.map((a) => a.id) }),
  clearSelection: () => set({ selectedIds: [] }),

  setMode: (mode) => {
    if (get().loading || get().assigning) return;
    const needsUnnamed = mode === "cluster" && get().scope !== "unnamed";
    set({ mode, message: null, error: null });
    if (needsUnnamed) {
      void get().setScope("unnamed", null);
    }
  },

  buildReference: async () => {
    if (get().loading || get().assigning) return;
    set({
      loading: true,
      activeOp: { kind: "reference", total: 0, completed: 0 },
      error: null,
      message: null,
      referenceBuildOutcome: null,
    });
    try {
      const stats = await aiBuildReference();
      const dfCount = stats.decode_failed_count ?? 0;
      const dfExamples = stats.decode_failed_examples ?? [];
      const msg = stats.unchanged
        ? "人物参照已是最新"
        : dfCount > 0
          ? `已更新 ${stats.chars} 个人物 · ${stats.images} 条特征 · 跳过 ${stats.skipped} 张（含容错跳过 ${dfCount} 张读取失败样本）· 复用 ${stats.reused ?? 0} 张样本结果`
          : `已更新 ${stats.chars} 个人物 · ${stats.images} 条特征 · 跳过 ${stats.skipped} 张 · 复用 ${stats.reused ?? 0} 张样本结果`;
      set({
        loading: false,
        activeOp: null,
        message: msg,
        referenceBuildOutcome: {
          ok: true,
          message: msg,
          warning: stats.warning ?? null,
          decodeFailedCount: dfCount,
          decodeFailedExamples: dfExamples,
        },
      });
    } catch (e) {
      const text = errorText(e);
      if (isCancel(e)) {
        set({
          loading: false,
          activeOp: null,
          message: "已取消",
          referenceBuildOutcome: {
            ok: false,
            cancelled: true,
            message: "已取消本次人物参照更新",
            decodeFailedCount: 0,
            decodeFailedExamples: [],
          },
        });
      } else {
        set({
          loading: false,
          activeOp: null,
          error: text,
          referenceBuildOutcome: {
            ok: false,
            message: text,
            decodeFailedCount: 0,
            decodeFailedExamples: [],
          },
        });
      }
    }
  },

  runIdentify: async (requestedIds) => {
    if (get().loading || get().assigning) return;
    if (get().scopeLoading) {
      set({ error: "范围正在加载，请等待加载完成后再识别已有角色" });
      return;
    }
    const ids = Array.from(
      new Set(
        (Array.isArray(requestedIds) ? requestedIds : []).filter(
          (id) => typeof id === "number" && Number.isFinite(id),
        ),
      ),
    );
    if (ids.length === 0) {
      set({
        error:
          "请先勾选图片，或明确选择处理范围后再运行「识别已有角色」（不会默认处理整个图库）。",
        message: null,
      });
      return;
    }
    const seq = scopeSeq;
    const totalBatches = Math.max(1, Math.ceil(ids.length / AI_BATCH));
    set({
      loading: true,
      resultsToken: get().resultsToken + 1,
      activeOp: {
        kind: "identify",
        total: ids.length,
        completed: 0,
        batchDone: 0,
        batchTotal: totalBatches,
      },
      error: null,
      message: null,
      results: [],
    });
    const collected: AiIdentifyResult[] = [];
    const snapshots: AiAssetMap = {};
    try {
      const seriesId = crypto.randomUUID();
      await runSeries("ai_identify", async () => {
        for (let i = 0, b = 0; i < ids.length; i += AI_BATCH, b += 1) {
          const chunk = ids.slice(i, i + AI_BATCH);
          const res = await aiIdentify(chunk, 5, seriesId);
          if (seq !== scopeSeq) return; // scope/library changed while awaiting
          collected.push(...(res.results ?? []));
          Object.assign(snapshots, res.assets ?? {});
          // Publish each batch immediately so review can start on partial work.
          set((s) => ({
            results: [...collected],
            resultAssets: { ...s.resultAssets, ...snapshots },
            activeOp: {
              kind: "identify",
              total: ids.length,
              completed: Math.min(ids.length, i + chunk.length),
              batchDone: b + 1,
              batchTotal: totalBatches,
            },
          }));
        }
      });
      if (seq !== scopeSeq) return;
      set({
        loading: false,
        activeOp: null,
        results: [...collected],
        message: `识别已有角色完成：${collected.length} 张`,
      });
      void get()
        .loadFeedback()
        .catch(() => {});
    } catch (e) {
      if (seq !== scopeSeq) return;
      if (isCancel(e)) set({ loading: false, activeOp: null, message: "已取消" });
      else set({ error: errorText(e), loading: false, activeOp: null });
    }
  },

  runCluster: async (requestedIds) => {
    if (get().loading || get().assigning) return;
    if (get().scopeLoading) {
      set({ error: "范围正在加载，请等待加载完成后再进行未知角色分组" });
      return;
    }
    const { assets } = get();
    const unnamedIdSet = new Set(
      assets.filter((a) => a.folder === "未命名").map((a) => a.id),
    );
    const ids = Array.from(
      new Set(
        (Array.isArray(requestedIds) ? requestedIds : []).filter(
          (id) =>
            typeof id === "number" &&
            Number.isFinite(id) &&
            unnamedIdSet.has(id),
        ),
      ),
    );
    if (ids.length < 2) {
      set({
        error:
          "未知角色分组只处理「未命名」（未指定人物）的照片，且至少需要 2 张；不会处理已归类图片。",
        message: null,
      });
      return;
    }
    const seq = scopeSeq;
    set({
      loading: true,
      groupsToken: get().groupsToken + 1,
      activeOp: { kind: "cluster", total: ids.length, completed: 0 },
      error: null,
      message: null,
      groups: [],
      clusterStats: emptyClusterIssues(),
    });
    const collected: AiClusterGroup[] = [];
    const snapshots: AiAssetMap = {};
    let noFace: number[] = [];
    let decodeFailed = emptyClusterIssues().decodeFailed;
    let doubtful: number[] = [];
    let reported = false;
    try {
      await runSeries("ai_cluster", async () => {
        // Cluster the entire selected/scoped set together in one pass so
        // similar faces are never split across arbitrary chunk boundaries.
        const res = await aiCluster(ids, 2);
        if (seq !== scopeSeq) return;
        collected.push(...(res.groups ?? []));
        Object.assign(snapshots, res.assets ?? {});
        if (Array.isArray(res.no_face) || Array.isArray(res.decode_failed)) {
          reported = true;
          noFace = mergeIdList(noFace, res.no_face);
          decodeFailed = mergeDecodeFailures(decodeFailed, res.decode_failed);
          doubtful = mergeIdList(doubtful, res.doubtful);
        }
        const stats: ClusterIssueSummary = {
          noFace: [...noFace],
          decodeFailed: [...decodeFailed],
          doubtful: [...doubtful],
          reported,
        };
        set((s) => ({
          groups: [...collected],
          resultAssets: { ...s.resultAssets, ...snapshots },
          clusterStats: stats,
          activeOp: { kind: "cluster", total: ids.length, completed: ids.length },
        }));
      });
      if (seq !== scopeSeq) return;
      set({
        loading: false,
        activeOp: null,
        groups: [...collected],
        clusterStats: {
          noFace: [...noFace],
          decodeFailed: [...decodeFailed],
          doubtful: [...doubtful],
          reported,
        },
        message: `未知角色分组完成：${collected.length} 组（共分析 ${ids.length} 张）`,
      });
    } catch (e) {
      if (seq !== scopeSeq) return;
      if (isCancel(e)) set({ loading: false, activeOp: null, message: "已取消" });
      else set({ error: errorText(e), loading: false, activeOp: null });
    }
  },

  runCalibrate: async () => {
    if (get().loading || get().assigning) return;
    const seq = scopeSeq;
    set({
      loading: true,
      activeOp: { kind: "calibrate", total: 0, completed: 0 },
      error: null,
      message: null,
    });
    try {
      const calibration = await aiCalibrate(24);
      if (seq !== scopeSeq) return;
      set({ calibration, loading: false, activeOp: null, message: "识别准确度评估完成" });
    } catch (e) {
      if (seq !== scopeSeq) return;
      if (isCancel(e)) set({ loading: false, activeOp: null, message: "已取消" });
      else set({ error: errorText(e), loading: false, activeOp: null });
    }
  },

  assignOne: async (assetId, char, suggested, score) => {
    if (get().loading || get().assigning) return;
    set({ assigning: true, error: null, message: null });
    try {
      // Move the file first; feedback is only recorded for an image that
      // actually moved (never for a failed/skipped request).
      const res = await opsAssign([assetId], char);
      const movedIds = res.moved_ids ?? (res.moved > 0 ? [assetId] : []);
      if (!movedIds.includes(assetId)) {
        throw new Error(res.failed?.[0] ?? res.skipped?.[0] ?? "指派未完成");
      }
      const action = suggested && suggested !== char ? "corrected" : "accepted";
      let feedbackError: string | null = null;
      try {
        await aiFeedbackAdd(assetId, suggested, char, action, score);
      } catch (e) {
        feedbackError = errorText(e);
      }
      const assigned = new Set(movedIds);
      set((s) => ({
        assigning: false,
        results: s.results.filter((r) => !assigned.has(r.id)),
        groups: s.groups
          .map((g) => {
            const items = g.items.filter((id) => !assigned.has(id));
            return { ...g, items, size: items.length };
          })
          .filter((g) => g.items.length >= 1),
        assets: s.assets.filter((a) => !assigned.has(a.id)),
        poolTotal: Math.max(0, s.poolTotal - res.moved),
        selectedIds: s.selectedIds.filter((id) => !assigned.has(id)),
        message: feedbackError ? null : `已指派 1 张到 ${char}`,
        error: feedbackError
          ? `已归档成功，但反馈写入失败（可重试，无需重复移动）：${feedbackError}`
          : null,
      }));
      void get()
        .loadFeedback()
        .catch(() => {});
    } catch (e) {
      set({ error: errorText(e), assigning: false });
    }
  },

  assignGroup: async (items, char) => {
    if (get().loading || get().assigning) return;
    set({ assigning: true, error: null, message: null });
    try {
      const res = await opsAssign(items, char);
      const movedIds =
        res.moved_ids ?? (res.moved > 0 ? items.slice(0, res.moved) : []);
      if (movedIds.length === 0) {
        throw new Error(
          res.failed?.[0] ?? res.skipped?.[0] ?? "指派整组未完成",
        );
      }
      const failures: string[] = [];
      if (res.failed && res.failed.length > 0) failures.push(...res.failed);
      if (res.skipped && res.skipped.length > 0 && failures.length === 0) {
        failures.push(...res.skipped.map((s) => `跳过：${s}`));
      }
      // Feedback only for the images that actually moved.
      let feedbackFailed = 0;
      for (const id of movedIds) {
        try {
          await aiFeedbackAdd(id, null, char, "accepted", null);
        } catch {
          feedbackFailed++;
        }
      }
      const assigned = new Set(movedIds);
      const movedSet = new Set(res.moved_ids ?? movedIds);
      const unresolved = items.filter((id) => !movedSet.has(id));
      set((s) => {
        const nextGroups = s.groups
          .map((g) => {
            const kept = g.items.filter((id) => !assigned.has(id));
            return { ...g, items: kept, size: kept.length };
          })
          // Keep even a singleton remainder visible for review; only drop
          // groups that are fully resolved.
          .filter((g) => g.items.length >= 1);
        const problems: string[] = [];
        if (unresolved.length > 0) {
          problems.push(
            `${unresolved.length} 张未完成${failures.length ? `：${failures.join("；")}` : ""}`,
          );
        }
        if (feedbackFailed > 0) {
          problems.push(`${feedbackFailed} 张已归档但反馈写入失败（可重试）`);
        }
        const summary = `已指派 ${movedIds.length} 张到 ${char}`;
        return {
          assigning: false,
          results: s.results.filter((r) => !assigned.has(r.id)),
          groups: nextGroups,
          assets: s.assets.filter((a) => !assigned.has(a.id)),
          resultAssets: s.resultAssets,
          poolTotal: Math.max(0, s.poolTotal - res.moved),
          selectedIds: s.selectedIds.filter((id) => !assigned.has(id)),
          message: problems.length ? null : summary,
          error: problems.length ? `${summary}；${problems.join("；")}` : null,
        };
      });
      void get()
        .loadFeedback()
        .catch(() => {});
    } catch (e) {
      set({ error: errorText(e), assigning: false });
    }
  },

  rejectOne: async (assetId, suggested, score) => {
    if (get().assigning) return;
    set({ assigning: true, error: null, message: null });
    try {
      await aiFeedbackAdd(assetId, suggested, null, "rejected", score);
    } catch (e) {
      // Do not remove the item or announce success when the write failed.
      set({
        assigning: false,
        error: `拒绝记录写入失败（可重试）：${errorText(e)}`,
      });
      return;
    }
    const key = suggested ?? "";
    set((s) => {
      const prev = s.rejected ?? {};
      const list = prev[assetId] ?? [];
      const rejected = {
        ...prev,
        [assetId]: list.includes(key) ? list : [...list, key],
      };
      return {
        assigning: false,
        rejected,
        results: s.results.filter((r) => r.id !== assetId),
        selectedIds: s.selectedIds.filter((id) => id !== assetId),
        message: "已记录拒绝",
      };
    });
    void get()
      .loadFeedback()
      .catch(() => {});
  },

  loadFeedback: async () => {
    try {
      const feedback = await aiFeedbackStats();
      set((s) => ({
        feedback,
        rejected: mergeRejected(s.rejected ?? {}, feedback),
      }));
    } catch {
      // refresh failures are non-fatal
    }
  },

  dismissMessage: () => set({ message: null }),
  dismissError: () => set({ error: null }),
}));
