import { create } from "zustand";
import { runSeries } from "@/lib/taskGate";
import {
  DEFAULT_ORGANIZE_STAGE_LIMIT,
  ORGANIZE_AI_BATCH_SIZE,
  ORGANIZE_STAGE_OPTIONS,
} from "./organizeCards";
export {
  DEFAULT_ORGANIZE_STAGE_LIMIT,
  ORGANIZE_AI_BATCH_SIZE,
  ORGANIZE_STAGE_OPTIONS,
};
import type { GroupImage } from "@/features/lightbox/GroupViewer";
import {
  charactersList,
  jobCancel,
  organizeConfirm,
  organizeDefer,
  organizeExclude,
  organizeGroupAdd,
  organizeGroupArchive,
  organizeGroupCreate,
  organizeGroupSuggestions,
  organizeGroupUnlock,
  organizeGroupUpdate,
  organizeGroups,
  organizeList,
  organizeReject,
  organizeRestoreDocs,
  organizeRetryConflict,
  organizeRetryDocs,
  organizeRetryFeedback,
  organizeReview,
  organizeRunAi,
  organizeStart,
  organizeState,
  organizeUndefer,
  type CharacterDto,
  type OrganizeBatchResult,
  type OrganizeConfirmEntry,
  type OrganizeConfirmResult,
  type OrganizeGroupDto,
  type OrganizeItemDto,
  type OrganizeKnownCard,
  type OrganizeReferenceState,
  type OrganizeRestoreResult,
  type OrganizeReviewGroup,
  type OrganizeReviewResult,
  type OrganizeState as OrganizeStateDto,
  type OrganizeUnknownGroup,
} from "@/lib/ipc";
import {
  buildCardQueue,
  collectLiveItemIds,
  liveEntriesForQueueEntry,
  makeSnapshot,
  newEntriesForSnapshot,
  normalizeReview,
  pendingGroupKey,
  planMergeUnknownGroups,
  reconcileMergedGroups,
  reconcileSnapshots,
  type CardQueueEntry,
  type CardSnapshot,
  type MergedUnknownGroup,
} from "./organizeCards";
import { useUiStore } from "@/stores/ui";

function errText(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

let aiLoopSeq = 0;
let activeAiLoop = 0;

interface OrganizeStore {
  state: OrganizeStateDto | null;
  review: OrganizeReviewResult;
  knownCards: OrganizeKnownCard[];
  unknownGroups: OrganizeUnknownGroup[];
  uncertain: OrganizeItemDto[];
  mergedUnknown: MergedUnknownGroup[];
  consumedUnknownItems: Record<string, number[]>;
  snapshots: Record<string, CardSnapshot>;
  touchedCardKeys: Record<string, boolean>;
  activeCardKey: string | null;
  referenceState: OrganizeReferenceState;
  referenceMessage: string | null;
  referenceUsable: boolean;
  unnamedTotal: number;
  clusterPending: boolean;
  groups: OrganizeGroupDto[];
  list: OrganizeItemDto[];
  listTotal: number;
  listFilter: string;
  listQuery: string;
  listLoading: boolean;
  listLoadingMore: boolean;
  deferred: OrganizeItemDto[];
  conflicts: OrganizeItemDto[];
  chars: CharacterDto[];
  suggestions: Record<number, OrganizeItemDto[]>;
  restoreReport: OrganizeRestoreResult | null;
  zoom: { items: GroupImage[]; start: number } | null;
  loading: boolean;
  acting: boolean;
  aiRunning: boolean;
  aiStopping: boolean;
  aiRemaining: number;
  /** Max images to process per start/continue stage (0 = unlimited). */
  stageLimit: number;
  /** Images processed in the current stage run. */
  stageProcessed: number;
  message: string | null;
  error: string | null;

  setStageLimit: (limit: number) => void;
  load: () => Promise<void>;
  refreshLight: () => Promise<void>;
  reset: () => void;
  startRound: () => Promise<void>;
  startOrganizeFlow: () => Promise<void>;
  loadChars: () => Promise<void>;
  loadReview: () => Promise<void>;
  loadGroups: () => Promise<void>;
  loadList: (filter?: string, query?: string) => Promise<void>;
  loadMoreList: () => Promise<void>;
  loadDeferred: () => Promise<void>;
  loadConflicts: () => Promise<void>;
  loadSuggestions: (groupId: number) => Promise<void>;
  openCard: (key: string) => CardSnapshot | null;
  /** Create/fetch a frozen snapshot without changing the active card. */
  ensureSnapshot: (key: string) => CardSnapshot | null;
  toggleCardCheck: (key: string, itemId: number) => void;
  setCardChecked: (key: string, itemIds: number[], checked: boolean) => void;
  adoptNewItems: (key: string) => void;
  confirmCard: (key: string, charOverride?: string) => Promise<OrganizeConfirmResult | null>;
  rejectCardItems: (
    key: string,
    itemIds: number[],
    options?: { advanceIfParked?: boolean },
  ) => Promise<boolean>;
  retargetCardItems: (key: string, itemIds: number[], char: string) => Promise<OrganizeConfirmResult | null>;
  mergeUnknownGroups: (keys: string[]) => string | null;
  lockUnknownCard: (key: string, label?: string) => Promise<OrganizeGroupDto | null>;
  confirmEntries: (entries: OrganizeConfirmEntry[]) => Promise<OrganizeConfirmResult | null>;
  confirmGroup: (group: OrganizeReviewGroup, char: string) => Promise<OrganizeConfirmResult | null>;
  confirmOne: (item: OrganizeItemDto, char: string, suggested?: string | null, score?: number | null) => Promise<boolean>;
  rejectItems: (
    entries: {
      itemId: number;
      suggestionChar?: string | null;
      suggestionKey?: string | null;
      score?: number | null;
    }[],
  ) => Promise<boolean>;
  excludeItems: (
    itemIds: number[],
    suggestionKey: string,
    action?: "exclude" | "split",
  ) => Promise<boolean>;
  deferItems: (itemIds: number[]) => Promise<boolean>;
  undeferItems: (itemIds: number[]) => Promise<boolean>;
  createGroup: (itemIds: number[], label?: string) => Promise<OrganizeGroupDto | null>;
  addGroupMembers: (groupId: number, itemIds: number[]) => Promise<boolean>;
  unlockMember: (groupId: number, itemId: number) => Promise<boolean>;
  updateGroup: (groupId: number, label?: string | null, targetChar?: string | null) => Promise<void>;
  archiveGroup: (groupId: number, char: string) => Promise<OrganizeConfirmResult | null>;
  retryConflicts: (itemIds?: number[]) => Promise<boolean>;
  retryFeedback: () => Promise<void>;
  retryDocs: () => Promise<void>;
  restoreDocs: () => Promise<OrganizeRestoreResult | null>;
  startAiLoop: () => Promise<void>;
  stopAiLoop: () => void;
  setZoom: (z: { items: GroupImage[]; start: number } | null) => void;
  dismissMessage: () => void;
  dismissError: () => void;
}

function applyBatch(result: OrganizeBatchResult, state: OrganizeStateDto | null): Partial<OrganizeStore> {
  const failed = result.results.filter((r) => r.outcome === "failed");
  const skipped = result.results.filter((r) => r.outcome === "skipped");
  const done = result.results.filter(
    (r) => r.outcome !== "failed" && r.outcome !== "skipped",
  );
  const docsErr = result.docs_error ?? state?.docs_error ?? null;
  return {
    message:
      docsErr || failed.length
        ? null
        : `已处理 ${done.length} 项${skipped.length ? `，跳过 ${skipped.length}` : ""}`,
    error:
      failed.length || docsErr
        ? [
            failed.length ? `${failed.length} 项失败：${failed.map((f) => f.reason ?? f.filename).join("；")}` : "",
            docsErr ? `_aim_public_docs 记录写入失败：${docsErr}` : "",
          ]
            .filter(Boolean)
            .join("；")
        : null,
  };
}

export const useOrganizeStore = create<OrganizeStore>((set, get) => {
  const summarizeConfirm = (
    res: OrganizeConfirmResult,
    prevError: string | null,
  ): { message: string | null; error: string | null } => {
    const feedbackFailed = res.feedback_failed;
    const parts: string[] = [];
    if (res.archived > 0) parts.push(`已归档 ${res.archived} 张`);
    if (res.conflicts > 0) parts.push(`${res.conflicts} 张冲突未归档`);
    const skipped = res.results.filter((r) => r.outcome === "skipped");
    if (skipped.length > 0) {
      const reasons = [
        ...new Set(
          skipped.map((r) => r.reason ?? "无需处理").filter((s) => s.length > 0),
        ),
      ];
      parts.push(
        `跳过 ${skipped.length} 张${reasons.length ? `：${reasons.slice(0, 3).join("；")}` : ""}`,
      );
    }
    if (feedbackFailed > 0) parts.push(`${feedbackFailed} 张已归档但反馈写入失败（可重试）`);
    const problems: string[] = [];
    for (const r of res.results) {
      if (r.outcome === "conflict" || r.outcome === "failed") {
        problems.push(`${r.filename}：${r.reason ?? r.outcome}`);
      }
      if (r.feedback === "failed") {
        problems.push(`${r.filename}：反馈写入失败`);
      }
    }
    if (res.docs_error) problems.push(`_aim_public_docs 记录写入失败：${res.docs_error}`);
    if (prevError) problems.push(prevError);
    return {
      message: problems.length ? null : parts.join("；") || "已完成",
      error: problems.length ? problems.join("；") : null,
    };
  };

  // Library generation and per-slice sequence guards: reset() bumps the
  // generation so callbacks that were awaiting IPC for the previous library
  // can neither write old data nor trigger follow-up actions in the new one.
  // Sequence numbers also stop an earlier refresh from overwriting a newer
  // response for the same round/library.
  let librarySeq = 0;
  let stateSeq = 0;
  let reviewSeq = 0;
  let groupsSeq = 0;
  let loadSeq = 0;
  let listSeq = 0;
  let deferredSeq = 0;
  let conflictSeq = 0;
  const suggestionSeq = new Map<number, number>();

  const refreshAll = async () => {
    await get().load();
  };

  const stateExtras = (state: OrganizeStateDto) => {
    const refState = state.reference_state ?? ("ready" as OrganizeReferenceState);
    return {
      unnamedTotal:
        state.unnamed_total ??
        (state.round ? state.round.total + (state.new_since_start ?? 0) : 0),
      referenceState: refState,
      referenceMessage: state.reference_message ?? null,
      referenceUsable: state.reference_usable ?? refState !== "missing",
      clusterPending: state.cluster_pending === true,
    };
  };

  const applyViewData = (data: {
    state?: Partial<OrganizeStore>;
    review?: OrganizeReviewResult;
    groups?: OrganizeGroupDto[];
  }) => {
    const s = get();
    const nextGroups = data.groups ?? s.groups;
    let knownCards = s.knownCards;
    let unknownGroups = s.unknownGroups;
    let uncertain = s.uncertain;
    if (data.review) {
      const norm = normalizeReview(data.review);
      knownCards = norm.known;
      unknownGroups = norm.unknown;
      uncertain = norm.uncertain;
    }
    const liveIds = collectLiveItemIds({
      known: knownCards,
      unknown: unknownGroups,
      uncertain,
      groups: nextGroups,
    });
    const knownByChar: Record<string, Set<number>> = {};
    for (const card of knownCards) {
      const ids = new Set<number>();
      for (const c of card.suggested) ids.add(c.item.id);
      for (const c of card.review) ids.add(c.item.id);
      knownByChar[card.char] = ids;
    }
    const unknownPool = new Set<number>();
    for (const g of unknownGroups) for (const it of g.items) unknownPool.add(it.id);
    for (const it of uncertain) unknownPool.add(it.id);
    const mergedRec = reconcileMergedGroups(
      s.mergedUnknown,
      s.consumedUnknownItems,
      unknownPool,
    );
    set({
      ...(data.state ?? {}),
      ...(data.groups ? { groups: data.groups } : {}),
      ...(data.review
        ? {
            review: data.review,
            knownCards,
            unknownGroups,
            uncertain,
          }
        : {}),
      mergedUnknown: mergedRec.merged,
      consumedUnknownItems: mergedRec.consumed,
      snapshots: reconcileSnapshots(s.snapshots, {
        ...liveIds,
        knownByChar,
        unknownPool,
      }),
    });
  };

  const queueFor = (s: OrganizeStore): CardQueueEntry[] =>
    buildCardQueue({
      known: s.knownCards,
      unknown: s.unknownGroups,
      uncertain: s.uncertain,
      mergedUnknown: s.mergedUnknown,
      consumedUnknownItems: s.consumedUnknownItems,
      groups: s.groups,
      snapshots: s.snapshots,
      touchedCardKeys: s.touchedCardKeys,
    });

  const advanceIfCardParked = (key: string): { moved: boolean; remaining: number } => {
    const s = get();
    const queue = queueFor(s);
    const cur = queue.find((q) => q.key === key);
    if (cur && !cur.parked) {
      return { moved: false, remaining: cur.count };
    }
    const next =
      queue.find((q) => q.key !== key && !q.parked && q.kind !== "uncertain") ??
      queue.find((q) => q.key !== key && !q.parked) ??
      queue.find((q) => q.key !== key);
    if (next) {
      get().openCard(next.key);
      return { moved: true, remaining: cur?.count ?? 0 };
    }
    return { moved: false, remaining: cur?.count ?? 0 };
  };

  return {
    state: null,
    review: { groups: [], manual: [] },
    knownCards: [],
    unknownGroups: [],
    uncertain: [],
    mergedUnknown: [],
    consumedUnknownItems: {},
    snapshots: {},
    touchedCardKeys: {},
    activeCardKey: null,
    referenceState: "ready",
    referenceMessage: null,
    referenceUsable: true,
    unnamedTotal: 0,
    clusterPending: false,
    groups: [],
    list: [],
    listTotal: 0,
    listFilter: "all",
    listQuery: "",
    listLoading: false,
    listLoadingMore: false,
    deferred: [],
    conflicts: [],
    chars: [],
    suggestions: {},
    restoreReport: null,
    zoom: null,
    loading: false,
    acting: false,
    aiRunning: false,
    aiStopping: false,
    aiRemaining: 0,
    stageLimit: DEFAULT_ORGANIZE_STAGE_LIMIT,
    stageProcessed: 0,
    message: null,
    error: null,

    setStageLimit: (limit) => {
      const normalized =
        Number.isFinite(limit) && limit >= 0 ? Math.floor(limit) : DEFAULT_ORGANIZE_STAGE_LIMIT;
      set({ stageLimit: normalized });
    },

    load: async () => {
      const gen = librarySeq;
      const loadId = ++loadSeq;
      const stSeq = ++stateSeq;
      const rvSeq = ++reviewSeq;
      const gpSeq = ++groupsSeq;
      const releaseLoading = () => {
        if (gen === librarySeq && loadId === loadSeq) {
          set({ loading: false });
        }
      };
      set({ loading: true, error: null });
      try {
        const [state, chars] = await Promise.all([
          organizeState(null),
          charactersList().catch(() => null),
        ]);
        if (gen !== librarySeq) return;
        if (stSeq !== stateSeq) {
          releaseLoading();
          return;
        }
        const statePatch: Partial<OrganizeStore> = {
          state,
          aiRemaining: state.ai_pending ?? 0,
          ...stateExtras(state),
        };
        if (chars) statePatch.chars = chars.characters;
        if (state.round) {
          const dSeq = ++deferredSeq;
          const cSeq = ++conflictSeq;
          const [review, groups, deferred, conflicts] = await Promise.all([
            organizeReview(state.round.id, 60),
            organizeGroups(state.round.id),
            organizeList({
              roundId: state.round.id,
              filter: "deferred",
              limit: 500,
            }),
            organizeList({
              roundId: state.round.id,
              filter: "conflict",
              limit: 500,
            }),
          ]);
          if (gen !== librarySeq) return;
          if (stSeq !== stateSeq) {
            releaseLoading();
            return;
          }
          const applyReview = rvSeq === reviewSeq;
          const applyGroups = gpSeq === groupsSeq;
          applyViewData({
            state: {
              ...statePatch,
              loading: loadId === loadSeq ? false : get().loading,
              ...(dSeq === deferredSeq ? { deferred: deferred.items } : {}),
              ...(cSeq === conflictSeq ? { conflicts: conflicts.items } : {}),
            },
            ...(applyReview ? { review } : {}),
            ...(applyGroups ? { groups } : {}),
          });
          if (gen === librarySeq && loadId === loadSeq) {
            await get().loadList(get().listFilter, get().listQuery);
          }
        } else {
          ++deferredSeq;
          ++conflictSeq;
          const applyReview = rvSeq === reviewSeq;
          const applyGroups = gpSeq === groupsSeq;
          applyViewData({
            state: {
              ...statePatch,
              loading: loadId === loadSeq ? false : get().loading,
              deferred: [],
              conflicts: [],
            },
            ...(applyReview ? { review: { groups: [], manual: [] } } : {}),
            ...(applyGroups ? { groups: [] } : {}),
          });
          if (gen === librarySeq && loadId === loadSeq) {
            await get().loadList(get().listFilter, get().listQuery);
          }
        }
      } catch (e) {
        if (gen !== librarySeq) return;
        if (stSeq !== stateSeq) {
          releaseLoading();
          return;
        }
        if (loadId === loadSeq) {
          set({ error: errText(e), loading: false });
        }
      }
    },

    refreshLight: async () => {
      const gen = librarySeq;
      const stSeq = ++stateSeq;
      const rvSeq = ++reviewSeq;
      const gpSeq = ++groupsSeq;
      try {
        const state = await organizeState(null);
        if (gen !== librarySeq || stSeq !== stateSeq) return;
        const patch: Partial<OrganizeStore> = {
          state,
          aiRemaining: state.ai_pending ?? 0,
          ...stateExtras(state),
        };
        if (state.round) {
          const [review, groups] = await Promise.all([
            organizeReview(state.round.id, 60),
            organizeGroups(state.round.id),
          ]);
          if (gen !== librarySeq || stSeq !== stateSeq) return;
          applyViewData({
            state: patch,
            ...(rvSeq === reviewSeq ? { review } : {}),
            ...(gpSeq === groupsSeq ? { groups } : {}),
          });
        } else {
          applyViewData({ state: patch });
        }
      } catch {
        // non-fatal background refresh
      }
    },

    reset: () => {
      librarySeq++;
      stateSeq++;
      reviewSeq++;
      groupsSeq++;
      loadSeq++;
      listSeq++;
      deferredSeq++;
      conflictSeq++;
      suggestionSeq.clear();
      aiLoopSeq++;
      activeAiLoop = 0;
      set({
        state: null,
        review: { groups: [], manual: [] },
        knownCards: [],
        unknownGroups: [],
        uncertain: [],
        mergedUnknown: [],
        consumedUnknownItems: {},
        snapshots: {},
        touchedCardKeys: {},
        activeCardKey: null,
        referenceState: "ready",
        referenceMessage: null,
        referenceUsable: true,
        unnamedTotal: 0,
        clusterPending: false,
        groups: [],
        list: [],
        listTotal: 0,
        listFilter: "all",
        listQuery: "",
        listLoading: false,
        listLoadingMore: false,
        deferred: [],
        conflicts: [],
        chars: [],
        suggestions: {},
        restoreReport: null,
        zoom: null,
        loading: false,
        acting: false,
        aiRunning: false,
        aiStopping: false,
        aiRemaining: 0,
        message: null,
        error: null,
      });
    },

    startRound: async () => {
      const gen = librarySeq;
      set({ acting: true, error: null, message: null });
      try {
        await organizeStart();
        if (gen !== librarySeq) return;
        set({ acting: false });
        await refreshAll();
      } catch (e) {
        if (gen !== librarySeq) return;
        set({ acting: false, error: errText(e) });
      }
    },

    startOrganizeFlow: async () => {
      if (get().acting || get().aiRunning) return;
      const gen = librarySeq;
      set({ acting: true, error: null, message: null });
      try {
        const hadRound = !!get().state?.round;
        const started = await organizeStart();
        if (gen !== librarySeq) return;
        set({
          state: started,
          aiRemaining: started.ai_pending ?? 0,
          ...stateExtras(started),
        });
        await get().load();
        if (gen !== librarySeq) return;
        const pending = get().aiRemaining ?? 0;
        const needsCluster = get().clusterPending;
        const shouldRun =
          (pending > 0 || needsCluster) && !!get().state?.round;
        if (shouldRun && !get().aiRunning) {
          set({ acting: false, message: null });
          void get().startAiLoop();
        } else {
          set({
            acting: false,
            message: hadRound
              ? "整理清单已刷新，可继续复核"
              : "整理清单已就绪，可开始复核",
          });
        }
      } catch (e) {
        if (gen !== librarySeq) return;
        set({ acting: false, error: errText(e), message: null });
      }
    },

    loadChars: async () => {
      const gen = librarySeq;
      try {
        const c = await charactersList();
        if (gen !== librarySeq) return;
        set({ chars: c.characters });
      } catch {
        // non-fatal
      }
    },

    loadReview: async () => {
      const round = get().state?.round;
      if (!round) return;
      const gen = librarySeq;
      const seq = ++reviewSeq;
      const roundId = round.id;
      try {
        const review = await organizeReview(roundId, 60);
        if (
          gen !== librarySeq ||
          seq !== reviewSeq ||
          get().state?.round?.id !== roundId
        ) {
          return;
        }
        applyViewData({ review });
      } catch (e) {
        if (
          gen !== librarySeq ||
          seq !== reviewSeq ||
          get().state?.round?.id !== roundId
        ) {
          return;
        }
        set({ error: errText(e) });
      }
    },

    loadGroups: async () => {
      const round = get().state?.round;
      if (!round) return;
      const gen = librarySeq;
      const seq = ++groupsSeq;
      const roundId = round.id;
      try {
        const groups = await organizeGroups(roundId);
        if (
          gen !== librarySeq ||
          seq !== groupsSeq ||
          get().state?.round?.id !== roundId
        ) {
          return;
        }
        applyViewData({ groups });
      } catch (e) {
        if (
          gen !== librarySeq ||
          seq !== groupsSeq ||
          get().state?.round?.id !== roundId
        ) {
          return;
        }
        set({ error: errText(e) });
      }
    },

    loadList: async (filter, query) => {
      const round = get().state?.round;
      const f = filter ?? get().listFilter;
      const q = query ?? get().listQuery;
      const gen = librarySeq;
      const seq = ++listSeq;
      set({ listFilter: f, listQuery: q });
      if (!round) {
        set({ list: [], listTotal: 0 });
        return;
      }
      const roundId = round.id;
      set({ listLoading: true, listLoadingMore: false });
      try {
        const res = await organizeList({
          roundId,
          filter: f === "all" ? null : f,
          search: q.trim() || null,
          limit: 300,
          offset: 0,
        });
        if (
          gen !== librarySeq ||
          seq !== listSeq ||
          get().state?.round?.id !== roundId
        ) {
          if (gen === librarySeq && seq === listSeq) {
            set({ listLoading: false });
          }
          return;
        }
        set({ list: res.items, listTotal: res.total, listLoading: false });
      } catch (e) {
        if (gen !== librarySeq || seq !== listSeq) return;
        set({ error: errText(e), listLoading: false });
      }
    },

    loadMoreList: async () => {
      const round = get().state?.round;
      if (!round || get().listLoadingMore) return;
      const { list, listTotal, listFilter, listQuery } = get();
      if (list.length >= listTotal) return;
      const gen = librarySeq;
      const seq = listSeq;
      const roundId = round.id;
      set({ listLoadingMore: true });
      try {
        const res = await organizeList({
          roundId,
          filter: listFilter === "all" ? null : listFilter,
          search: listQuery.trim() || null,
          limit: 300,
          offset: list.length,
        });
        if (
          gen !== librarySeq ||
          seq !== listSeq ||
          get().state?.round?.id !== roundId
        ) {
          if (gen === librarySeq && seq === listSeq) {
            set({ listLoadingMore: false });
          }
          return;
        }
        const seen = new Set(get().list.map((it) => it.id));
        const appended = res.items.filter((it) => !seen.has(it.id));
        set({
          list: [...get().list, ...appended],
          listTotal: res.total,
          listLoadingMore: false,
        });
      } catch (e) {
        if (gen !== librarySeq || seq !== listSeq) return;
        set({ error: errText(e), listLoadingMore: false });
      }
    },

    loadDeferred: async () => {
      const round = get().state?.round;
      if (!round) return;
      const gen = librarySeq;
      const seq = ++deferredSeq;
      const roundId = round.id;
      try {
        const res = await organizeList({
          roundId,
          filter: "deferred",
          limit: 500,
        });
        if (
          gen !== librarySeq ||
          seq !== deferredSeq ||
          get().state?.round?.id !== roundId
        ) {
          return;
        }
        set({ deferred: res.items });
      } catch {
        // non-fatal
      }
    },

    loadConflicts: async () => {
      const round = get().state?.round;
      if (!round) return;
      const gen = librarySeq;
      const seq = ++conflictSeq;
      const roundId = round.id;
      try {
        const res = await organizeList({
          roundId,
          filter: "conflict",
          limit: 500,
        });
        if (
          gen !== librarySeq ||
          seq !== conflictSeq ||
          get().state?.round?.id !== roundId
        ) {
          return;
        }
        set({ conflicts: res.items });
      } catch {
        // non-fatal
      }
    },

    loadSuggestions: async (groupId) => {
      const gen = librarySeq;
      const seq = (suggestionSeq.get(groupId) ?? 0) + 1;
      suggestionSeq.set(groupId, seq);
      try {
        const items = await organizeGroupSuggestions(groupId);
        if (gen !== librarySeq || suggestionSeq.get(groupId) !== seq) return;
        set((s) => ({ suggestions: { ...s.suggestions, [groupId]: items } }));
      } catch (e) {
        if (gen !== librarySeq || suggestionSeq.get(groupId) !== seq) return;
        set({ error: errText(e) });
      }
    },

    ensureSnapshot: (key) => {
      const existing = get().snapshots[key];
      if (existing) return existing;
      const entry = queueFor(get()).find((q) => q.key === key);
      if (!entry || entry.kind === "uncertain") return null;
      const roundId = get().state?.round?.id ?? null;
      const snap = makeSnapshot(entry, roundId, Date.now());
      let stored = snap;
      set((s) => {
        if (s.snapshots[key]) {
          stored = s.snapshots[key];
          return s;
        }
        return { snapshots: { ...s.snapshots, [key]: snap } };
      });
      return stored;
    },

    openCard: (key) => {
      const snap = get().ensureSnapshot(key);
      set({ activeCardKey: key });
      return snap;
    },

    toggleCardCheck: (key, itemId) => {
      const snap = get().snapshots[key];
      if (!snap || !snap.itemIds.includes(itemId)) return;
      const checkedIds = snap.checkedIds.includes(itemId)
        ? snap.checkedIds.filter((id) => id !== itemId)
        : [...snap.checkedIds, itemId];
      set((s) => ({
        snapshots: { ...s.snapshots, [key]: { ...snap, checkedIds } },
      }));
    },

    setCardChecked: (key, itemIds, checked) => {
      const snap = get().snapshots[key];
      if (!snap) return;
      const allowed = new Set(snap.itemIds);
      const wanted = itemIds.filter((id) => allowed.has(id));
      let checkedIds: number[];
      if (checked) {
        const next = new Set(snap.checkedIds);
        for (const id of wanted) next.add(id);
        checkedIds = [...next];
      } else {
        const drop = new Set(wanted);
        checkedIds = snap.checkedIds.filter((id) => !drop.has(id));
      }
      set((s) => ({
        snapshots: { ...s.snapshots, [key]: { ...snap, checkedIds } },
      }));
    },

    adoptNewItems: (key) => {
      const snap = get().snapshots[key];
      if (!snap) return;
      const entry = queueFor(get()).find((q) => q.key === key);
      if (!entry) return;
      const live = liveEntriesForQueueEntry(entry);
      const add = newEntriesForSnapshot(snap, live);
      if (add.length === 0) return;
      const entries = [...snap.entries, ...add];
      const checked = new Set(snap.checkedIds);
      for (const e of add) {
        if (e.tier === "suggested" || e.tier === "locked") {
          checked.add(e.item.id);
        }
      }
      set((s) => ({
        snapshots: {
          ...s.snapshots,
          [key]: {
            ...snap,
            entries,
            itemIds: entries.map((e) => e.item.id),
            assetIds: entries.map((e) => e.item.asset_id),
            checkedIds: [...checked],
          },
        },
      }));
    },

    confirmCard: async (key, charOverride) => {
      const snap = get().snapshots[key];
      if (!snap || get().acting) return null;
      if (snap.kind === "uncertain") return null;
      const currentRound = get().state?.round?.id ?? null;
      if (snap.roundId == null || snap.roundId !== currentRound) {
        set({ error: "整理轮次已变化，请重新打开人物卡" });
        return null;
      }
      const target = (charOverride ?? snap.char ?? "").trim();
      if (!target) {
        set({ error: "请先选择要归入的人物" });
        return null;
      }
      // Confirmation covers every checked item inside the frozen snapshot;
      // the old 12-item page no longer truncates it.
      const selected = snap.entries.filter((e) =>
        snap.checkedIds.includes(e.item.id),
      );
      if (selected.length === 0) {
        set({ error: "请先勾选要归入的图片" });
        return null;
      }
      const suggested =
        snap.kind === "known" || snap.kind === "pending"
          ? snap.suggestedChar ?? snap.char
          : null;
      const entries: OrganizeConfirmEntry[] = selected.map((e) => ({
        itemId: e.item.id,
        char: target,
        suggested,
        score: snap.kind === "unknown" ? null : e.score,
        assetId: e.item.asset_id,
        contentHash: e.item.content_hash || null,
        state: e.item.state || null,
      }));
      const gen = librarySeq;
      set({ acting: true, error: null, message: null });
      try {
        const res = await organizeConfirm(snap.roundId, entries);
        if (gen !== librarySeq) return null;
        if (snap.kind === "known" && res.archived > 0) {
          set((s) => ({
            touchedCardKeys: { ...s.touchedCardKeys, [key]: true },
          }));
        }
        const sum = summarizeConfirm(res, null);
        await refreshAll();
        if (gen !== librarySeq) return res;
        let msg = sum.message;
        if (snap.kind === "known" && res.archived > 0) {
          const adv = advanceIfCardParked(key);
          if (adv.moved && adv.remaining > 0 && msg && !sum.error) {
            msg = `${msg}；「${snap.title}」剩 ${adv.remaining} 张已搁置并后移，已切至下一张人物卡`;
          }
        }
        set({ acting: false, message: msg, error: sum.error });
        return res;
      } catch (e) {
        if (gen !== librarySeq) return null;
        set({ acting: false, error: errText(e) });
        return null;
      }
    },

    rejectCardItems: async (key, itemIds, options) => {
      const snap = get().snapshots[key];
      if (!snap || get().acting) return false;
      const currentRound = get().state?.round?.id ?? null;
      if (snap.roundId == null || snap.roundId !== currentRound) {
        set({ error: "整理轮次已变化，请重新打开人物卡" });
        return false;
      }
      const wanted = new Set(itemIds);
      const selected = snap.entries.filter((e) => wanted.has(e.item.id));
      if (selected.length === 0) return false;
      const gen = librarySeq;
      set({ acting: true, error: null, message: null });
      try {
        const res = await organizeReject(
          snap.roundId,
          selected.map((e) => {
            const suggestionChar =
              snap.char ?? e.item.candidates[0]?.char ?? null;
            return {
              itemId: e.item.id,
              suggestionChar,
              suggestionKey: suggestionChar
                ? `char:${suggestionChar}`
                : null,
              score: e.score ?? e.item.candidates[0]?.score ?? null,
              assetId: e.item.asset_id,
              contentHash: e.item.content_hash || null,
              state: e.item.state || null,
            };
          }),
        );
        if (gen !== librarySeq) return false;
        const patch = applyBatch(res, get().state);
        if (snap.kind === "known" && !patch.error) {
          set((s) => ({
            touchedCardKeys: { ...s.touchedCardKeys, [key]: true },
          }));
        }
        await refreshAll();
        if (gen !== librarySeq) return false;
        if (snap.kind === "known" && !patch.error && options?.advanceIfParked) {
          advanceIfCardParked(key);
        }
        set({ acting: false, ...patch });
        return !patch.error;
      } catch (e) {
        if (gen !== librarySeq) return false;
        set({ acting: false, error: errText(e) });
        return false;
      }
    },

    retargetCardItems: async (key, itemIds, char) => {
      const snap = get().snapshots[key];
      if (!snap || snap.kind !== "known" || get().acting) return null;
      const currentRound = get().state?.round?.id ?? null;
      if (snap.roundId == null || snap.roundId !== currentRound) {
        set({ error: "整理轮次已变化，请重新打开人物卡" });
        return null;
      }
      const target = char.trim();
      if (!target) {
        set({ error: "请选择要改归的人物" });
        return null;
      }
      if (target === snap.char) {
        set({ error: "已选择原人物，无需改归" });
        return null;
      }
      const wanted = new Set(itemIds);
      const selected = snap.entries.filter((e) => wanted.has(e.item.id));
      if (selected.length === 0) return null;
      const gen = librarySeq;
      set({ acting: true, error: null, message: null });
      try {
        const res = await organizeConfirm(
          snap.roundId,
          selected.map((e) => ({
            itemId: e.item.id,
            char: target,
            suggested: snap.char,
            score: e.score,
            assetId: e.item.asset_id,
            contentHash: e.item.content_hash || null,
            state: e.item.state || null,
          })),
        );
        if (gen !== librarySeq) return null;
        if (res.archived > 0) {
          set((s) => ({
            touchedCardKeys: { ...s.touchedCardKeys, [key]: true },
          }));
        }
        const sum = summarizeConfirm(res, null);
        await refreshAll();
        if (gen !== librarySeq) return res;
        set({ acting: false, ...sum });
        return res;
      } catch (e) {
        if (gen !== librarySeq) return null;
        set({ acting: false, error: errText(e) });
        return null;
      }
    },

    mergeUnknownGroups: (keys) => {
      const queue = queueFor(get());
      const selected = keys
        .map((k) => queue.find((q) => q.key === k))
        .filter((q): q is CardQueueEntry => !!q);
      const plan = planMergeUnknownGroups(selected, get().mergedUnknown);
      if (!plan) return null;
      const consumed: Record<string, number[]> = {
        ...get().consumedUnknownItems,
      };
      for (const [sourceKey, ids] of Object.entries(plan.consumedAdd)) {
        const merged = new Set(consumed[sourceKey] ?? []);
        for (const id of ids) merged.add(id);
        consumed[sourceKey] = [...merged];
      }
      const mergedUnknown = [
        ...get().mergedUnknown.filter(
          (g) =>
            !plan.removedMergedKeys.includes(g.key) &&
            g.key !== plan.merged.key,
        ),
        plan.merged,
      ];
      const snapshots = { ...get().snapshots };
      for (const k of keys) delete snapshots[k];
      for (const k of plan.removedMergedKeys) delete snapshots[k];
      set({
        mergedUnknown,
        consumedUnknownItems: consumed,
        snapshots,
      });
      return plan.merged.key;
    },

    lockUnknownCard: async (key, label) => {
      const snap = get().snapshots[key];
      if (!snap || snap.kind !== "unknown" || get().acting) return null;
      const currentRound = get().state?.round?.id ?? null;
      if (snap.roundId == null || snap.roundId !== currentRound) {
        set({ error: "整理轮次已变化，请重新打开人物卡" });
        return null;
      }
      if (snap.itemIds.length === 0) return null;
      const gen = librarySeq;
      set({ acting: true, error: null, message: null });
      try {
        const group = await organizeGroupCreate(
          snap.roundId,
          snap.itemIds,
          label,
        );
        if (gen !== librarySeq) return null;
        const snapshots = { ...get().snapshots };
        delete snapshots[key];
        set({
          snapshots,
          acting: false,
          message: `已锁定为待命名组（${snap.itemIds.length} 张，后续新图需你确认后加入）`,
        });
        await refreshAll();
        if (gen !== librarySeq) return null;
        if (group?.id) get().openCard(pendingGroupKey(group.id));
        return group;
      } catch (e) {
        if (gen !== librarySeq) return null;
        set({ acting: false, error: errText(e) });
        return null;
      }
    },

    confirmEntries: async (entries) => {
      const round = get().state?.round;
      if (!round || entries.length === 0) return null;
      const gen = librarySeq;
      set({ acting: true, error: null, message: null });
      try {
        const res = await organizeConfirm(round.id, entries);
        if (gen !== librarySeq) return null;
        const sum = summarizeConfirm(res, null);
        await refreshAll();
        if (gen !== librarySeq) return res;
        set({ acting: false, ...sum });
        return res;
      } catch (e) {
        if (gen !== librarySeq) return null;
        set({ acting: false, error: errText(e) });
        return null;
      }
    },

    confirmGroup: async (group, char) => {
      const entries: OrganizeConfirmEntry[] = group.items.map((it) => ({
        itemId: it.id,
        char,
        suggested: group.suggested_char,
        score: group.avg_score ?? null,
      }));
      return get().confirmEntries(entries);
    },

    confirmOne: async (item, char, suggested = null, score = null) => {
      const res = await get().confirmEntries([
        { itemId: item.id, char, suggested, score },
      ]);
      if (!res) return false;
      return res.results.some(
        (r) => r.item_id === item.id && r.outcome === "archived",
      );
    },

    rejectItems: async (entries) => {
      const round = get().state?.round;
      if (!round || entries.length === 0) return false;
      const gen = librarySeq;
      set({ acting: true, error: null, message: null });
      try {
        const res = await organizeReject(round.id, entries);
        if (gen !== librarySeq) return false;
        const patch = applyBatch(res, get().state);
        await refreshAll();
        if (gen !== librarySeq) return false;
        set({ acting: false, ...patch });
        return !patch.error;
      } catch (e) {
        if (gen !== librarySeq) return false;
        set({ acting: false, error: errText(e) });
        return false;
      }
    },

    excludeItems: async (itemIds, suggestionKey, action = "exclude") => {
      const round = get().state?.round;
      if (!round || itemIds.length === 0) return false;
      const gen = librarySeq;
      set({ acting: true, error: null, message: null });
      try {
        const res = await organizeExclude(
          round.id,
          itemIds,
          suggestionKey,
          action,
        );
        if (gen !== librarySeq) return false;
        const patch = applyBatch(res, get().state);
        await refreshAll();
        if (gen !== librarySeq) return false;
        set({ acting: false, ...patch });
        return !patch.error;
      } catch (e) {
        if (gen !== librarySeq) return false;
        set({ acting: false, error: errText(e) });
        return false;
      }
    },

    deferItems: async (itemIds) => {
      const round = get().state?.round;
      if (!round || itemIds.length === 0) return false;
      const gen = librarySeq;
      set({ acting: true, error: null, message: null });
      try {
        const res = await organizeDefer(round.id, itemIds);
        if (gen !== librarySeq) return false;
        const patch = applyBatch(res, get().state);
        await refreshAll();
        if (gen !== librarySeq) return false;
        set({ acting: false, ...patch });
        return !patch.error;
      } catch (e) {
        if (gen !== librarySeq) return false;
        set({ acting: false, error: errText(e) });
        return false;
      }
    },

    undeferItems: async (itemIds) => {
      const round = get().state?.round;
      if (!round || itemIds.length === 0) return false;
      const gen = librarySeq;
      set({ acting: true, error: null, message: null });
      try {
        const res = await organizeUndefer(round.id, itemIds);
        if (gen !== librarySeq) return false;
        const patch = applyBatch(res, get().state);
        await refreshAll();
        if (gen !== librarySeq) return false;
        set({ acting: false, ...patch });
        return !patch.error;
      } catch (e) {
        if (gen !== librarySeq) return false;
        set({ acting: false, error: errText(e) });
        return false;
      }
    },

    createGroup: async (itemIds, label) => {
      const round = get().state?.round;
      if (!round || itemIds.length === 0) return null;
      const gen = librarySeq;
      set({ acting: true, error: null, message: null });
      try {
        const group = await organizeGroupCreate(round.id, itemIds, label);
        if (gen !== librarySeq) return null;
        set({
          acting: false,
          message: `已创建待命名组（${group.items.length} 张，成员已锁定）`,
        });
        await refreshAll();
        if (gen !== librarySeq) return null;
        return group;
      } catch (e) {
        if (gen !== librarySeq) return null;
        set({ acting: false, error: errText(e) });
        return null;
      }
    },

    addGroupMembers: async (groupId, itemIds) => {
      if (itemIds.length === 0) return false;
      const gen = librarySeq;
      set({ acting: true, error: null, message: null });
      try {
        await organizeGroupAdd(groupId, itemIds);
        if (gen !== librarySeq) return false;
        set({ acting: false, message: `已加入待命名组 ${itemIds.length} 张` });
        await refreshAll();
        if (gen !== librarySeq) return false;
        await get().loadSuggestions(groupId);
        if (gen !== librarySeq) return false;
        get().adoptNewItems(pendingGroupKey(groupId));
        return true;
      } catch (e) {
        if (gen !== librarySeq) return false;
        set({ acting: false, error: errText(e) });
        return false;
      }
    },

    unlockMember: async (groupId, itemId) => {
      const gen = librarySeq;
      set({ acting: true, error: null, message: null });
      try {
        await organizeGroupUnlock(groupId, itemId);
        if (gen !== librarySeq) return false;
        set({ acting: false, message: "已移出待命名组，图片回到待审" });
        await refreshAll();
        if (gen !== librarySeq) return false;
        return true;
      } catch (e) {
        if (gen !== librarySeq) return false;
        set({ acting: false, error: errText(e) });
        return false;
      }
    },

    updateGroup: async (groupId, label, targetChar) => {
      const gen = librarySeq;
      try {
        await organizeGroupUpdate(groupId, label ?? null, targetChar ?? null);
        if (gen !== librarySeq) return;
        await get().loadGroups();
      } catch (e) {
        if (gen !== librarySeq) return;
        set({ error: errText(e) });
      }
    },

    archiveGroup: async (groupId, char) => {
      const gen = librarySeq;
      set({ acting: true, error: null, message: null });
      try {
        const res = await organizeGroupArchive(groupId, char);
        if (gen !== librarySeq) return null;
        const sum = summarizeConfirm(res, null);
        await refreshAll();
        if (gen !== librarySeq) return null;
        set({ acting: false, ...sum });
        return res;
      } catch (e) {
        if (gen !== librarySeq) return null;
        set({ acting: false, error: errText(e) });
        return null;
      }
    },

    retryConflicts: async (itemIds = []) => {
      const round = get().state?.round;
      if (!round) return false;
      const gen = librarySeq;
      set({ acting: true, error: null, message: null });
      try {
        const res = await organizeRetryConflict(round.id, itemIds);
        if (gen !== librarySeq) return false;
        const patch = applyBatch(res, get().state);
        await refreshAll();
        if (gen !== librarySeq) return false;
        set({ acting: false, ...patch });
        return !patch.error;
      } catch (e) {
        if (gen !== librarySeq) return false;
        set({ acting: false, error: errText(e) });
        return false;
      }
    },

    retryFeedback: async () => {
      const gen = librarySeq;
      set({ acting: true, error: null, message: null });
      try {
        const res = await organizeRetryFeedback();
        if (gen !== librarySeq) return;
        await refreshAll();
        if (gen !== librarySeq) return;
        set({
          acting: false,
          message: res.failed === 0 ? `已补写反馈 ${res.repaired} 条` : null,
          error:
            res.failed > 0
              ? `反馈重试仍有 ${res.failed} 条失败：${res.errors.join("；")}`
              : null,
        });
      } catch (e) {
        if (gen !== librarySeq) return;
        set({ acting: false, error: errText(e) });
      }
    },

    retryDocs: async () => {
      const gen = librarySeq;
      set({ acting: true, error: null, message: null });
      try {
        const state = await organizeRetryDocs();
        if (gen !== librarySeq) return;
        set({
          acting: false,
          state,
          ...stateExtras(state),
          aiRemaining: state.ai_pending ?? 0,
          message: "_aim_public_docs 整理记录已保存",
          error: null,
        });
      } catch (e) {
        if (gen !== librarySeq) return;
        set({ acting: false, error: errText(e) });
      }
    },

    restoreDocs: async () => {
      const gen = librarySeq;
      set({ acting: true, error: null, message: null, restoreReport: null });
      try {
        const res = await organizeRestoreDocs();
        if (gen !== librarySeq) return null;
        await refreshAll();
        if (gen !== librarySeq) return null;
        set({
          acting: false,
          restoreReport: res,
          message: `已从 _aim_public_docs 恢复：组 ${res.applied_groups}（成员 ${res.applied_members}）、暂缓 ${res.applied_deferred}、拒绝/排除 ${res.applied_rejected}；歧义 ${res.ambiguous.length}、未匹配 ${res.unmatched.length}`,
          error: res.docs_error
            ? `_aim_public_docs 记录更新失败：${res.docs_error}`
            : null,
        });
        return res;
      } catch (e) {
        if (gen !== librarySeq) return null;
        set({ acting: false, error: errText(e) });
        return null;
      }
    },

    startAiLoop: async () => {
      const round = get().state?.round;
      if (!round || get().aiRunning || get().acting) return;
      const loop = ++aiLoopSeq;
      activeAiLoop = loop;
      const limit = get().stageLimit;
      let processedInStage = 0;
      let stageReached = false;
      let lastRemaining = get().aiRemaining;
      let identifySkippedReason: string | null = null;
      const refUsable = get().referenceUsable;
      set({
        aiRunning: true,
        aiStopping: false,
        stageProcessed: 0,
        error: null,
        message: !refUsable
          ? "未构建人物参照，正在直接执行相似面孔分组…"
          : limit > 0
            ? `开始本阶段整理（最多 ${limit} 张，每批 ${ORGANIZE_AI_BATCH_SIZE} 张），最相似的结果会优先出现`
            : "AI 后台识图与分组中…有一批结果即可开始复核",
      });
      let error: string | null = null,
        stopped = false;
      try {
        await runSeries("organize_run_ai", async () => {
          for (;;) {
            if (loop !== aiLoopSeq) return;
            const stageRem =
              limit > 0 ? Math.max(0, limit - processedInStage) : ORGANIZE_AI_BATCH_SIZE;
            const batchSize =
              limit > 0
                ? Math.min(ORGANIZE_AI_BATCH_SIZE, Math.max(1, stageRem))
                : ORGANIZE_AI_BATCH_SIZE;
            const res = await organizeRunAi(round.id, batchSize);
            if (loop !== aiLoopSeq) return;
            processedInStage += res.processed;
            lastRemaining = res.remaining;
            if (res.identify_skipped) {
              identifySkippedReason =
                res.identify_skipped_reason ??
                "未构建人物参照，本次仅完成相似面孔分组；如需自动认人请前往「人物参照」构建";
            }
            set({
              aiRemaining: res.remaining,
              stageProcessed: processedInStage,
            });
            if (res.cancelled || get().aiStopping) {
              stopped = true;
              break;
            }
            await get().refreshLight();
            if (loop !== aiLoopSeq) return;
            if (get().aiStopping) {
              stopped = true;
              break;
            }
            // Backend guarantees every call makes progress (identify batch
            // or conservative clustering) and clears remaining/cluster_pending
            // when done. Break on no progress to avoid an infinite loop.
            if (res.processed === 0) break;
            if (res.remaining <= 0 && !get().clusterPending) break;
            if (limit > 0 && processedInStage >= limit && res.remaining > 0) {
              stageReached = true;
              break;
            }
          }
        });
      } catch (e) {
        error = errText(e);
      }
      if (loop !== aiLoopSeq) return;
      try {
        await refreshAll();
      } catch (e) {
        error ??= errText(e);
      }
      if (loop !== aiLoopSeq) return;
      activeAiLoop = 0;
      const cancelled = stopped || get().aiStopping;
      set({
        aiRunning: false,
        aiStopping: false,
        error,
        message: cancelled
          ? "AI 批次已停止"
          : error
            ? null
            : identifySkippedReason
              ? stageReached
                ? `本阶段已完成 ${processedInStage} 张相似面孔分组（剩余 ${lastRemaining} 张）；${identifySkippedReason}`
                : identifySkippedReason
              : stageReached
                ? `本阶段已处理 ${processedInStage} 张（剩余 ${lastRemaining} 张待整理）；最相似的结果已排在前面，处理完这批后点「继续整理」即可继续处理后续图片`
                : "识图与分组批次处理完成",
      });
    },
    stopAiLoop: () => {
      const gen = librarySeq;
      const real = activeAiLoop !== 0 && activeAiLoop === aiLoopSeq;
      if (real && get().aiStopping) return;
      const job = useUiStore.getState().job;
      if (job && !job.finished && job.kind === "organize-ai") {
        void Promise.resolve(jobCancel(job.id)).catch(() => {
          if (gen === librarySeq && get().aiStopping)
            set({ message: "当前批次无法中断，将在本批完成后停止" });
        });
      }
      if (real) set({ aiStopping: true, message: "正在停止 AI 批次…" });
      else {
        aiLoopSeq++;
        set({ aiRunning: false, aiStopping: false, message: "AI 批次已停止" });
      }
    },

    setZoom: (z) => set({ zoom: z }),
    dismissMessage: () => set({ message: null }),
    dismissError: () => set({ error: null }),
  };
});
