import { create } from "zustand";
import type {
  AssetDto,
  KeepAssetInput,
  KeepConfirmResult,
  ScreeningDraftItemInput,
  ScreeningDraftLoadResult,
} from "@/lib/ipc";
import * as ipc from "./screeningIpc";
import {
  addRange,
  invertIds,
  keepPresent,
  nextCurrentAfterRemoval,
  popPickHistory,
  pushPickHistory,
  rangeIds,
  resolveDualCandidate,
  resolveIsolatedDeleteScope,
  resolveQuadSlots,
  sameIds,
  selectAllIds,
  stepDualCandidate,
  toggleId,
  type CompareMode,
  type DeleteScope,
  type PickHistoryEntry,
} from "./screeningLogic";

/** Page size for the per-character screening list (paginated on demand). */
export const SCREEN_PAGE_SIZE = 100;

export type ScreeningScope = "all" | "favorite" | "rating4";

export const SCREENING_SCOPES: { value: ScreeningScope; label: string }[] = [
  { value: "all", label: "全部" },
  { value: "favorite", label: "已收藏" },
  { value: "rating4", label: "4 星及以上" },
];

export type ScreeningBusy = "trash" | "assign" | "favorite" | "undo" | "keep" | "draft";

export interface ScreeningIssue {
  id: number;
  reason: string;
}

export interface ScreeningOutcome {
  kind:
    | "trash"
    | "assign"
    | "favorite"
    | "reveal"
    | "undo"
    | "guard"
    | "keep"
    | "draft"
    | "compare";
  tone: "success" | "partial" | "error" | "info";
  message: string;
  issues: ScreeningIssue[];
  /** Recycle op id, used for the "撤销移入" action on a trash result. */
  opId?: string | null;
}

export interface PendingDelete {
  ids: number[];
  scope: DeleteScope;
}

/**
 * Right-rail picked review session (V3-09): remembers the exact browse origin
 * (asset id, index, and left-grid scrollTop) so pressing Esc or removing the
 * last picked item restores the user seamlessly back to where they left off.
 */
export interface ReviewSession {
  originAssetId: number | null;
  originIndex: number;
  originScrollTop: number;
  activeId: number;
}

export interface ScreeningState {
  character: string | null;
  scope: ScreeningScope;
  assets: AssetDto[];
  total: number;
  loading: boolean;
  loadingMore: boolean;
  error: string | null;
  currentId: number | null;
  /** Good-image pick draft for the current character/scope round (isolated from delete). */
  pickedIds: number[];
  /** In-round undo stack for `pickedIds` (Ctrl+Z inside workbench). */
  pickHistory: PickHistoryEntry[];
  /** Active right-rail picked review state (V3-09). */
  reviewSession: ReviewSession | null;
  /** Multi-image compare state (V3-12 dual & V3-13 quad). */
  compareMode: CompareMode;
  comparePinnedId: number | null;
  compareCandidateId: number | null;
  compareQuadStart: number;
  compareSyncZoom: boolean;
  /** Explicit file-operation targets (isolated from `pickedIds` good-image drafts). */
  selectedIds: number[];
  anchorId: number | null;
  fullscreen: boolean;
  spaceAdvance: boolean;
  busy: ScreeningBusy | null;
  outcome: ScreeningOutcome | null;
  pendingDelete: PendingDelete | null;
  /** V3-07 persisted single-scope resume draft metadata. */
  draftVersion: number | null;
  draftSavedAt: number | null;
  draftDirty: boolean;
  restoredScrollTop: number | null;

  open: (character: string) => Promise<void>;
  close: () => void;
  setScope: (scope: ScreeningScope) => Promise<void>;
  reload: () => Promise<void>;
  loadMore: () => Promise<void>;
  setCurrent: (id: number) => void;
  step: (delta: -1 | 1) => Promise<void>;
  /** V3-10 progress bar position jump (never marks skipped items viewed/picked). */
  jumpToIndex: (targetIndex: number) => Promise<number | null>;
  /** V3-09 right-rail picked review actions. */
  enterReview: (assetId: number, originScrollTop: number) => void;
  stepReview: (delta: -1 | 1) => void;
  removeFromReview: (assetId: number) => void;
  exitReview: () => { originAssetId: number | null; originScrollTop: number } | null;
  /** V3-12 / V3-13 compare mode actions. */
  setCompareMode: (mode: CompareMode) => void;
  setComparePinned: (assetId: number) => void;
  setCompareCandidate: (assetId: number) => void;
  swapCompareSlots: () => void;
  stepCompareCandidate: (delta: -1 | 1) => Promise<void>;
  toggleCompareSyncZoom: () => void;
  replacePinnedWithCandidate: (overrideCandidateId?: number) => Promise<boolean>;
  /** Good-image draft picking actions (V3-01, isolated from delete targets). */
  pickThumb: (id: number, mods?: { ctrl?: boolean; shift?: boolean }) => void;
  togglePick: (id: number, mods?: { shift?: boolean }) => void;
  toggleCurrentPick: () => Promise<void>;
  selectAllPicks: () => void;
  invertPicks: () => void;
  clearPicks: () => void;
  undoPick: () => boolean;
  favoritePicked: () => Promise<void>;
  confirmPickedKeeps: (
    ids?: number[],
    clientRequestId?: string | null,
  ) => Promise<KeepConfirmResult | null>;
  revokeKeep: (assetIds: number[]) => Promise<void>;
  saveDraft: (scrollTop?: number) => Promise<boolean>;
  clearSavedDraft: () => Promise<void>;
  consumeRestoredScrollTop: () => void;
  assignTargets: (
    ids: number[],
    target: string,
    options?: { createCharacter?: boolean },
  ) => Promise<void>;
  /** Legacy / explicit file-op target actions (kept isolated from pickedIds). */
  clickThumb: (id: number, mods?: { ctrl?: boolean; shift?: boolean }) => void;
  toggleCheckbox: (id: number) => void;
  toggleCurrent: () => Promise<void>;
  toggleFullscreen: (open?: boolean) => void;
  requestDeleteSelected: () => void;
  requestDeleteFromContext: (id: number) => void;
  cancelDelete: () => void;
  confirmDelete: () => Promise<void>;
  favoriteSelected: () => Promise<void>;
  assignSelected: (
    target: string,
    options?: { createCharacter?: boolean },
  ) => Promise<void>;
  undoTrash: (opId: string) => Promise<void>;
  reveal: (asset: AssetDto) => Promise<void>;
  clearError: () => void;
  dismissOutcome: () => void;
  selectAll: () => void;
  invertSelection: () => void;
  clearSelection: () => void;
}

const INITIAL = {
  character: null as string | null,
  scope: "all" as ScreeningScope,
  assets: [] as AssetDto[],
  total: 0,
  loading: false,
  loadingMore: false,
  error: null as string | null,
  currentId: null as number | null,
  pickedIds: [] as number[],
  pickHistory: [] as PickHistoryEntry[],
  reviewSession: null as ReviewSession | null,
  compareMode: "single" as CompareMode,
  comparePinnedId: null as number | null,
  compareCandidateId: null as number | null,
  compareQuadStart: 0,
  compareSyncZoom: true,
  selectedIds: [] as number[],
  anchorId: null as number | null,
  fullscreen: false,
  spaceAdvance: true,
  busy: null as ScreeningBusy | null,
  outcome: null as ScreeningOutcome | null,
  pendingDelete: null as PendingDelete | null,
  draftVersion: null as number | null,
  draftSavedAt: null as number | null,
  draftDirty: false,
  restoredScrollTop: null as number | null,
};

/** Monotonic guard: stale list/scope/person responses never overwrite newer state. */
let listSeq = 0;
/**
 * Monotonic guard for mutating operations. Opening/closing a person, changing
 * the scope, or starting another op invalidates in-flight completions so a
 * stale result never overwrites a newer person's busy / pendingDelete state.
 */
let opSeq = 0;
/** Serializes draft saves so auto-save and manual save never race on expected_version. */
let draftSaveInFlight: Promise<boolean> | null = null;

function scopeKeyOf(character: string, scope: ScreeningScope): string {
  return `char:${character}|scope:${scope}`;
}

function toDraftItem(a: AssetDto): ScreeningDraftItemInput {
  return {
    asset_id: a.id,
    content_hash: a.content_hash ?? null,
    rel_path: a.rel_path,
    filename: a.filename,
    size: a.size,
    mtime: a.mtime,
  };
}

async function safeLoadDraft(
  scopeKey: string,
): Promise<ScreeningDraftLoadResult | null> {
  try {
    if (typeof ipc.loadScreeningDraft !== "function") return null;
    return await ipc.loadScreeningDraft(scopeKey);
  } catch {
    return null;
  }
}

async function safeClearDraft(scopeKey: string): Promise<void> {
  try {
    if (typeof ipc.clearScreeningDraft !== "function") return;
    await ipc.clearScreeningDraft(scopeKey);
  } catch {
    /* best-effort cleanup */
  }
}

function buildResumeOutcome(
  draft: ScreeningDraftLoadResult,
  validPickedCount: number,
  resolvedIndex: number | null,
): ScreeningOutcome | null {
  if (draft.issues.length > 0) {
    const excluded = draft.issues.filter((i) => i.kind !== "relocated");
    const relocated = draft.issues.filter((i) => i.kind === "relocated");
    const parts: string[] = [];
    if (excluded.length > 0) {
      parts.push(`${excluded.length} 张缺失/变动已移出自动勾选`);
    }
    if (relocated.length > 0) {
      parts.push(`${relocated.length} 张改名已自动跟随`);
    }
    return {
      kind: "draft",
      tone: excluded.length > 0 ? "partial" : "info",
      message: `已恢复上次断点（保留 ${validPickedCount} 张有效已挑；${parts.join("，")}）`,
      issues: draft.issues.map((i) => ({ id: i.asset_id, reason: i.message })),
    };
  }
  if (validPickedCount > 0 || (resolvedIndex !== null && resolvedIndex > 0)) {
    const posText =
      resolvedIndex !== null ? `，定位至第 ${resolvedIndex + 1} 张` : "";
    return {
      kind: "draft",
      tone: "info",
      message: `已恢复上次续筛断点（已挑 ${validPickedCount} 张${posText}）`,
      issues: [],
    };
  }
  return null;
}

function errText(e: unknown): string {
  if (e instanceof Error) return e.message || String(e);
  return String(e);
}

function listParams(
  character: string,
  scope: ScreeningScope,
  offset: number,
  limit = SCREEN_PAGE_SIZE,
) {
  return {
    folder: character,
    favorite: scope === "favorite" ? true : null,
    minRating: scope === "rating4" ? 4 : null,
    limit,
    offset,
  };
}

function itemFailureReason(result: string, error: string | null): string {
  if (error && error.trim()) return error;
  switch (result) {
    case "failed":
      return "文件移动失败";
    case "conflict":
      return "目标位置存在冲突";
    case "skipped":
      return "已跳过";
    case "missing":
      return "原文件缺失";
    default:
      return `未移动（${result || "未知状态"}）`;
  }
}

/**
 * Refill the next page after a move. If the current image was the last loaded
 * item and got moved away, the "next image" lives on the following page: once
 * it arrives, advance to its first item (unless the user already picked one).
 */
function refillAfterRemoval(
  set: (partial: Partial<ScreeningState>) => void,
  get: () => ScreeningState,
  opToken: number,
  beforeLen: number,
  advanceToNewPage: boolean,
  fallbackCurrent: number | null,
): void {
  if (get().assets.length >= get().total) return;
  if (!advanceToNewPage) {
    void get().loadMore();
    return;
  }
  void get()
    .loadMore()
    .then(() => {
      if (opToken !== opSeq) return;
      const after = get();
      if (
        after.assets.length > beforeLen &&
        after.currentId === fallbackCurrent
      ) {
        set({ currentId: after.assets[beforeLen].id });
      }
    });
}

export const useScreeningStore = create<ScreeningState>((set, get) => ({
  ...INITIAL,

  open: async (character) => {
    const seq = ++listSeq;
    opSeq++;
    set({
      ...INITIAL,
      character,
      scope: "all",
      loading: true,
    });
    try {
      const scopeKey = scopeKeyOf(character, "all");
      const [firstList, draft, advance] = await Promise.all([
        ipc.listScreeningAssets(listParams(character, "all", 0)),
        safeLoadDraft(scopeKey),
        ipc.readSpaceAdvance().catch(() => true),
      ]);
      if (seq !== listSeq) return;
      let list = firstList;
      if (
        draft?.found &&
        draft.recommended_limit > list.items.length &&
        list.items.length < list.total
      ) {
        const expandedLimit = Math.max(
          SCREEN_PAGE_SIZE,
          draft.recommended_limit,
        );
        list = await ipc.listScreeningAssets(
          listParams(character, "all", 0, expandedLimit),
        );
        if (seq !== listSeq) return;
      }
      if (draft?.found) {
        const validPicked = keepPresent(draft.valid_picked_ids, list.items);
        const resolvedCurrent =
          draft.resolved_current_id !== null &&
          list.items.some((a) => a.id === draft.resolved_current_id)
            ? draft.resolved_current_id
            : (list.items[0]?.id ?? null);
        const resolvedAnchor =
          draft.anchor_asset_id !== null &&
          list.items.some((a) => a.id === draft.anchor_asset_id)
            ? draft.anchor_asset_id
            : null;
        const resolvedIdx =
          resolvedCurrent !== null
            ? list.items.findIndex((a) => a.id === resolvedCurrent)
            : null;
        set({
          assets: list.items,
          total: list.total,
          currentId: resolvedCurrent,
          pickedIds: validPicked,
          anchorId: resolvedAnchor,
          draftVersion: draft.version,
          draftSavedAt: draft.updated_at,
          draftDirty: false,
          restoredScrollTop: draft.scroll_top > 0 ? draft.scroll_top : null,
          outcome: buildResumeOutcome(
            draft,
            validPicked.length,
            resolvedIdx !== null && resolvedIdx >= 0 ? resolvedIdx : draft.resolved_current_index,
          ),
          loading: false,
          spaceAdvance: advance !== false,
        });
        return;
      }
      set({
        assets: list.items,
        total: list.total,
        currentId: list.items[0]?.id ?? null,
        loading: false,
        spaceAdvance: advance !== false,
      });
    } catch (e) {
      if (seq === listSeq) set({ error: errText(e), loading: false });
    }
  },

  close: () => {
    listSeq++;
    opSeq++;
    set({ ...INITIAL });
  },

  setScope: async (scope) => {
    const s = get();
    if (!s.character || s.scope === scope) return;
    const character = s.character;
    const seq = ++listSeq;
    opSeq++;
    set({
      scope,
      assets: [],
      total: 0,
      loading: true,
      loadingMore: false,
      error: null,
      currentId: null,
      pickedIds: [],
      pickHistory: [],
      reviewSession: null,
      compareMode: "single",
      comparePinnedId: null,
      compareCandidateId: null,
      compareQuadStart: 0,
      selectedIds: [],
      anchorId: null,
      outcome: null,
      pendingDelete: null,
      busy: null,
      draftVersion: null,
      draftSavedAt: null,
      draftDirty: false,
      restoredScrollTop: null,
    });
    try {
      const scopeKey = scopeKeyOf(character, scope);
      const [firstList, draft] = await Promise.all([
        ipc.listScreeningAssets(listParams(character, scope, 0)),
        safeLoadDraft(scopeKey),
      ]);
      if (seq !== listSeq) return;
      let list = firstList;
      if (
        draft?.found &&
        draft.recommended_limit > list.items.length &&
        list.items.length < list.total
      ) {
        const expandedLimit = Math.max(
          SCREEN_PAGE_SIZE,
          draft.recommended_limit,
        );
        list = await ipc.listScreeningAssets(
          listParams(character, scope, 0, expandedLimit),
        );
        if (seq !== listSeq) return;
      }
      if (draft?.found) {
        const validPicked = keepPresent(draft.valid_picked_ids, list.items);
        const resolvedCurrent =
          draft.resolved_current_id !== null &&
          list.items.some((a) => a.id === draft.resolved_current_id)
            ? draft.resolved_current_id
            : (list.items[0]?.id ?? null);
        const resolvedAnchor =
          draft.anchor_asset_id !== null &&
          list.items.some((a) => a.id === draft.anchor_asset_id)
            ? draft.anchor_asset_id
            : null;
        const resolvedIdx =
          resolvedCurrent !== null
            ? list.items.findIndex((a) => a.id === resolvedCurrent)
            : null;
        set({
          assets: list.items,
          total: list.total,
          currentId: resolvedCurrent,
          pickedIds: validPicked,
          anchorId: resolvedAnchor,
          draftVersion: draft.version,
          draftSavedAt: draft.updated_at,
          draftDirty: false,
          restoredScrollTop: draft.scroll_top > 0 ? draft.scroll_top : null,
          outcome: buildResumeOutcome(
            draft,
            validPicked.length,
            resolvedIdx !== null && resolvedIdx >= 0 ? resolvedIdx : draft.resolved_current_index,
          ),
          loading: false,
        });
        return;
      }
      set({
        assets: list.items,
        total: list.total,
        currentId: list.items[0]?.id ?? null,
        loading: false,
      });
    } catch (e) {
      if (seq === listSeq) set({ error: errText(e), loading: false });
    }
  },

  reload: async () => {
    const s = get();
    if (!s.character) return;
    const character = s.character;
    const scope = s.scope;
    const seq = ++listSeq;
    const limit = Math.max(SCREEN_PAGE_SIZE, s.assets.length);
    try {
      const list = await ipc.listScreeningAssets(
        listParams(character, scope, 0, limit),
      );
      if (seq !== listSeq) return;
      const cur = get();
      const currentId =
        cur.currentId !== null && list.items.some((a) => a.id === cur.currentId)
          ? cur.currentId
          : (list.items[0]?.id ?? null);
      const anchorId =
        cur.anchorId !== null && list.items.some((a) => a.id === cur.anchorId)
          ? cur.anchorId
          : null;
      set({
        assets: list.items,
        total: list.total,
        pickedIds: keepPresent(cur.pickedIds, list.items),
        selectedIds: keepPresent(cur.selectedIds, list.items),
        anchorId,
        currentId,
        loading: false,
        loadingMore: false,
        error: null,
      });
    } catch (e) {
      if (seq === listSeq) set({ error: errText(e) });
    }
  },

  loadMore: async () => {
    const s = get();
    if (
      !s.character ||
      s.loading ||
      s.loadingMore ||
      s.assets.length >= s.total
    )
      return;
    const character = s.character;
    const scope = s.scope;
    const offset = s.assets.length;
    const seq = listSeq;
    set({ loadingMore: true });
    try {
      const list = await ipc.listScreeningAssets(
        listParams(character, scope, offset),
      );
      if (seq !== listSeq) return;
      const cur = get();
      const seen = new Set(cur.assets.map((a) => a.id));
      const appended = list.items.filter((a) => !seen.has(a.id));
      set({
        assets: [...cur.assets, ...appended],
        total: list.total,
        loadingMore: false,
      });
    } catch (e) {
      if (seq === listSeq) set({ loadingMore: false, error: errText(e) });
    }
  },

  setCurrent: (id) => {
    if (get().assets.some((a) => a.id === id)) set({ currentId: id });
  },

  step: async (delta) => {
    const s = get();
    if (s.assets.length === 0) return;
    const idx =
      s.currentId === null
        ? -1
        : s.assets.findIndex((a) => a.id === s.currentId);
    if (idx < 0) {
      set({ currentId: s.assets[0].id });
      return;
    }
    const next = idx + delta;
    if (next >= s.assets.length) {
      // At the end of the loaded page: fetch the next page, then continue.
      if (s.assets.length < s.total) {
        await get().loadMore();
        const after = get();
        if (after.assets[next]) set({ currentId: after.assets[next].id });
      }
      return;
    }
    if (next < 0) return;
    set({ currentId: s.assets[next].id });
  },

  jumpToIndex: async (targetIndex) => {
    const s = get();
    if (!s.character || s.total <= 0) return null;
    const idx = Math.max(0, Math.min(Math.floor(targetIndex), s.total - 1));
    if (idx < s.assets.length) {
      const targetId = s.assets[idx].id;
      set({ currentId: targetId, reviewSession: null });
      return targetId;
    }
    if (s.assets.length >= s.total) {
      const fallback = s.assets[s.assets.length - 1]?.id ?? null;
      if (fallback !== null) set({ currentId: fallback, reviewSession: null });
      return fallback;
    }
    const character = s.character;
    const scope = s.scope;
    const seq = listSeq;
    const neededLimit = Math.min(
      s.total,
      Math.max(
        SCREEN_PAGE_SIZE,
        Math.ceil((idx + 1) / SCREEN_PAGE_SIZE) * SCREEN_PAGE_SIZE,
      ),
    );
    set({ loadingMore: true, reviewSession: null });
    try {
      const list = await ipc.listScreeningAssets(
        listParams(character, scope, 0, neededLimit),
      );
      if (seq !== listSeq) return null;
      const clampedIdx = Math.min(idx, Math.max(0, list.items.length - 1));
      const targetId = list.items[clampedIdx]?.id ?? get().currentId;
      set({
        assets: list.items,
        total: list.total,
        currentId: targetId,
        loadingMore: false,
      });
      return targetId;
    } catch (e) {
      if (seq === listSeq) set({ loadingMore: false, error: errText(e) });
      return null;
    }
  },

  enterReview: (assetId, originScrollTop) => {
    const s = get();
    if (!s.pickedIds.includes(assetId) || !s.assets.some((a) => a.id === assetId)) {
      return;
    }
    if (s.reviewSession) {
      set({
        reviewSession: {
          ...s.reviewSession,
          activeId: assetId,
        },
      });
      return;
    }
    const originIndex =
      s.currentId !== null
        ? Math.max(
            0,
            s.assets.findIndex((a) => a.id === s.currentId),
          )
        : 0;
    set({
      reviewSession: {
        originAssetId: s.currentId,
        originIndex,
        originScrollTop: Math.max(0, Math.round(originScrollTop)),
        activeId: assetId,
      },
    });
  },

  stepReview: (delta) => {
    const s = get();
    const rs = s.reviewSession;
    if (!rs || s.pickedIds.length === 0) return;
    const idx = s.pickedIds.indexOf(rs.activeId);
    if (idx < 0) {
      set({ reviewSession: { ...rs, activeId: s.pickedIds[0] } });
      return;
    }
    const next = Math.max(0, Math.min(s.pickedIds.length - 1, idx + delta));
    if (next === idx) return;
    set({ reviewSession: { ...rs, activeId: s.pickedIds[next] } });
  },

  removeFromReview: (assetId) => {
    const s = get();
    const idx = s.pickedIds.indexOf(assetId);
    if (idx < 0) return;
    const nextPicked = s.pickedIds.filter((id) => id !== assetId);
    const nextHistory = pushPickHistory(s.pickHistory, {
      pickedIds: s.pickedIds,
      anchorId: s.anchorId,
      currentId: s.currentId,
    });
    const rs = s.reviewSession;
    if (!rs) {
      set({ pickedIds: nextPicked, pickHistory: nextHistory });
      return;
    }
    if (nextPicked.length === 0) {
      const restoredId =
        rs.originAssetId !== null && s.assets.some((a) => a.id === rs.originAssetId)
          ? rs.originAssetId
          : (s.assets[Math.min(rs.originIndex, Math.max(0, s.assets.length - 1))]?.id ??
              s.currentId);
      set({
        pickedIds: [],
        pickHistory: nextHistory,
        reviewSession: null,
        currentId: restoredId,
        restoredScrollTop: rs.originScrollTop,
      });
      return;
    }
    const nextActiveId =
      rs.activeId === assetId
        ? nextPicked[Math.min(idx, nextPicked.length - 1)]
        : rs.activeId;
    set({
      pickedIds: nextPicked,
      pickHistory: nextHistory,
      reviewSession: { ...rs, activeId: nextActiveId },
    });
  },

  exitReview: () => {
    const s = get();
    const rs = s.reviewSession;
    if (!rs) return null;
    const restoredId =
      rs.originAssetId !== null && s.assets.some((a) => a.id === rs.originAssetId)
        ? rs.originAssetId
        : (s.assets[Math.min(rs.originIndex, Math.max(0, s.assets.length - 1))]?.id ??
            s.currentId);
    set({
      reviewSession: null,
      currentId: restoredId,
      restoredScrollTop: rs.originScrollTop,
    });
    return {
      originAssetId: restoredId,
      originScrollTop: rs.originScrollTop,
    };
  },

  setCompareMode: (mode) => {
    const s = get();
    if (mode === "single") {
      const nextCurrent =
        s.comparePinnedId !== null &&
        s.assets.some((a) => a.id === s.comparePinnedId)
          ? s.comparePinnedId
          : s.currentId;
      set({
        compareMode: "single",
        currentId: nextCurrent,
      });
      return;
    }
    const baseId =
      s.reviewSession?.activeId ??
      (s.compareMode !== "single" &&
      s.comparePinnedId !== null &&
      s.assets.some((a) => a.id === s.comparePinnedId)
        ? s.comparePinnedId
        : s.currentId) ??
      s.assets[0]?.id ??
      null;
    if (mode === "dual") {
      const cand = resolveDualCandidate(s.assets, baseId, s.compareCandidateId);
      set({
        compareMode: "dual",
        comparePinnedId: baseId,
        compareCandidateId: cand,
        reviewSession: null,
      });
      return;
    }
    // quad mode: slot 0 pinned to baseId, candidates start cleanly without duplicates.
    const pool = s.assets.filter((a) => a.id !== baseId);
    const curPoolIdx =
      s.compareCandidateId !== null
        ? Math.max(
            0,
            pool.findIndex((a) => a.id === s.compareCandidateId),
          )
        : 0;
    set({
      compareMode: "quad",
      comparePinnedId: baseId,
      compareQuadStart: Math.max(0, curPoolIdx),
      reviewSession: null,
    });
  },

  setComparePinned: (assetId) => {
    const s = get();
    if (!s.assets.some((a) => a.id === assetId)) return;
    const prevPinned = s.comparePinnedId;
    const nextCand =
      s.compareCandidateId === assetId
        ? resolveDualCandidate(s.assets, assetId, prevPinned)
        : resolveDualCandidate(s.assets, assetId, s.compareCandidateId);
    set({
      comparePinnedId: assetId,
      compareCandidateId: nextCand,
      currentId: assetId,
    });
  },

  setCompareCandidate: (assetId) => {
    const s = get();
    if (
      assetId === s.comparePinnedId ||
      !s.assets.some((a) => a.id === assetId)
    ) {
      return;
    }
    set({ compareCandidateId: assetId });
  },

  swapCompareSlots: () => {
    const s = get();
    if (s.comparePinnedId === null || s.compareCandidateId === null) return;
    set({
      comparePinnedId: s.compareCandidateId,
      compareCandidateId: s.comparePinnedId,
      currentId: s.compareCandidateId,
    });
  },

  stepCompareCandidate: async (delta) => {
    const s = get();
    if (s.compareMode === "single") {
      await get().step(delta);
      return;
    }
    if (s.compareMode === "dual") {
      const res = stepDualCandidate(
        s.assets,
        s.comparePinnedId,
        s.compareCandidateId,
        delta,
      );
      if (res.nextId !== null) {
        set({ compareCandidateId: res.nextId });
        return;
      }
      if (res.needsLoadMore && s.assets.length < s.total) {
        await get().loadMore();
        const after = get();
        const retry = stepDualCandidate(
          after.assets,
          after.comparePinnedId,
          after.compareCandidateId,
          delta,
        );
        if (retry.nextId !== null) {
          set({ compareCandidateId: retry.nextId });
        }
      }
      return;
    }
    // quad mode: advance/rewind candidate window by 3 slots (preserving pinned slot 0).
    const stepSize = s.comparePinnedId !== null ? 3 : 4;
    const poolLen = s.assets.filter((a) => a.id !== s.comparePinnedId).length;
    const nextStart = s.compareQuadStart + delta * stepSize;
    if (delta > 0 && nextStart + stepSize > poolLen && s.assets.length < s.total) {
      await get().loadMore();
    }
    const after = get();
    const afterPoolLen = after.assets.filter(
      (a) => a.id !== after.comparePinnedId,
    ).length;
    const maxStart = Math.max(0, afterPoolLen - stepSize);
    const clamped = Math.max(0, Math.min(nextStart, maxStart));
    set({ compareQuadStart: clamped });
  },

  toggleCompareSyncZoom: () => {
    set((s) => ({ compareSyncZoom: !s.compareSyncZoom }));
  },

  replacePinnedWithCandidate: async (overrideCandidateId) => {
    const s = get();
    const candId =
      overrideCandidateId ??
      (s.compareMode === "dual"
        ? s.compareCandidateId
        : resolveQuadSlots(s.assets, s.compareQuadStart, s.comparePinnedId)[1]);
    if (
      candId === null ||
      candId === s.comparePinnedId ||
      !s.assets.some((a) => a.id === candId)
    ) {
      return false;
    }
    const prevPinned = s.comparePinnedId;
    const prevCompare = {
      mode: s.compareMode,
      pinnedId: s.comparePinnedId,
      candidateId: s.compareCandidateId,
      quadStart: s.compareQuadStart,
    };
    // V3-12 red line: E replace ONLY updates in-round draft `pickedIds` & slots,
    // NEVER touching persisted `kept` / `favorite` or disk files.
    const withoutOldPin =
      prevPinned !== null
        ? s.pickedIds.filter((id) => id !== prevPinned)
        : [...s.pickedIds];
    const nextPicked = withoutOldPin.includes(candId)
      ? withoutOldPin
      : [...withoutOldPin, candId];
    const nextHistory = pushPickHistory(s.pickHistory, {
      pickedIds: s.pickedIds,
      anchorId: s.anchorId,
      currentId: s.currentId,
      compare: prevCompare,
    });

    // Advance right candidate to the next distinct asset after `candId`.
    let nextCandidate: number | null = null;
    if (s.compareMode === "dual") {
      const stepRes = stepDualCandidate(s.assets, candId, candId, 1);
      if (stepRes.nextId !== null) {
        nextCandidate = stepRes.nextId;
      } else if (stepRes.needsLoadMore && s.assets.length < s.total) {
        await get().loadMore();
        const afterLoad = get();
        const retry = stepDualCandidate(afterLoad.assets, candId, candId, 1);
        nextCandidate =
          retry.nextId ?? resolveDualCandidate(afterLoad.assets, candId, prevPinned);
      } else {
        nextCandidate = resolveDualCandidate(s.assets, candId, prevPinned);
      }
    } else {
      nextCandidate = resolveDualCandidate(s.assets, candId, prevPinned);
    }

    set({
      pickedIds: nextPicked,
      pickHistory: nextHistory,
      comparePinnedId: candId,
      compareCandidateId: nextCandidate,
      currentId: candId,
      anchorId: candId,
      outcome: {
        kind: "compare",
        tone: "info",
        message: "已用候选替换固定图（仅更新本轮草稿，已有保留与爱心不变，Ctrl+Z 可恢复）",
        issues: [],
      },
    });
    return true;
  },

  pickThumb: (id, mods) => {
    const s = get();
    if (!s.assets.some((a) => a.id === id)) return;
    if (mods?.shift) {
      if (s.anchorId !== null && s.anchorId !== id) {
        const range = rangeIds(s.assets, s.anchorId, id);
        if (range.length > 0) {
          const nextPicked = addRange(s.pickedIds, range);
          set({
            pickedIds: nextPicked,
            pickHistory: sameIds(s.pickedIds, nextPicked)
              ? s.pickHistory
              : pushPickHistory(s.pickHistory, {
                  pickedIds: s.pickedIds,
                  anchorId: s.anchorId,
                  currentId: s.currentId,
                }),
            currentId: id,
          });
          return;
        }
      }
      if (s.anchorId === null) {
        const nextPicked = toggleId(s.pickedIds, id);
        set({
          pickedIds: nextPicked,
          pickHistory: pushPickHistory(s.pickHistory, {
            pickedIds: s.pickedIds,
            anchorId: s.anchorId,
            currentId: s.currentId,
          }),
          currentId: id,
          anchorId: id,
        });
        return;
      }
      set({ currentId: id, anchorId: id });
      return;
    }
    if (mods?.ctrl) {
      const nextPicked = toggleId(s.pickedIds, id);
      set({
        pickedIds: nextPicked,
        pickHistory: pushPickHistory(s.pickHistory, {
          pickedIds: s.pickedIds,
          anchorId: s.anchorId,
          currentId: s.currentId,
        }),
        currentId: id,
        anchorId: id,
      });
      return;
    }
    // Plain click: update preview & range anchor, exit review mode, keep all picks intact.
    set({ currentId: id, anchorId: id, reviewSession: null });
  },

  togglePick: (id, mods) => {
    const s = get();
    if (!s.assets.some((a) => a.id === id)) return;
    if (mods?.shift && s.anchorId !== null && s.anchorId !== id) {
      const range = rangeIds(s.assets, s.anchorId, id);
      if (range.length > 0) {
        const nextPicked = addRange(s.pickedIds, range);
        set({
          pickedIds: nextPicked,
          pickHistory: sameIds(s.pickedIds, nextPicked)
            ? s.pickHistory
            : pushPickHistory(s.pickHistory, {
                pickedIds: s.pickedIds,
                anchorId: s.anchorId,
                currentId: s.currentId,
              }),
        });
        return;
      }
    }
    if (s.reviewSession && s.pickedIds.includes(id)) {
      get().removeFromReview(id);
      return;
    }
    const nextPicked = toggleId(s.pickedIds, id);
    set({
      pickedIds: nextPicked,
      anchorId: id,
      pickHistory: pushPickHistory(s.pickHistory, {
        pickedIds: s.pickedIds,
        anchorId: s.anchorId,
        currentId: s.currentId,
      }),
    });
  },

  toggleCurrentPick: async () => {
    const s = get();
    if (s.currentId === null) return;
    const id = s.currentId;
    const nextPicked = toggleId(s.pickedIds, id);
    set({
      pickedIds: nextPicked,
      anchorId: id,
      pickHistory: pushPickHistory(s.pickHistory, {
        pickedIds: s.pickedIds,
        anchorId: s.anchorId,
        currentId: s.currentId,
      }),
    });
    if (s.spaceAdvance) await get().step(1);
  },

  selectAllPicks: () => {
    const s = get();
    const next = selectAllIds(s.assets);
    if (sameIds(s.pickedIds, next)) return;
    set({
      pickedIds: next,
      pickHistory: pushPickHistory(s.pickHistory, {
        pickedIds: s.pickedIds,
        anchorId: s.anchorId,
        currentId: s.currentId,
      }),
      anchorId: s.anchorId ?? s.assets[0]?.id ?? null,
    });
  },

  invertPicks: () => {
    const s = get();
    const next = invertIds(s.assets, s.pickedIds);
    if (sameIds(s.pickedIds, next)) return;
    set({
      pickedIds: next,
      pickHistory: pushPickHistory(s.pickHistory, {
        pickedIds: s.pickedIds,
        anchorId: s.anchorId,
        currentId: s.currentId,
      }),
      anchorId: next[0] ?? null,
    });
  },

  clearPicks: () => {
    const s = get();
    if (s.pickedIds.length === 0) return;
    const rs = s.reviewSession;
    const restoredId =
      rs && rs.originAssetId !== null && s.assets.some((a) => a.id === rs.originAssetId)
        ? rs.originAssetId
        : s.currentId;
    set({
      pickedIds: [],
      pickHistory: pushPickHistory(s.pickHistory, {
        pickedIds: s.pickedIds,
        anchorId: s.anchorId,
        currentId: s.currentId,
      }),
      anchorId: null,
      reviewSession: null,
      currentId: restoredId,
      ...(rs ? { restoredScrollTop: rs.originScrollTop } : {}),
    });
  },

  undoPick: () => {
    const s = get();
    const { entry, history } = popPickHistory(s.pickHistory);
    if (!entry) {
      set({
        outcome: {
          kind: "undo",
          tone: "info",
          message: "本轮无可撤销的挑选",
          issues: [],
        },
      });
      return false;
    }
    const restoredPicked = keepPresent(entry.pickedIds, s.assets);
    const restoredCurrent =
      entry.currentId !== null && s.assets.some((a) => a.id === entry.currentId)
        ? entry.currentId
        : s.currentId;
    const restoredAnchor =
      entry.anchorId !== null && s.assets.some((a) => a.id === entry.anchorId)
        ? entry.anchorId
        : null;
    let nextReview: ReviewSession | null = s.reviewSession;
    let nextRestoredScroll = s.restoredScrollTop;
    let nextCurrent = restoredCurrent;
    const prevReview = s.reviewSession;
    if (prevReview) {
      if (restoredPicked.length === 0) {
        nextCurrent =
          prevReview.originAssetId !== null &&
          s.assets.some((a) => a.id === prevReview.originAssetId)
            ? prevReview.originAssetId
            : restoredCurrent;
        nextRestoredScroll = prevReview.originScrollTop;
        nextReview = null;
      } else if (!restoredPicked.includes(prevReview.activeId)) {
        nextReview = { ...prevReview, activeId: restoredPicked[0] };
      }
    }
    const cmp = entry.compare;
    const comparePatch = cmp
      ? {
          compareMode: cmp.mode,
          comparePinnedId:
            cmp.pinnedId !== null && s.assets.some((a) => a.id === cmp.pinnedId)
              ? cmp.pinnedId
              : null,
          compareCandidateId:
            cmp.candidateId !== null &&
            s.assets.some((a) => a.id === cmp.candidateId)
              ? cmp.candidateId
              : null,
          compareQuadStart: cmp.quadStart,
        }
      : {};
    set({
      pickedIds: restoredPicked,
      pickHistory: history,
      currentId: nextCurrent,
      anchorId: restoredAnchor,
      reviewSession: nextReview,
      restoredScrollTop: nextRestoredScroll,
      ...comparePatch,
      outcome: {
        kind: "undo",
        tone: "success",
        message: cmp
          ? `已撤销替换并恢复双图与草稿（当前已挑 ${restoredPicked.length} 张）`
          : `已撤销上一步挑选（当前已挑 ${restoredPicked.length} 张）`,
        issues: [],
      },
    });
    return true;
  },

  favoritePicked: async () => {
    const s = get();
    if (s.pickedIds.length === 0 || s.busy) return;
    const ids = [...s.pickedIds];
    const character = s.character;
    const unfavorited = s.assets.filter(
      (a) => ids.includes(a.id) && a.favorite !== 1,
    );
    if (unfavorited.length === 0) {
      set({
        outcome: {
          kind: "favorite",
          tone: "success",
          message: "所挑图片均已收藏",
          issues: [],
        },
      });
      return;
    }
    const opToken = ++opSeq;
    set({ busy: "favorite", outcome: null });
    try {
      await ipc.favoriteScreeningAssets(ids);
      if (opToken !== opSeq || get().character !== character) return;
      const idSet = new Set(ids);
      set({
        assets: get().assets.map((a) =>
          idSet.has(a.id)
            ? { ...a, favorite: 1, kept: 1, keep_content_changed: false }
            : a,
        ),
        busy: null,
        outcome: {
          kind: "favorite",
          tone: "success",
          message: `已收藏 ${unfavorited.length} 张（已同步获得普通保留保护）`,
          issues: [],
        },
      });
    } catch (e) {
      if (opToken !== opSeq || get().character !== character) return;
      const reason = errText(e);
      set({
        busy: null,
        outcome: {
          kind: "favorite",
          tone: "error",
          message: `收藏失败：${reason}`,
          issues: ids.map((id) => ({ id, reason })),
        },
      });
    }
  },

  confirmPickedKeeps: async (explicitIds, clientRequestId) => {
    const s = get();
    if (s.busy) return null;
    const raw = explicitIds ?? s.pickedIds;
    const unique: number[] = [];
    const seen = new Set<number>();
    for (const id of raw) {
      if (!seen.has(id)) {
        seen.add(id);
        unique.push(id);
      }
    }
    if (unique.length === 0) return null;
    const character = s.character;
    const scopeKey = character ? `char:${character}|scope:${s.scope}` : null;
    const items: KeepAssetInput[] = unique.map((id) => {
      const a = s.assets.find((x) => x.id === id);
      return {
        asset_id: id,
        expected_hash: a?.content_hash ?? null,
      };
    });
    const opToken = ++opSeq;
    set({ busy: "keep", outcome: null });
    try {
      const res = await ipc.confirmScreeningKeeps(
        items,
        scopeKey,
        clientRequestId ?? null,
      );
      if (opToken !== opSeq || get().character !== character) return null;
      if (res.rejected && res.rejected.length > 0) {
        set({
          busy: null,
          outcome: {
            kind: "keep",
            tone: "error",
            message: `确认保留未执行：${res.rejected.length} 张失效或内容已变化，本轮草稿已保留`,
            issues: res.rejected.map((r) => ({
              id: r.asset_id,
              reason: r.message,
            })),
          },
        });
        return res;
      }
      const idSet = new Set(unique);
      set({
        assets: get().assets.map((a) =>
          idSet.has(a.id)
            ? { ...a, kept: 1, keep_content_changed: false }
            : a,
        ),
        pickedIds: [],
        pickHistory: [],
        reviewSession: null,
        anchorId: null,
        draftVersion: null,
        draftSavedAt: null,
        draftDirty: false,
        busy: null,
        outcome: {
          kind: "keep",
          tone: "success",
          message:
            res.already_kept > 0
              ? `已确认普通保留 ${res.effective_total} 张（新增 ${res.newly_kept}，原已保留 ${res.already_kept}，未动原图与爱心）`
              : `已确认普通保留 ${res.effective_total} 张（未动原图与爱心）`,
          issues: [],
        },
      });
      if (scopeKey) {
        void safeClearDraft(scopeKey);
      }
      return res;
    } catch (e) {
      if (opToken !== opSeq || get().character !== character) return null;
      const reason = errText(e);
      set({
        busy: null,
        outcome: {
          kind: "keep",
          tone: "error",
          message: `确认保留失败，本轮草稿已保留：${reason}`,
          issues: unique.map((id) => ({ id, reason })),
        },
      });
      throw e;
    }
  },

  revokeKeep: async (assetIds) => {
    const s = get();
    if (s.busy || assetIds.length === 0) return;
    const unique = Array.from(new Set(assetIds));
    const character = s.character;
    const opToken = ++opSeq;
    set({ busy: "keep", outcome: null });
    try {
      const res = await ipc.revokeScreeningKeeps(unique);
      if (opToken !== opSeq || get().character !== character) return;
      const idSet = new Set(unique);
      const favNote =
        res.still_favorited_ids.length > 0
          ? `（其中 ${res.still_favorited_ids.length} 张仍保留爱心，未移动原图）`
          : "（未移动原图）";
      set({
        assets: get().assets.map((a) =>
          idSet.has(a.id)
            ? { ...a, kept: 0, keep_content_changed: false }
            : a,
        ),
        busy: null,
        outcome: {
          kind: "keep",
          tone: "info",
          message: `已取消 ${res.revoked} 张普通保留${favNote}`,
          issues: [],
        },
      });
    } catch (e) {
      if (opToken !== opSeq || get().character !== character) return;
      const reason = errText(e);
      set({
        busy: null,
        outcome: {
          kind: "keep",
          tone: "error",
          message: `取消普通保留失败：${reason}`,
          issues: unique.map((id) => ({ id, reason })),
        },
      });
    }
  },

  saveDraft: async (scrollTop = 0) => {
    if (draftSaveInFlight) {
      await draftSaveInFlight.catch(() => false);
    }
    const s = get();
    if (!s.character) return false;
    if (typeof ipc.saveScreeningDraft !== "function") return false;
    const seq = listSeq;
    const character = s.character;
    const scope = s.scope;
    const scopeKey = scopeKeyOf(character, scope);
    const currentAsset =
      s.currentId !== null
        ? (s.assets.find((a) => a.id === s.currentId) ?? null)
        : null;
    const items = s.pickedIds
      .map((id) => s.assets.find((a) => a.id === id))
      .filter((a): a is AssetDto => Boolean(a))
      .map(toDraftItem);

    const run = (async (): Promise<boolean> => {
      try {
        const res = await ipc.saveScreeningDraft({
          scope_key: scopeKey,
          character_name: character,
          filter_scope: scope,
          expected_version: s.draftVersion,
          current: currentAsset ? toDraftItem(currentAsset) : null,
          anchor_asset_id: s.anchorId,
          scroll_top: Math.max(0, Math.round(scrollTop)),
          loaded_count: Math.max(SCREEN_PAGE_SIZE, s.assets.length),
          total_snapshot: s.total,
          items,
        });
        if (seq !== listSeq || get().character !== character || get().scope !== scope) {
          return false;
        }
        set({
          draftVersion: res.version,
          draftSavedAt: res.updated_at,
          draftDirty: false,
        });
        return true;
      } catch (e) {
        if (seq !== listSeq || get().character !== character || get().scope !== scope) {
          return false;
        }
        const reason = errText(e);
        set({
          outcome: {
            kind: "draft",
            tone: "error",
            message: reason.includes("VERSION_CONFLICT")
              ? "草稿版本冲突，未覆盖较新断点；请刷新后再试"
              : `暂存断点失败（本地草稿已保留）：${reason}`,
            issues: [],
          },
        });
        return false;
      }
    })();

    draftSaveInFlight = run;
    try {
      return await run;
    } finally {
      if (draftSaveInFlight === run) draftSaveInFlight = null;
    }
  },

  clearSavedDraft: async () => {
    const s = get();
    if (!s.character) return;
    const scopeKey = scopeKeyOf(s.character, s.scope);
    await safeClearDraft(scopeKey);
    if (get().character === s.character && get().scope === s.scope) {
      set({
        draftVersion: null,
        draftSavedAt: null,
        draftDirty: false,
      });
    }
  },

  consumeRestoredScrollTop: () => {
    if (get().restoredScrollTop !== null) {
      set({ restoredScrollTop: null });
    }
  },

  clickThumb: (id, mods) => {
    const s = get();
    if (!s.assets.some((a) => a.id === id)) return;
    if (mods?.shift) {
      if (s.anchorId !== null && s.anchorId !== id) {
        const range = rangeIds(s.assets, s.anchorId, id);
        if (range.length > 0) {
          set({ selectedIds: addRange(s.selectedIds, range), currentId: id });
          return;
        }
      }
      if (s.anchorId === null) {
        set({
          selectedIds: toggleId(s.selectedIds, id),
          currentId: id,
          anchorId: id,
        });
        return;
      }
      // Anchor not in the loaded window: preview only, keep selection intact.
      set({ currentId: id, anchorId: id });
      return;
    }
    if (mods?.ctrl) {
      set({
        selectedIds: toggleId(s.selectedIds, id),
        currentId: id,
        anchorId: id,
      });
      return;
    }
    // Plain click: update preview, keep every selection, become range anchor.
    set({ currentId: id, anchorId: id });
  },

  toggleCheckbox: (id) => {
    const s = get();
    if (!s.assets.some((a) => a.id === id)) return;
    set({ selectedIds: toggleId(s.selectedIds, id) });
  },

  toggleCurrent: async () => {
    const s = get();
    if (s.currentId === null) return;
    const id = s.currentId;
    set({ selectedIds: toggleId(s.selectedIds, id) });
    if (s.spaceAdvance) await get().step(1);
  },

  toggleFullscreen: (open) => {
    set({ fullscreen: open === undefined ? !get().fullscreen : open });
  },

  requestDeleteSelected: () => {
    const s = get();
    // Strictly isolated from `pickedIds` (V3-01 / V3-03): good-image drafts
    // never flow into Delete / recycle-bin confirmation.
    const scope = resolveIsolatedDeleteScope(s.selectedIds);
    if (!scope) {
      if (s.pickedIds.length > 0) {
        set({
          outcome: {
            kind: "guard",
            tone: "info",
            message: "已挑好图受保护，不会随 Delete 回收；如需回收单张请右键图片",
            issues: [],
          },
        });
      }
      return;
    }
    set({ pendingDelete: scope });
  },

  requestDeleteFromContext: (id) => {
    const s = get();
    if (!s.assets.some((a) => a.id === id)) return;
    const scope = resolveIsolatedDeleteScope(s.selectedIds, id);
    if (scope) set({ pendingDelete: scope });
  },

  cancelDelete: () => {
    if (get().busy === "trash") return;
    set({ pendingDelete: null });
  },

  confirmDelete: async () => {
    const s = get();
    if (!s.pendingDelete || s.busy || !s.character) return;
    const targets = [...s.pendingDelete.ids];
    const character = s.character;
    const scope = s.scope;
    const opToken = ++opSeq;
    set({ busy: "trash", outcome: null });

    let opId: string;
    try {
      opId = await ipc.trashScreeningAssets(targets);
    } catch (e) {
      // Stale completion: the person/scope/op changed while in flight; leave
      // the newer state (busy / pendingDelete) untouched.
      if (opToken !== opSeq) return;
      const reason = errText(e);
      set({
        busy: null,
        pendingDelete: null,
        outcome: {
          kind: "trash",
          tone: "error",
          message: `移入回收站失败：${reason}`,
          issues: targets.map((id) => ({ id, reason })),
        },
      });
      return;
    }
    if (opToken !== opSeq) return;

    // Backend gap: trash_assets returns only the op id. Per-item outcomes must
    // come from the op journal (ops_op_items). A re-list is only supplementary
    // evidence: finding an asset still present proves it did not move, but a
    // missing asset does NOT prove this operation moved it (pagination, stale
    // reads, concurrent ops), so absence is reported as "unknown", not success.
    const moved = new Set<number>();
    const unknown = new Set<number>();
    const issues: ScreeningIssue[] = [];
    let items: Awaited<ReturnType<typeof ipc.screeningTrashItems>> | null = null;
    try {
      items = await ipc.screeningTrashItems(opId);
    } catch {
      items = null;
    }
    if (opToken !== opSeq) return;

    if (items) {
      const byId = new Map<number, (typeof items)[number]>();
      for (const item of items) {
        if (item.asset_id !== null) byId.set(item.asset_id, item);
      }
      for (const id of targets) {
        const item = byId.get(id);
        if (item && item.result === "done") {
          moved.add(id);
        } else if (item) {
          issues.push({ id, reason: itemFailureReason(item.result, item.error) });
        } else {
          issues.push({ id, reason: "未找到可移动的图片记录，文件未移动" });
        }
      }
    } else {
      let remaining: Set<number> | null = null;
      try {
        const cur = get();
        const limit = Math.max(SCREEN_PAGE_SIZE, cur.assets.length);
        const fresh = await ipc.listScreeningAssets(
          listParams(character, scope, 0, limit),
        );
        remaining = new Set(fresh.items.map((a) => a.id));
      } catch {
        remaining = null;
      }
      if (opToken !== opSeq) return;
      for (const id of targets) {
        if (remaining && remaining.has(id)) {
          // Reliable evidence it is still at its original place: not moved.
          issues.push({ id, reason: "仍在原处（未移动）" });
        } else if (remaining) {
          unknown.add(id);
          issues.push({
            id,
            reason: "结果未知：操作明细不可用，当前列表也未找到该图片，请刷新或撤销确认",
          });
        } else {
          unknown.add(id);
          issues.push({
            id,
            reason: "结果未知：操作明细与图片列表均无法读取，请刷新或撤销确认",
          });
        }
      }
    }

    const cur = get();
    const nextAssets = cur.assets.filter((a) => !moved.has(a.id));
    const nextPicked = cur.pickedIds.filter((id) => !moved.has(id));
    const nextSelected = cur.selectedIds.filter((id) => !moved.has(id));
    const nextCurrent = nextCurrentAfterRemoval(cur.assets, cur.currentId, moved);
    const currentWasLastLoaded =
      cur.currentId !== null &&
      cur.assets.length > 0 &&
      cur.assets[cur.assets.length - 1].id === cur.currentId &&
      moved.has(cur.currentId);
    const nextAnchor =
      cur.anchorId !== null && !moved.has(cur.anchorId) ? cur.anchorId : null;
    const movedCount = moved.size;
    const unknownCount = unknown.size;
    const failedCount = issues.length - unknownCount;
    const tone: ScreeningOutcome["tone"] =
      unknownCount > 0
        ? movedCount === 0
          ? "error"
          : "partial"
        : failedCount === 0
          ? "success"
          : movedCount === 0
            ? "error"
            : "partial";
    const message =
      unknownCount > 0
        ? movedCount === 0
          ? `已提交移入回收站请求，但 ${unknownCount} 张结果未知，已保留勾选；请刷新或撤销确认，勿重复操作`
          : `已确认移入回收站 ${movedCount} 张，${unknownCount} 张结果未知${
              failedCount > 0 ? `，${failedCount} 张未移动` : ""
            }；未知项已保留勾选，请刷新或撤销确认，勿重复操作`
        : failedCount === 0
          ? `已将 ${movedCount} 张移入回收站`
          : movedCount === 0
            ? `${failedCount} 张未能移入回收站，${cur.pendingDelete?.scope === "single" ? "已保留原来的勾选" : "已保留勾选"}`
            : `已移入回收站 ${movedCount} 张，${failedCount} 张未移动并保留勾选`;
    set({
      assets: nextAssets,
      total: Math.max(0, cur.total - movedCount),
      pickedIds: nextPicked,
      selectedIds: nextSelected,
      anchorId: nextAnchor,
      currentId: nextCurrent,
      busy: null,
      pendingDelete: null,
      fullscreen: nextCurrent !== null ? cur.fullscreen : false,
      outcome: {
        kind: "trash",
        tone,
        message,
        issues,
        // Keep the op id when anything may have moved so the user can undo
        // rather than repeat the delete.
        opId: movedCount > 0 || unknownCount > 0 ? opId : null,
      },
    });
    refillAfterRemoval(
      set,
      get,
      opToken,
      nextAssets.length,
      currentWasLastLoaded,
      nextCurrent,
    );
  },

  favoriteSelected: async () => {
    const s = get();
    if (s.selectedIds.length === 0 || s.busy) return;
    const ids = [...s.selectedIds];
    const character = s.character;
    const unfavorited = s.assets.filter(
      (a) => ids.includes(a.id) && a.favorite !== 1,
    );
    if (unfavorited.length === 0) {
      set({
        outcome: {
          kind: "favorite",
          tone: "success",
          message: "所选图片均已收藏",
          issues: [],
        },
      });
      return;
    }
    const opToken = ++opSeq;
    set({ busy: "favorite", outcome: null });
    try {
      await ipc.favoriteScreeningAssets(ids);
      if (opToken !== opSeq || get().character !== character) return;
      const idSet = new Set(ids);
      set({
        assets: get().assets.map((a) =>
          idSet.has(a.id) ? { ...a, favorite: 1 } : a,
        ),
        busy: null,
        outcome: {
          kind: "favorite",
          tone: "success",
          message: `已收藏 ${unfavorited.length} 张`,
          issues: [],
        },
      });
    } catch (e) {
      if (opToken !== opSeq || get().character !== character) return;
      const reason = errText(e);
      set({
        busy: null,
        outcome: {
          kind: "favorite",
          tone: "error",
          message: `收藏失败：${reason}`,
          issues: ids.map((id) => ({ id, reason })),
        },
      });
    }
  },

  assignSelected: async (target, options) => {
    await get().assignTargets(get().selectedIds, target, options);
  },

  assignTargets: async (rawIds, target, options) => {
    const s = get();
    const targetChar = target.trim();
    if (rawIds.length === 0 || s.busy || !targetChar) return;
    // Freeze the confirmation-time context: ids, person, scope and target.
    // Later re-selection or navigation must not change what moves.
    const ids = [...new Set(rawIds)];
    const character = s.character;
    const scope = s.scope;
    const opToken = ++opSeq;
    const stillCurrent = () =>
      opToken === opSeq &&
      get().character === character &&
      get().scope === scope;
    set({ busy: "assign", outcome: null });
    if (options?.createCharacter) {
      try {
        await ipc.createScreeningCharacter(targetChar);
      } catch (e) {
        if (!stillCurrent()) return;
        const reason = errText(e);
        // The character may already exist (e.g. created earlier from this
        // screen while the picker list was stale): proceed with the assign.
        if (!reason.includes("已存在")) {
          set({
            busy: null,
            outcome: {
              kind: "assign",
              tone: "error",
              message: `新建人物「${targetChar}」失败：${reason}`,
              issues: [],
            },
          });
          return;
        }
      }
      // The user switched person/scope or closed screening while the folder
      // was being created: never assign the frozen ids into the new context.
      if (!stillCurrent()) return;
    }
    try {
      const res = await ipc.assignScreeningAssets(ids, targetChar);
      if (!stillCurrent()) return;
      const failedIds = res.failed_ids ?? [];
      const skippedIds = res.skipped_ids ?? [];
      const movedIds =
        res.moved_ids ??
        ids.filter(
          (id) => !failedIds.includes(id) && !skippedIds.includes(id),
        );
      const moved = new Set(movedIds);
      const failedMsgs = res.failed ?? [];
      const skippedNames = res.skipped ?? [];
      const issues: ScreeningIssue[] = [];
      for (const id of ids) {
        if (moved.has(id)) continue;
        if (failedIds.includes(id)) {
          const idx = failedIds.indexOf(id);
          issues.push({
            id,
            reason:
              failedMsgs[idx] ??
              (failedMsgs.length === 1 ? failedMsgs[0] : null) ??
              "移动失败",
          });
        } else if (skippedIds.includes(id)) {
          const idx = skippedIds.indexOf(id);
          issues.push({
            id,
            reason: skippedNames[idx]
              ? `已跳过：${skippedNames[idx]}`
              : "已跳过",
          });
        } else {
          issues.push({ id, reason: "未移动（后端未说明原因）" });
        }
      }
      const cur = get();
      const nextAssets = cur.assets.filter((a) => !moved.has(a.id));
      const nextPicked = cur.pickedIds.filter((id) => !moved.has(id));
      const nextSelected = cur.selectedIds.filter((id) => !moved.has(id));
      const nextCurrent = nextCurrentAfterRemoval(
        cur.assets,
        cur.currentId,
        moved,
      );
      const currentWasLastLoaded =
        cur.currentId !== null &&
        cur.assets.length > 0 &&
        cur.assets[cur.assets.length - 1].id === cur.currentId &&
        moved.has(cur.currentId);
      const nextAnchor =
        cur.anchorId !== null && !moved.has(cur.anchorId) ? cur.anchorId : null;
      const movedCount = moved.size;
      const tone: ScreeningOutcome["tone"] =
        issues.length === 0
          ? "success"
          : movedCount === 0
            ? "error"
            : "partial";
      const message =
        issues.length === 0
          ? `已将 ${movedCount} 张指派到「${targetChar}」`
          : movedCount === 0
            ? `未能指派到「${targetChar}」，${issues.length} 项未移动并保留勾选`
            : `已指派 ${movedCount} 张到「${targetChar}」，${issues.length} 项未移动并保留勾选`;
      set({
        assets: nextAssets,
        total: Math.max(0, cur.total - movedCount),
        pickedIds: nextPicked,
        selectedIds: nextSelected,
        anchorId: nextAnchor,
        currentId: nextCurrent,
        busy: null,
        fullscreen: nextCurrent !== null ? cur.fullscreen : false,
        outcome: {
          kind: "assign",
          tone,
          message,
          issues,
          opId: res.op_id || null,
        },
      });
      refillAfterRemoval(
        set,
        get,
        opToken,
        nextAssets.length,
        currentWasLastLoaded,
        nextCurrent,
      );
    } catch (e) {
      if (!stillCurrent()) return;
      const reason = errText(e);
      set({
        busy: null,
        outcome: {
          kind: "assign",
          tone: "error",
          message: `指派失败：${reason}`,
          issues: ids.map((id) => ({ id, reason })),
        },
      });
    }
  },

  undoTrash: async (opId) => {
    const s = get();
    if (!s.character || s.busy) return;
    const character = s.character;
    const scope = s.scope;
    const seq = ++listSeq;
    const opToken = ++opSeq;
    set({ busy: "undo", outcome: null });
    try {
      const restored = await ipc.restoreScreeningTrash(opId);
      if (seq !== listSeq || opToken !== opSeq || get().character !== character)
        return;
      let fresh: Awaited<ReturnType<typeof ipc.listScreeningAssets>> | null = null;
      try {
        const limit = Math.max(SCREEN_PAGE_SIZE, get().assets.length + restored);
        fresh = await ipc.listScreeningAssets(
          listParams(character, scope, 0, limit),
        );
      } catch {
        fresh = null;
      }
      if (seq !== listSeq || opToken !== opSeq) return;
      if (fresh) {
        const cur = get();
        const currentId =
          cur.currentId !== null &&
          fresh.items.some((a) => a.id === cur.currentId)
            ? cur.currentId
            : (fresh.items[0]?.id ?? null);
        set({
          assets: fresh.items,
          total: fresh.total,
          pickedIds: keepPresent(cur.pickedIds, fresh.items),
          selectedIds: keepPresent(cur.selectedIds, fresh.items),
          anchorId:
            cur.anchorId !== null &&
            fresh.items.some((a) => a.id === cur.anchorId)
              ? cur.anchorId
              : null,
          currentId,
        });
      }
      set({
        busy: null,
        outcome: {
          kind: "undo",
          tone: "success",
          message: fresh
            ? `已撤销移入，恢复 ${restored} 张`
            : `已撤销移入，恢复 ${restored} 张（请刷新列表查看）`,
          issues: [],
        },
      });
    } catch (e) {
      if (seq !== listSeq || opToken !== opSeq || get().character !== character)
        return;
      set({
        busy: null,
        outcome: {
          kind: "undo",
          tone: "error",
          message: `撤销失败：${errText(e)}`,
          issues: [],
        },
      });
    }
  },

  reveal: async (asset) => {
    try {
      if (asset.content_hash) {
        await ipc.revealScreeningAsset(asset.id, asset.content_hash);
      } else {
        await ipc.revealScreeningPath(asset.path);
      }
    } catch (e) {
      set({
        outcome: {
          kind: "reveal",
          tone: "error",
          message: `在资源管理器中定位失败：${errText(e)}`,
          issues: [],
        },
      });
    }
  },

  clearError: () => set({ error: null }),

  dismissOutcome: () => set({ outcome: null }),

  selectAll: () => {
    const assets = get().assets;
    set({
      selectedIds: selectAllIds(assets),
      anchorId: get().anchorId ?? assets[0]?.id ?? null,
    });
  },

  invertSelection: () => {
    const s = get();
    const next = invertIds(s.assets, s.selectedIds);
    set({
      selectedIds: next,
      anchorId: next[0] ?? null,
    });
  },

  clearSelection: () => set({ selectedIds: [], anchorId: null }),
}));
