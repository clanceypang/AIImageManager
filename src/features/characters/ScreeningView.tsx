import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type PointerEvent as ReactPointerEvent,
  type UIEvent as ReactUIEvent,
} from "react";
import {
  ArrowLeft,
  ArrowLeftRight,
  Bookmark,
  BookmarkCheck,
  Check,
  ChevronLeft,
  ChevronRight,
  FolderOpen,
  Heart,
  Link2,
  Maximize2,
  PanelLeft,
  PanelRight,
  Pin,
  RotateCcw,
  Trash2,
  UserPlus,
  Users,
  X,
} from "lucide-react";
import type { CharacterDto, KeepRejectedItem } from "@/lib/ipc";
import { thumbUrl } from "@/lib/ipc";
import { displayName, fmtCount } from "@/lib/format";
import SafeImg from "@/components/SafeImg";
import DetailPreview from "@/components/DetailPreview";
import {
  cancelAllPreviewPrefetches,
  prefetchNeighborOverviews,
} from "@/lib/detailPreviewIpc";
import { MIN_ZOOM, type ViewState } from "@/lib/detailPreviewMath";
import TaskBlockedBanner from "@/components/TaskBlockedBanner";
import { blockedReason, useTaskGate } from "@/lib/taskGate";
import {
  clampScreeningPaneWidths,
  classifyWorkbenchKey,
  DEFAULT_LEFT_RAIL_WIDTH,
  DEFAULT_RIGHT_RAIL_WIDTH,
  isShortcutOwnedByControl,
  MAX_LEFT_RAIL_WIDTH,
  MAX_RIGHT_RAIL_WIDTH,
  MIN_LEFT_RAIL_WIDTH,
  MIN_RIGHT_RAIL_WIDTH,
  readScreeningLayout,
  resolveDualCandidate,
  resolveIsolatedDeleteScope,
  resolveQuadSlots,
  writeScreeningLayout,
  type CompareMode,
  type PickHistoryEntry,
  type ScreeningLayoutPrefs,
} from "./screeningLogic";
import {
  SCREENING_SCOPES,
  useScreeningStore,
} from "./screeningStore";

const EMPTY_IDS: number[] = [];
const EMPTY_PICK_HISTORY: PickHistoryEntry[] = [];
const FIT_VIEW: ViewState = { zoom: MIN_ZOOM, panX: 0, panY: 0 };
import { useScreeningFullscreen } from "./useScreeningFullscreen";
import {
  ScreeningAssignDialog,
  ScreeningDeleteDialog,
  ScreeningDraftGuardDialog,
  ScreeningKeepReviewDialog,
} from "./ScreeningDialogs";
import "./screening.css";

// eslint-disable-next-line react-refresh/only-export-components
export function resolveRestoredScrollTop(
  saved: number | null,
  scrollHeight: number,
  clientHeight: number,
  forceClamp = false,
  clientWidth?: number,
  savedClientWidth?: number | null,
): number | null {
  if (saved === null || saved <= 0) return null;
  if (
    !forceClamp &&
    savedClientWidth != null &&
    savedClientWidth > 0 &&
    clientWidth != null &&
    clientWidth > savedClientWidth + 4
  ) {
    return null;
  }
  const maxScroll = Math.max(0, scrollHeight - clientHeight);
  if (maxScroll >= saved - 1) return saved;
  if (forceClamp && maxScroll > 0) return maxScroll;
  return null;
}

/**
 * 人物筛图 (docs/13 §1–§2).
 *
 * - Left: paginated thumbnails of one character only.
 * - Right: DetailPreview following the current image (works with 0..n checked).
 * - One shared selection drives favorite / assign / recycle-bin.
 * - Delete entries always confirm the exact frozen targets first.
 */
export default function ScreeningView({
  character,
  characters,
  onExit,
  onSwitchCharacter,
}: {
  character: string;
  characters: CharacterDto[];
  onExit: () => void;
  onSwitchCharacter?: (nextCharacter: string) => void;
}) {
  const activeTask = useTaskGate((s) => s.active);
  const assignBlocked = blockedReason("ops_assign", activeTask);
  const trashBlocked = blockedReason("trash_assets", activeTask);
  const keepBlocked = blockedReason("keeps_confirm", activeTask);
  const {
    assets,
    total,
    loading,
    loadingMore,
    error,
    scope,
    currentId,
    pickedIds: rawPickedIds,
    pickHistory: rawPickHistory,
    reviewSession: rawReviewSession,
    compareMode: rawCompareMode,
    comparePinnedId: rawComparePinnedId,
    compareCandidateId: rawCompareCandidateId,
    compareQuadStart: rawCompareQuadStart,
    compareSyncZoom: rawCompareSyncZoom,
    selectedIds: rawSelectedIds,
    anchorId,
    fullscreen,
    spaceAdvance,
    busy,
    outcome,
    pendingDelete,
    draftVersion,
    open,
    close,
    setScope,
    reload,
    loadMore,
    setCurrent,
    step,
    jumpToIndex,
    enterReview,
    stepReview,
    removeFromReview,
    exitReview,
    setCompareMode,
    setComparePinned,
    setCompareCandidate,
    swapCompareSlots,
    stepCompareCandidate,
    toggleCompareSyncZoom,
    replacePinnedWithCandidate,
    pickThumb,
    togglePick,
    toggleCurrentPick,
    selectAllPicks,
    invertPicks,
    clearPicks,
    undoPick,
    favoritePicked,
    confirmPickedKeeps,
    revokeKeep,
    saveDraft,
    clearSavedDraft,
    restoredScrollTop,
    consumeRestoredScrollTop,
    assignTargets,
    toggleFullscreen,
    requestDeleteSelected,
    requestDeleteFromContext,
    cancelDelete,
    confirmDelete,
    undoTrash,
    reveal,
    clearError,
    dismissOutcome,
  } = useScreeningStore();
  const pickedIds = rawPickedIds ?? EMPTY_IDS;
  const pickHistory = rawPickHistory ?? EMPTY_PICK_HISTORY;
  const reviewSession = rawReviewSession ?? null;
  const compareMode: CompareMode = rawCompareMode ?? "single";
  const comparePinnedId = rawComparePinnedId ?? null;
  const compareCandidateId = rawCompareCandidateId ?? null;
  const compareQuadStart = rawCompareQuadStart ?? 0;
  const compareSyncZoom = rawCompareSyncZoom ?? true;
  const selectedIds = rawSelectedIds ?? EMPTY_IDS;

  // V3-12: shared view state for synchronized multi-image zoom/pan.
  const [syncView, setSyncView] = useState<ViewState>(FIT_VIEW);
  const handleSyncViewChange = useCallback((next: ViewState) => {
    setSyncView(next);
  }, []);
  const switchCompareMode = useCallback(
    (mode: CompareMode) => {
      setSyncView(FIT_VIEW);
      setCompareMode?.(mode);
    },
    [setCompareMode],
  );

  // V3-10: persisted 3-pane layout state (left grid rail, center stage, right picked rail).
  const [layout, setLayout] = useState<ScreeningLayoutPrefs>(() =>
    readScreeningLayout(),
  );
  const updateLayout = useCallback(
    (updater: (prev: ScreeningLayoutPrefs) => ScreeningLayoutPrefs) => {
      setLayout((prev) => {
        const next = updater(prev);
        writeScreeningLayout(next);
        return next;
      });
    },
    [],
  );
  const bodyRef = useRef<HTMLDivElement | null>(null);
  const [bodyWidth, setBodyWidth] = useState<number>(() =>
    typeof window === "undefined"
      ? 1360
      : Math.max(600, window.innerWidth - 56),
  );
  useEffect(() => {
    const el = bodyRef.current;
    if (!el) return;
    const measure = () => {
      const w = Math.round(el.clientWidth);
      if (w > 0) setBodyWidth(w);
    };
    measure();
    if (typeof ResizeObserver !== "undefined") {
      const ro = new ResizeObserver(measure);
      ro.observe(el);
      return () => ro.disconnect();
    }
    window.addEventListener("resize", measure);
    return () => window.removeEventListener("resize", measure);
  }, []);

  const panes = useMemo(
    () =>
      clampScreeningPaneWidths({
        containerWidth: bodyWidth,
        leftWidth: layout.leftWidth,
        rightWidth: layout.rightWidth,
        leftOpen: layout.leftOpen,
        rightOpen: layout.rightOpen,
      }),
    [
      bodyWidth,
      layout.leftWidth,
      layout.rightWidth,
      layout.leftOpen,
      layout.rightOpen,
    ],
  );

  const splitterDragRef = useRef<{
    side: "left" | "right";
    startX: number;
    startWidth: number;
    pointerId: number;
  } | null>(null);

  const onSplitterPointerDown = (
    side: "left" | "right",
    e: ReactPointerEvent<HTMLDivElement>,
  ) => {
    if (e.button !== 0) return;
    e.preventDefault();
    splitterDragRef.current = {
      side,
      startX: e.clientX,
      startWidth: side === "left" ? panes.left : panes.right,
      pointerId: e.pointerId,
    };
    try {
      e.currentTarget.setPointerCapture(e.pointerId);
    } catch {
      /* best-effort */
    }
  };

  const onSplitterPointerMove = (e: ReactPointerEvent<HTMLDivElement>) => {
    const drag = splitterDragRef.current;
    if (!drag || drag.pointerId !== e.pointerId) return;
    const dx = e.clientX - drag.startX;
    if (drag.side === "left") {
      const nextW = Math.min(
        MAX_LEFT_RAIL_WIDTH,
        Math.max(MIN_LEFT_RAIL_WIDTH, drag.startWidth + dx),
      );
      updateLayout((prev) => ({ ...prev, leftWidth: Math.round(nextW) }));
    } else {
      const nextW = Math.min(
        MAX_RIGHT_RAIL_WIDTH,
        Math.max(MIN_RIGHT_RAIL_WIDTH, drag.startWidth - dx),
      );
      updateLayout((prev) => ({ ...prev, rightWidth: Math.round(nextW) }));
    }
  };

  const endSplitterDrag = (e: ReactPointerEvent<HTMLDivElement>) => {
    const drag = splitterDragRef.current;
    if (!drag || drag.pointerId !== e.pointerId) return;
    splitterDragRef.current = null;
    try {
      if (e.currentTarget.hasPointerCapture(e.pointerId)) {
        e.currentTarget.releasePointerCapture(e.pointerId);
      }
    } catch {
      /* ignore */
    }
  };

  // The overlay is only real fullscreen while an image is shown; entering /
  // exiting also drives the desktop window fullscreen (Tauri first, DOM
  // fallback) with serialized transitions and restore on unmount.
  const hasCurrentAsset =
    currentId !== null && assets.some((a) => a.id === currentId);
  useScreeningFullscreen(fullscreen && hasCurrentAsset);

  // V3-22: Bounded neighbor overview prefetch (max 2 adjacent images, low
  // priority behind foreground decode, cancelled on rapid flip or leave).
  useEffect(() => {
    if (currentId === null || compareMode !== "single") {
      cancelAllPreviewPrefetches();
      return;
    }
    const idx = assets.findIndex((a) => a.id === currentId);
    if (idx < 0) return;
    const neighbors = [assets[idx + 1], assets[idx - 1]].filter(
      (a): a is NonNullable<typeof a> => Boolean(a),
    );
    const timer = window.setTimeout(() => {
      prefetchNeighborOverviews(neighbors);
    }, 35);
    return () => {
      window.clearTimeout(timer);
    };
  }, [currentId, assets, compareMode]);

  useEffect(() => () => cancelAllPreviewPrefetches(), []);

  const [ctxMenu, setCtxMenu] = useState<{
    assetId: number;
    x: number;
    y: number;
  } | null>(null);
  const [assignModal, setAssignModal] = useState<{
    ids: number[];
    target: string;
  } | null>(null);
  const [pendingGuard, setPendingGuard] = useState<{
    label: string;
    run: () => void;
  } | null>(null);
  const [savingDraftBeforeNav, setSavingDraftBeforeNav] = useState(false);
  const [keepReviewOpen, setKeepReviewOpen] = useState(false);
  const [keepReviewError, setKeepReviewError] = useState<string | null>(null);
  const [keepReviewRejected, setKeepReviewRejected] = useState<
    KeepRejectedItem[]
  >([]);
  const [previewZoomed, setPreviewZoomed] = useState(false);
  const hoverTimerRef = useRef<number | null>(null);
  const suppressHoverUntilRef = useRef(0);
  const gridPaneRef = useRef<HTMLDivElement | null>(null);
  const lastGridScrollRef = useRef(0);
  const savedScrollBeforeFsRef = useRef<number | null>(null);
  const savedWidthBeforeFsRef = useRef<number | null>(null);
  const pendingScrollRestoreRef = useRef<number | null>(null);
  const prevFullscreenRef = useRef(false);
  const hoverBlockedRef = useRef(false);
  hoverBlockedRef.current = Boolean(
    previewZoomed ||
      fullscreen ||
      reviewSession ||
      compareMode !== "single" ||
      ctxMenu ||
      pendingDelete ||
      assignModal ||
      pendingGuard ||
      keepReviewOpen,
  );
  useEffect(
    () => () => window.clearTimeout(hoverTimerRef.current ?? undefined),
    [],
  );

  const scheduleHoverPreview = (id: number) => {
    if (hoverBlockedRef.current || Date.now() < suppressHoverUntilRef.current) {
      return;
    }
    window.clearTimeout(hoverTimerRef.current ?? undefined);
    hoverTimerRef.current = window.setTimeout(() => {
      hoverTimerRef.current = null;
      if (
        !hoverBlockedRef.current &&
        Date.now() >= suppressHoverUntilRef.current
      ) {
        setCurrent(id);
      }
    }, 50);
  };

  useEffect(() => {
    void open(character);
    return () => close();
  }, [character, open, close]);

  // Restore persisted/origin scrollTop once assets have rendered (V3-07 resume + V3-09 review exit).
  useLayoutEffect(() => {
    if (loading || assets.length === 0 || restoredScrollTop === null) return;
    const el = gridPaneRef.current;
    if (!el) return;
    const target = restoredScrollTop;
    const apply = () => {
      const maxScroll = Math.max(0, el.scrollHeight - el.clientHeight);
      const next = Math.min(target, maxScroll);
      el.scrollTop = next;
      lastGridScrollRef.current = next;
    };
    apply();
    const raf = window.requestAnimationFrame(() => {
      apply();
      consumeRestoredScrollTop?.();
    });
    return () => window.cancelAnimationFrame(raf);
  }, [loading, assets.length, restoredScrollTop, consumeRestoredScrollTop]);

  // Debounced auto-save for the current character/scope pick draft (V3-07).
  // Paused during library scan, busy ops, or while guard dialog is open.
  // If the user empties picks back to 0 while an older saved draft exists,
  // clear that stale draft after the debounce window so ghost picks do not
  // resurrect upon re-entering.
  useEffect(() => {
    if (
      loading ||
      busy ||
      pendingGuard ||
      activeTask === "scan_library" ||
      (pickedIds.length === 0 && draftVersion == null)
    ) {
      return;
    }
    const timer = window.setTimeout(() => {
      if (pickedIds.length === 0) {
        void clearSavedDraft?.();
      } else {
        void saveDraft?.(lastGridScrollRef.current);
      }
    }, 800);
    return () => window.clearTimeout(timer);
  }, [
    loading,
    busy,
    pendingGuard,
    activeTask,
    pickedIds,
    draftVersion,
    currentId,
    anchorId,
    saveDraft,
    clearSavedDraft,
  ]);

  // Preserve and restore the left grid scrollTop across native fullscreen
  // transitions: entering fullscreen widens the underlying grid so the
  // browser clamps scrollTop to 0 when total height shrinks below viewport.
  useLayoutEffect(() => {
    const activeFs = Boolean(fullscreen && hasCurrentAsset);
    const wasFs = prevFullscreenRef.current;
    prevFullscreenRef.current = activeFs;
    if (!wasFs && activeFs) {
      const top = gridPaneRef.current?.scrollTop ?? lastGridScrollRef.current;
      savedScrollBeforeFsRef.current = top;
      savedWidthBeforeFsRef.current = gridPaneRef.current?.clientWidth ?? null;
      pendingScrollRestoreRef.current = null;
      return;
    }
    if (wasFs && !activeFs) {
      const target = savedScrollBeforeFsRef.current;
      const savedWidth = savedWidthBeforeFsRef.current;
      savedScrollBeforeFsRef.current = null;
      savedWidthBeforeFsRef.current = null;
      if (target === null || target <= 0) return;
      pendingScrollRestoreRef.current = target;
      const el = gridPaneRef.current;
      if (!el) return;

      const tryRestore = (forceClamp = false) => {
        const nextTop = resolveRestoredScrollTop(
          pendingScrollRestoreRef.current,
          el.scrollHeight,
          el.clientHeight,
          forceClamp,
          el.clientWidth,
          savedWidth,
        );
        if (nextTop !== null) {
          el.scrollTop = nextTop;
          lastGridScrollRef.current = nextTop;
          pendingScrollRestoreRef.current = null;
        }
      };

      const cancelRestore = () => {
        pendingScrollRestoreRef.current = null;
      };

      const raf = window.requestAnimationFrame(() => tryRestore(false));
      const ro =
        typeof ResizeObserver !== "undefined"
          ? new ResizeObserver(() => tryRestore(false))
          : null;
      ro?.observe(el);
      const onResize = () => tryRestore(false);
      window.addEventListener("resize", onResize);
      el.addEventListener("wheel", cancelRestore, { passive: true });
      el.addEventListener("pointerdown", cancelRestore, { passive: true });
      const timer = window.setTimeout(() => tryRestore(true), 800);
      return () => {
        window.cancelAnimationFrame(raf);
        window.clearTimeout(timer);
        ro?.disconnect();
        window.removeEventListener("resize", onResize);
        el.removeEventListener("wheel", cancelRestore);
        el.removeEventListener("pointerdown", cancelRestore);
      };
    }
  }, [fullscreen, hasCurrentAsset]);

  // Refs so the single keyboard listener always sees the latest modal state
  // without re-subscribing on every selection change.
  const modalRef = useRef(false);
  modalRef.current = Boolean(
    pendingDelete || assignModal || pendingGuard || keepReviewOpen,
  );
  const ctxRef = useRef(false);
  ctxRef.current = ctxMenu !== null;

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const t = e.target as HTMLElement | null;
      const interactiveNonTileButton = Boolean(
        t?.closest?.("button, a, select, [role='button'], [role='menuitem']") &&
          !t.closest(".screen-tile-main"),
      );
      const action = classifyWorkbenchKey({
        key: e.key,
        code: e.code,
        ctrlOrMeta: e.ctrlKey || e.metaKey,
        shiftKey: e.shiftKey,
        altKey: e.altKey,
        repeat: e.repeat,
        isComposing: e.isComposing,
        defaultPrevented: e.defaultPrevented,
        modalOpen: modalRef.current,
        ctxOpen: ctxRef.current,
        controlOwnsKey: isShortcutOwnedByControl(t),
        interactiveNonTileButton,
      });
      switch (action) {
        case "none":
          return;
        case "prevent-only":
          e.preventDefault();
          return;
        case "undo-pick":
          e.preventDefault();
          undoPick?.();
          return;
        case "select-all-picks":
          e.preventDefault();
          selectAllPicks?.();
          return;
        case "escape":
          if (ctxRef.current) {
            e.preventDefault();
            setCtxMenu(null);
            return;
          }
          if (useScreeningStore.getState().fullscreen) {
            e.preventDefault();
            toggleFullscreen(false);
            return;
          }
          if (useScreeningStore.getState().compareMode !== "single") {
            e.preventDefault();
            switchCompareMode("single");
            return;
          }
          if (useScreeningStore.getState().reviewSession) {
            e.preventDefault();
            exitReview?.();
          }
          return;
        case "step-prev":
          e.preventDefault();
          if (useScreeningStore.getState().reviewSession) {
            stepReview?.(-1);
          } else if (useScreeningStore.getState().compareMode !== "single") {
            void stepCompareCandidate?.(-1);
          } else {
            void step(-1);
          }
          return;
        case "step-next":
          e.preventDefault();
          if (useScreeningStore.getState().reviewSession) {
            stepReview?.(1);
          } else if (useScreeningStore.getState().compareMode !== "single") {
            void stepCompareCandidate?.(1);
          } else {
            void step(1);
          }
          return;
        case "mode-single":
          e.preventDefault();
          switchCompareMode("single");
          return;
        case "mode-dual":
          e.preventDefault();
          switchCompareMode("dual");
          return;
        case "mode-quad":
          e.preventDefault();
          switchCompareMode("quad");
          return;
        case "compare-prev":
          e.preventDefault();
          if (useScreeningStore.getState().reviewSession) {
            stepReview?.(-1);
          } else {
            void stepCompareCandidate?.(-1);
          }
          return;
        case "compare-next":
          e.preventDefault();
          if (useScreeningStore.getState().reviewSession) {
            stepReview?.(1);
          } else {
            void stepCompareCandidate?.(1);
          }
          return;
        case "compare-replace":
          if (useScreeningStore.getState().compareMode !== "single") {
            e.preventDefault();
            void replacePinnedWithCandidate?.();
          }
          return;
        case "toggle-pick-current":
          e.preventDefault();
          {
            const st = useScreeningStore.getState();
            if (st.reviewSession) {
              removeFromReview?.(st.reviewSession.activeId);
            } else if (st.compareMode === "dual" && st.compareCandidateId !== null) {
              togglePick?.(st.compareCandidateId);
            } else {
              void toggleCurrentPick?.();
            }
          }
          return;
        case "toggle-left-rail":
          e.preventDefault();
          updateLayout((prev) => ({ ...prev, leftOpen: !prev.leftOpen }));
          return;
        case "toggle-right-rail":
          e.preventDefault();
          updateLayout((prev) => ({ ...prev, rightOpen: !prev.rightOpen }));
          return;
        case "reset-layout":
          e.preventDefault();
          updateLayout((prev) => ({
            ...prev,
            leftWidth: DEFAULT_LEFT_RAIL_WIDTH,
            rightWidth: DEFAULT_RIGHT_RAIL_WIDTH,
          }));
          return;
        case "delete":
          e.preventDefault();
          requestDeleteSelected();
          return;
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [
    step,
    stepReview,
    exitReview,
    removeFromReview,
    toggleCurrentPick,
    togglePick,
    requestDeleteSelected,
    toggleFullscreen,
    selectAllPicks,
    undoPick,
    updateLayout,
    switchCompareMode,
    stepCompareCandidate,
    replacePinnedWithCandidate,
  ]);

  useEffect(() => {
    if (!ctxMenu) return;
    const closeMenu = () => setCtxMenu(null);
    const onDown = (e: MouseEvent) => {
      const el = e.target as HTMLElement | null;
      if (el && typeof el.closest === "function" && el.closest(".screen-context"))
        return;
      closeMenu();
    };
    window.addEventListener("mousedown", onDown);
    window.addEventListener("resize", closeMenu);
    window.addEventListener("blur", closeMenu);
    return () => {
      window.removeEventListener("mousedown", onDown);
      window.removeEventListener("resize", closeMenu);
      window.removeEventListener("blur", closeMenu);
    };
  }, [ctxMenu]);

  const pickedSet = useMemo(() => new Set(pickedIds), [pickedIds]);
  const assetById = useMemo(() => {
    const map = new Map<number, { asset: (typeof assets)[number]; index: number }>();
    for (let i = 0; i < assets.length; i++) {
      map.set(assets[i].id, { asset: assets[i], index: i });
    }
    return map;
  }, [assets]);
  const pickedEntries = useMemo(
    () =>
      pickedIds
        .map((id) => assetById.get(id))
        .filter((entry): entry is NonNullable<typeof entry> => Boolean(entry)),
    [pickedIds, assetById],
  );
  const current =
    currentId !== null ? (assetById.get(currentId)?.asset ?? null) : null;
  const currentIndex =
    currentId !== null ? (assetById.get(currentId)?.index ?? -1) : -1;
  const reviewAsset = reviewSession
    ? (assetById.get(reviewSession.activeId)?.asset ?? null)
    : null;
  const reviewPos = reviewSession
    ? pickedIds.indexOf(reviewSession.activeId)
    : -1;
  const displayedAsset = reviewAsset ?? current;
  const resolvedPinnedId =
    comparePinnedId !== null && assetById.has(comparePinnedId)
      ? comparePinnedId
      : (current?.id ?? assets[0]?.id ?? null);
  const pinnedAsset =
    resolvedPinnedId !== null ? (assetById.get(resolvedPinnedId)?.asset ?? null) : null;
  const resolvedCandidateId =
    compareMode === "dual"
      ? resolveDualCandidate(assets, resolvedPinnedId, compareCandidateId)
      : null;
  const candidateAsset =
    resolvedCandidateId !== null
      ? (assetById.get(resolvedCandidateId)?.asset ?? null)
      : null;
  const quadSlotAssets = useMemo(() => {
    if (compareMode !== "quad") return [null, null, null, null] as const;
    const ids = resolveQuadSlots(assets, compareQuadStart, resolvedPinnedId);
    return ids.map((id) => (id !== null ? (assetById.get(id)?.asset ?? null) : null));
  }, [compareMode, assets, compareQuadStart, resolvedPinnedId, assetById]);
  const remaining = Math.max(0, total - assets.length);

  const handleProgressJump = useCallback(
    async (targetIdx: number) => {
      window.clearTimeout(hoverTimerRef.current ?? undefined);
      hoverTimerRef.current = null;
      suppressHoverUntilRef.current = Date.now() + 450;
      const targetId = await jumpToIndex?.(targetIdx);
      if (targetId == null) return;
      suppressHoverUntilRef.current = Date.now() + 450;
      window.requestAnimationFrame(() => {
        const el = gridPaneRef.current?.querySelector(
          `[data-asset-id="${targetId}"]`,
        );
        if (el && typeof el.scrollIntoView === "function") {
          el.scrollIntoView({ block: "nearest" });
        }
      });
    },
    [jumpToIndex],
  );

  const onGridScroll = (e: ReactUIEvent<HTMLDivElement>) => {
    const el = e.currentTarget;
    if (!fullscreen && pendingScrollRestoreRef.current === null) {
      lastGridScrollRef.current = el.scrollTop;
    }
    if (remaining <= 0 || loadingMore) return;
    if (el.scrollHeight - el.scrollTop - el.clientHeight < 320) void loadMore();
  };

  const guardDraftTransition = (label: string, run: () => void) => {
    if (pickedIds.length === 0) {
      run();
      return;
    }
    setPendingGuard({ label, run });
  };

  const openAssignFor = (ids: number[]) => {
    if (ids.length === 0 || busy || assignBlocked !== null) return;
    setAssignModal({ ids: [...ids], target: "" });
  };

  const openKeepReview = () => {
    setKeepReviewError(null);
    setKeepReviewRejected([]);
    setKeepReviewOpen(true);
  };

  const handleConfirmKeep = async () => {
    setKeepReviewError(null);
    setKeepReviewRejected([]);
    try {
      const res = await confirmPickedKeeps?.(pickedIds);
      if (!res) return;
      if (res.rejected && res.rejected.length > 0) {
        setKeepReviewRejected(res.rejected);
        setKeepReviewError(
          `确认未执行：有 ${res.rejected.length} 张图片失效或内容已变化，本轮草稿已保留。`,
        );
        return;
      }
      setKeepReviewOpen(false);
    } catch (e) {
      setKeepReviewError(
        e instanceof Error ? e.message : String(e || "写入失败，请重试"),
      );
    }
  };

  const handleAssign = () => {
    if (!assignModal || busy === "assign") return;
    const target = assignModal.target.trim();
    if (!target || assignModal.ids.length === 0) return;
    const needsCreate = !characters.some((c) => c.name === target);
    const frozenIds = [...assignModal.ids];
    setAssignModal(null);
    void assignTargets?.(frozenIds, target, { createCharacter: needsCreate });
  };

  const ctxAsset = ctxMenu
    ? (assets.find((a) => a.id === ctxMenu.assetId) ?? null)
    : null;
  const ctxDeleteScope = ctxAsset
    ? resolveIsolatedDeleteScope(selectedIds, ctxAsset.id)
    : null;

  return (
    <div className="screen-root" data-testid="screening-view">
      <header className="screen-header">
        <button
          type="button"
          className="screen-back"
          onClick={() => guardDraftTransition("退出人物筛图", onExit)}
        >
          <ArrowLeft size={14} />
          返回人物详情
        </button>
        <div className="screen-title">
          <strong title={displayName(character)}>
            筛图 · {displayName(character)}
          </strong>
          {onSwitchCharacter && characters.length > 1 && (
            <select
              aria-label="切换筛图人物"
              data-testid="screening-char-select"
              className="screen-char-select"
              value={character}
              disabled={loading || !!busy}
              onChange={(e) => {
                const next = e.target.value;
                if (!next || next === character) return;
                guardDraftTransition(`切换到「${displayName(next)}」`, () =>
                  onSwitchCharacter(next),
                );
              }}
            >
              {characters.map((c) => (
                <option key={c.name} value={c.name}>
                  {displayName(c.name)} ({fmtCount(c.count)})
                </option>
              ))}
            </select>
          )}
          <span>
            {loading
              ? "加载中…"
              : `已显示 ${fmtCount(assets.length)} / ${fmtCount(total)} 张`}
          </span>
        </div>
        <div className="screen-scopes" role="group" aria-label="筛选范围">
          {SCREENING_SCOPES.map((sc) => (
            <button
              key={sc.value}
              type="button"
              className={`screen-scope${scope === sc.value ? " is-active" : ""}`}
              aria-pressed={scope === sc.value}
              disabled={loading}
              onClick={() => {
                if (sc.value === scope) return;
                guardDraftTransition(`切换到「${sc.label}」`, () => {
                  void setScope(sc.value);
                });
              }}
            >
              {sc.label}
            </button>
          ))}
        </div>
        <div className="screen-rail-toggles" role="group" aria-label="侧栏开关">
          <button
            type="button"
            data-testid="screening-toggle-left"
            className={`screen-rail-toggle${layout.leftOpen ? " is-active" : ""}`}
            aria-pressed={layout.leftOpen}
            title="收起或展开左缩略图栏（Q）"
            onClick={() =>
              updateLayout((prev) => ({ ...prev, leftOpen: !prev.leftOpen }))
            }
          >
            <PanelLeft size={13} />
            左栏
          </button>
          <button
            type="button"
            data-testid="screening-toggle-right"
            className={`screen-rail-toggle${layout.rightOpen ? " is-active" : ""}`}
            aria-pressed={layout.rightOpen}
            title="收起或展开右入选复看栏（W）"
            onClick={() =>
              updateLayout((prev) => ({ ...prev, rightOpen: !prev.rightOpen }))
            }
          >
            <PanelRight size={13} />
            入选栏
          </button>
        </div>
        <span className="screen-header-note ml-auto whitespace-nowrap text-[11px] text-[var(--text-faint)]">
          {"好图草稿与回收隔离"}
        </span>
      </header>

      <TaskBlockedBanner
        activeTask={activeTask}
        blocked={assignBlocked ?? trashBlocked}
        actionHint="指派与移入回收站按钮"
        currentView="characters"
      />

      <div ref={bodyRef} className="screen-body">
        {layout.leftOpen && (
          <>
            <div
              ref={gridPaneRef}
              data-testid="screening-left-rail"
              className="screen-grid-pane"
              style={{ width: panes.left }}
              onScroll={onGridScroll}
              onClick={() => {
                if (ctxMenu) setCtxMenu(null);
              }}
            >
          {error && (
            <div className="screen-error-bar" role="alert">
              <span className="min-w-0 break-words">{error}</span>
              <span className="flex shrink-0 items-center gap-2">
                <button
                  type="button"
                  className="text-xs underline"
                  onClick={() => void reload()}
                >
                  重试
                </button>
                <button
                  type="button"
                  className="text-xs"
                  aria-label="关闭错误提示"
                  onClick={clearError}
                >
                  <X size={13} />
                </button>
              </span>
            </div>
          )}

          {loading && assets.length === 0 ? (
            <div className="screen-grid-empty">正在加载该人物的图片…</div>
          ) : assets.length === 0 ? (
            <div className="screen-grid-empty">
              <Users size={28} className="opacity-60" />
              <p>
                {scope === "all"
                  ? "该人物还没有图片，或图片已被全部移走。"
                  : "当前筛选范围内没有图片，可切换到「全部」查看。"}
              </p>
            </div>
          ) : (
            <>
              <div className="screen-grid">
                {assets.map((a) => {
                  const picked = pickedSet.has(a.id);
                  const isCurrent = a.id === currentId;
                  return (
                    <div
                      key={a.id}
                      data-asset-id={a.id}
                      className={`screen-tile${picked ? " is-selected" : ""}${
                        isCurrent ? " is-current" : ""
                      }`}
                      onMouseEnter={() => scheduleHoverPreview(a.id)}
                    >
                      <button
                        type="button"
                        className="screen-tile-main"
                        aria-label={`预览 ${a.filename}`}
                        aria-pressed={isCurrent}
                        title={`${a.filename}（悬停或单击预览，Ctrl 挑选，Shift 连选，双击全屏，右键操作）`}
                        onClick={(e) => {
                          window.clearTimeout(hoverTimerRef.current ?? undefined);
                          hoverTimerRef.current = null;
                          if (
                            compareMode === "dual" &&
                            !(e.ctrlKey || e.metaKey) &&
                            !e.shiftKey
                          ) {
                            if (a.id !== resolvedPinnedId) {
                              setCompareCandidate?.(a.id);
                            }
                            return;
                          }
                          pickThumb?.(a.id, {
                            ctrl: e.ctrlKey || e.metaKey,
                            shift: e.shiftKey,
                          });
                        }}
                        onDoubleClick={() => {
                          setCurrent(a.id);
                          toggleFullscreen(true);
                        }}
                        onContextMenu={(e) => {
                          e.preventDefault();
                          e.stopPropagation();
                          if (ctxMenu) setCtxMenu(null);
                          setCtxMenu({ assetId: a.id, x: e.clientX, y: e.clientY });
                        }}
                      >
                        {a.content_hash ? (
                          <SafeImg
                            src={thumbUrl(a.content_hash, 320)}
                            alt={a.filename}
                            loading="lazy"
                            decoding="async"
                            draggable={false}
                          />
                        ) : (
                          <span className="screen-tile-fallback">
                            <Users size={22} />
                          </span>
                        )}
                        <span className="screen-tile-name">{a.filename}</span>
                      </button>
                      {(a.kept === 1 || a.favorite === 1) && (
                        <div className="screen-tile-badges">
                          {a.kept === 1 && (
                            <span
                              data-testid="tile-kept-badge"
                              className={`screen-badge screen-badge-kept${a.keep_content_changed ? " is-changed" : ""}`}
                              title={
                                a.keep_content_changed
                                  ? "普通保留（原文件内容已变化，建议复核）"
                                  : "已普通保留"
                              }
                            >
                              <Bookmark size={10} className="fill-current" />
                            </span>
                          )}
                          {a.favorite === 1 && (
                            <span
                              data-testid="tile-fav-badge"
                              className="screen-badge screen-badge-fav"
                              title="已收藏（爱心）"
                            >
                              <Heart size={10} className="fill-current" />
                            </span>
                          )}
                        </div>
                      )}
                      <button
                        type="button"
                        role="checkbox"
                        aria-checked={picked}
                        aria-label={`${picked ? "移出本轮挑选" : "勾选"} ${a.filename}`}
                        className="screen-check"
                        onClick={(e) => {
                          e.stopPropagation();
                          togglePick?.(a.id, { shift: e.shiftKey });
                        }}
                      >
                        {picked && <Check size={13} />}
                      </button>
                    </div>
                  );
                })}
              </div>
              {remaining > 0 && (
                <div className="screen-grid-more">
                  <button
                    type="button"
                    className="screen-btn"
                    disabled={loadingMore}
                    onClick={() => void loadMore()}
                  >
                    {loadingMore
                      ? "加载中…"
                      : `加载更多（剩余 ${fmtCount(remaining)} 张）`}
                  </button>
                </div>
              )}
            </>
          )}
            </div>
            <div
              role="separator"
              tabIndex={0}
              data-testid="screening-left-splitter"
              aria-orientation="vertical"
              aria-label="调整左缩略图栏宽度"
              aria-valuemin={MIN_LEFT_RAIL_WIDTH}
              aria-valuemax={MAX_LEFT_RAIL_WIDTH}
              aria-valuenow={panes.left}
              title="拖动调整左栏宽度，双击或按 Home 复位"
              className="screen-splitter"
              onPointerDown={(e) => onSplitterPointerDown("left", e)}
              onPointerMove={onSplitterPointerMove}
              onPointerUp={endSplitterDrag}
              onPointerCancel={endSplitterDrag}
              onLostPointerCapture={endSplitterDrag}
              onDoubleClick={() =>
                updateLayout((prev) => ({
                  ...prev,
                  leftWidth: DEFAULT_LEFT_RAIL_WIDTH,
                }))
              }
              onKeyDown={(e) => {
                if (e.key === "ArrowLeft" || e.key === "ArrowRight") {
                  e.preventDefault();
                  const delta = e.key === "ArrowRight" ? 16 : -16;
                  updateLayout((prev) => ({
                    ...prev,
                    leftWidth: Math.min(
                      MAX_LEFT_RAIL_WIDTH,
                      Math.max(MIN_LEFT_RAIL_WIDTH, prev.leftWidth + delta),
                    ),
                  }));
                } else if (e.key === "Home") {
                  e.preventDefault();
                  updateLayout((prev) => ({
                    ...prev,
                    leftWidth: DEFAULT_LEFT_RAIL_WIDTH,
                  }));
                }
              }}
            >
              <span className="screen-splitter-line" />
              <span className="screen-splitter-pill" />
            </div>
          </>
        )}

        <section
          className="screen-preview"
          data-testid="screening-center-stage"
          data-compare-mode={compareMode}
          aria-label="图片预览"
        >
          <div className="screen-preview-head">
            <div
              className="screen-mode-group"
              role="group"
              aria-label="对比模式"
              data-testid="screening-mode-group"
            >
              {(
                [
                  { id: "single", label: "单图", keyHint: "1" },
                  { id: "dual", label: "双图", keyHint: "2" },
                  { id: "quad", label: "四图", keyHint: "4" },
                ] as const
              ).map((m) => (
                <button
                  key={m.id}
                  type="button"
                  data-testid={`mode-btn-${m.id}`}
                  className={`screen-mode-btn${compareMode === m.id ? " is-active" : ""}`}
                  aria-pressed={compareMode === m.id}
                  disabled={assets.length === 0}
                  title={`${m.label}模式（快捷键 ${m.keyHint}）`}
                  onClick={() => switchCompareMode(m.id)}
                >
                  {m.label}
                </button>
              ))}
            </div>

            {compareMode === "single" ? (
              displayedAsset ? (
                <>
                  {reviewSession && reviewAsset && (
                    <span
                      className="screen-review-pill"
                      data-testid="screening-review-badge"
                    >
                      复看入选 {reviewPos + 1}/{pickedIds.length}
                    </span>
                  )}
                  <span
                    className="screen-preview-name"
                    title={displayedAsset.filename}
                  >
                    {displayedAsset.filename}
                  </span>
                  {reviewSession && reviewAsset ? (
                    <>
                      <button
                        type="button"
                        data-testid="screening-review-exit"
                        className="screen-preview-toggle is-review-return"
                        onClick={() => exitReview?.()}
                        title="退出复看并回到原浏览位置（Esc）"
                      >
                        <ArrowLeft size={12} />
                        返回第 {reviewSession.originIndex + 1} 张 (Esc)
                      </button>
                      <button
                        type="button"
                        data-testid="screening-review-remove"
                        className="screen-preview-toggle"
                        onClick={() => removeFromReview?.(reviewAsset.id)}
                        title="将当前复看图移出本轮入选（Ctrl+Z 可撤销）"
                      >
                        <X size={12} />
                        移出入选
                      </button>
                    </>
                  ) : (
                    <button
                      type="button"
                      role="checkbox"
                      aria-checked={pickedSet.has(displayedAsset.id)}
                      className="screen-preview-toggle"
                      onClick={() => togglePick?.(displayedAsset.id)}
                      title="切换当前图入选草稿（空格）"
                    >
                      <Check size={12} />
                      {pickedSet.has(displayedAsset.id) ? "已入选" : "入选"}
                    </button>
                  )}
                  <button
                    type="button"
                    className="screen-preview-toggle"
                    onClick={() => {
                      if (reviewAsset) setCurrent(reviewAsset.id);
                      toggleFullscreen(true);
                    }}
                    title="全屏查看（双击图片）"
                  >
                    <Maximize2 size={12} />
                    全屏
                  </button>
                </>
              ) : null
            ) : (
              <>
                <span className="screen-preview-name">
                  {compareMode === "dual"
                    ? "左槽固定 · A/D 换右候选 · E 替换固定（仅改本轮草稿）"
                    : "左上固定 · 四图严格去重 · 并发限流保护"}
                </span>
                <button
                  type="button"
                  data-testid="compare-sync-toggle"
                  aria-pressed={compareSyncZoom}
                  className={`screen-preview-toggle${compareSyncZoom ? " is-review-return" : ""}`}
                  onClick={() => toggleCompareSyncZoom?.()}
                  title="开启或关闭多图同步缩放与平移"
                >
                  <Link2 size={12} />
                  {compareSyncZoom ? "同步缩放" : "独立缩放"}
                </button>
                {compareMode === "dual" ? (
                  <>
                    <button
                      type="button"
                      data-testid="compare-swap-btn"
                      className="screen-preview-toggle"
                      disabled={!pinnedAsset || !candidateAsset}
                      onClick={() => swapCompareSlots?.()}
                      title="交换左右两图"
                    >
                      <ArrowLeftRight size={12} />
                      交换
                    </button>
                    <button
                      type="button"
                      data-testid="compare-replace-btn"
                      className="screen-btn screen-btn-primary screen-compare-replace-cta"
                      disabled={!pinnedAsset || !candidateAsset}
                      onClick={() => void replacePinnedWithCandidate?.()}
                      title="用右侧候选替换左侧固定图（仅改本轮草稿，不动保留与爱心，Ctrl+Z 可恢复，快捷键 E）"
                    >
                      E 替换固定
                    </button>
                  </>
                ) : (
                  <>
                    <button
                      type="button"
                      data-testid="quad-prev-btn"
                      className="screen-preview-toggle"
                      disabled={compareQuadStart <= 0}
                      onClick={() => void stepCompareCandidate?.(-1)}
                      title="上一组候选（A / ←）"
                    >
                      <ChevronLeft size={12} />
                      上一组
                    </button>
                    <button
                      type="button"
                      data-testid="quad-next-btn"
                      className="screen-preview-toggle"
                      disabled={
                        assets.length <= 4 && assets.length >= total
                      }
                      onClick={() => void stepCompareCandidate?.(1)}
                      title="下一组候选（D / →）"
                    >
                      下一组
                      <ChevronRight size={12} />
                    </button>
                  </>
                )}
              </>
            )}
          </div>

          <div className="screen-preview-stage">
            {compareMode === "dual" ? (
              pinnedAsset ? (
                <div
                  className="screen-compare-dual"
                  data-testid="compare-dual-stage"
                >
                  <div
                    className="screen-compare-slot is-pinned"
                    data-testid="compare-slot-pinned"
                    data-asset-id={pinnedAsset.id}
                  >
                    <div className="screen-compare-slot-head">
                      <span className="screen-pin-badge">
                        <Pin size={11} />
                        固定
                      </span>
                      <span
                        className="screen-compare-slot-name"
                        title={pinnedAsset.filename}
                      >
                        {pinnedAsset.filename}
                      </span>
                      {pinnedAsset.kept === 1 && (
                        <span
                          className="screen-slot-mark is-kept"
                          title="已普通保留"
                        >
                          <Bookmark size={11} className="fill-current" />
                        </span>
                      )}
                      {pinnedAsset.favorite === 1 && (
                        <span
                          className="screen-slot-mark is-fav"
                          title="已收藏（爱心）"
                        >
                          <Heart size={11} className="fill-current" />
                        </span>
                      )}
                      <button
                        type="button"
                        role="checkbox"
                        aria-checked={pickedSet.has(pinnedAsset.id)}
                        className="screen-preview-toggle"
                        onClick={() => togglePick?.(pinnedAsset.id)}
                        title="切换固定图入选本轮草稿"
                      >
                        <Check size={11} />
                        {pickedSet.has(pinnedAsset.id) ? "已入选" : "入选"}
                      </button>
                    </div>
                    <div className="screen-compare-slot-body">
                      <DetailPreview
                        asset={pinnedAsset}
                        controlledView={compareSyncZoom ? syncView : null}
                        onViewChange={
                          compareSyncZoom ? handleSyncViewChange : undefined
                        }
                        onZoomChange={setPreviewZoomed}
                        compact
                      />
                    </div>
                  </div>

                  <div
                    className="screen-compare-slot is-candidate"
                    data-testid="compare-slot-candidate"
                    data-asset-id={candidateAsset?.id ?? ""}
                  >
                    {candidateAsset ? (
                      <>
                        <div className="screen-compare-slot-head">
                          <span className="screen-cand-badge">候选</span>
                          <span
                            className="screen-compare-slot-name"
                            title={candidateAsset.filename}
                          >
                            {candidateAsset.filename}
                          </span>
                          <button
                            type="button"
                            className="screen-progress-step"
                            data-testid="compare-cand-prev"
                            aria-label="上一候选"
                            title="上一候选（A）"
                            onClick={() => void stepCompareCandidate?.(-1)}
                          >
                            <ChevronLeft size={12} />
                          </button>
                          <button
                            type="button"
                            className="screen-progress-step"
                            data-testid="compare-cand-next"
                            aria-label="下一候选"
                            title="下一候选（D）"
                            onClick={() => void stepCompareCandidate?.(1)}
                          >
                            <ChevronRight size={12} />
                          </button>
                          <button
                            type="button"
                            className="screen-preview-toggle"
                            onClick={() => setComparePinned?.(candidateAsset.id)}
                            title="将候选设为左侧固定图"
                          >
                            <Pin size={11} />
                            固定
                          </button>
                          <button
                            type="button"
                            role="checkbox"
                            aria-checked={pickedSet.has(candidateAsset.id)}
                            className="screen-preview-toggle"
                            onClick={() => togglePick?.(candidateAsset.id)}
                            title="切换候选入选本轮草稿"
                          >
                            <Check size={11} />
                            {pickedSet.has(candidateAsset.id) ? "已入选" : "入选"}
                          </button>
                        </div>
                        <div className="screen-compare-slot-body">
                          <DetailPreview
                            asset={candidateAsset}
                            controlledView={compareSyncZoom ? syncView : null}
                            onViewChange={
                              compareSyncZoom ? handleSyncViewChange : undefined
                            }
                            onZoomChange={setPreviewZoomed}
                            compact
                          />
                        </div>
                      </>
                    ) : (
                      <div
                        className="screen-compare-empty"
                        data-testid="compare-empty-slot"
                      >
                        当前人物不足 2 张图片，暂无不重复候选图。
                      </div>
                    )}
                  </div>
                </div>
              ) : (
                <div className="screen-preview-empty">暂无可对比的图片</div>
              )
            ) : compareMode === "quad" ? (
              <div
                className="screen-compare-quad"
                data-testid="compare-quad-stage"
              >
                {quadSlotAssets.map((slotAsset, slotIdx) => (
                  <div
                    key={`quad-slot-${slotIdx}`}
                    className={`screen-compare-slot${slotIdx === 0 && slotAsset ? " is-pinned" : ""}`}
                    data-testid="compare-quad-slot"
                    data-slot-index={slotIdx}
                    data-asset-id={slotAsset?.id ?? ""}
                  >
                    {slotAsset ? (
                      <>
                        <div className="screen-compare-slot-head">
                          {slotIdx === 0 ? (
                            <span className="screen-pin-badge">
                              <Pin size={11} />
                              固定
                            </span>
                          ) : (
                            <span className="screen-cand-badge">
                              候选 #{slotIdx}
                            </span>
                          )}
                          <span
                            className="screen-compare-slot-name"
                            title={slotAsset.filename}
                          >
                            {slotAsset.filename}
                          </span>
                          {slotIdx > 0 && (
                            <>
                              <button
                                type="button"
                                className="screen-preview-toggle"
                                data-testid={`quad-pin-${slotIdx}`}
                                onClick={() => {
                                  setComparePinned?.(slotAsset.id);
                                  switchCompareMode("dual");
                                }}
                                title="固定此图进入双图对比"
                              >
                                <Pin size={11} />
                                固定
                              </button>
                              <button
                                type="button"
                                className="screen-preview-toggle"
                                data-testid={`quad-replace-${slotIdx}`}
                                onClick={() =>
                                  void replacePinnedWithCandidate?.(slotAsset.id)
                                }
                                title="用此候选替换固定图（仅改本轮草稿）"
                              >
                                替换
                              </button>
                            </>
                          )}
                          <button
                            type="button"
                            role="checkbox"
                            aria-checked={pickedSet.has(slotAsset.id)}
                            className="screen-preview-toggle"
                            onClick={() => togglePick?.(slotAsset.id)}
                            title="切换入选本轮草稿"
                          >
                            <Check size={11} />
                            {pickedSet.has(slotAsset.id) ? "已入选" : "入选"}
                          </button>
                        </div>
                        <div className="screen-compare-slot-body">
                          <DetailPreview
                            asset={slotAsset}
                            controlledView={compareSyncZoom ? syncView : null}
                            onViewChange={
                              compareSyncZoom ? handleSyncViewChange : undefined
                            }
                            onZoomChange={setPreviewZoomed}
                            compact
                          />
                        </div>
                      </>
                    ) : (
                      <div
                        className="screen-compare-empty"
                        data-testid="compare-quad-empty"
                      >
                        空位（无更多不重复图片）
                      </div>
                    )}
                  </div>
                ))}
              </div>
            ) : displayedAsset ? (
              <DetailPreview
                asset={displayedAsset}
                onDoubleClick={() => {
                  if (reviewAsset) setCurrent(reviewAsset.id);
                  toggleFullscreen(true);
                }}
                onZoomChange={setPreviewZoomed}
              />
            ) : (
              <div className="screen-preview-empty">
                {loading ? "正在加载预览…" : "暂无可预览的图片"}
              </div>
            )}
          </div>
          <div
            className="screen-progress-bar"
            data-testid="screening-progress-bar"
          >
            <button
              type="button"
              className="screen-progress-step"
              aria-label="上一张"
              title="上一张（←/↑）"
              disabled={total === 0 || (reviewSession ? reviewPos <= 0 : currentIndex <= 0)}
              onClick={() => {
                if (reviewSession) {
                  stepReview?.(-1);
                } else {
                  void step(-1);
                }
              }}
            >
              <ChevronLeft size={13} />
            </button>
            <input
              type="range"
              data-testid="screening-progress-slider"
              className="screen-progress-slider"
              aria-label="筛图位置定位进度条"
              min={1}
              max={Math.max(1, total)}
              step={1}
              disabled={total <= 1 || loading}
              value={total > 0 ? Math.max(1, (currentIndex >= 0 ? currentIndex : 0) + 1) : 1}
              onChange={(e) => {
                const nextPos = Number(e.target.value);
                if (Number.isFinite(nextPos) && nextPos >= 1) {
                  void handleProgressJump(nextPos - 1);
                }
              }}
            />
            <button
              type="button"
              className="screen-progress-step"
              aria-label="下一张"
              title="下一张（→/↓）"
              disabled={
                total === 0 ||
                (reviewSession
                  ? reviewPos >= pickedIds.length - 1
                  : currentIndex >= total - 1)
              }
              onClick={() => {
                if (reviewSession) {
                  stepReview?.(1);
                } else {
                  void step(1);
                }
              }}
            >
              <ChevronRight size={13} />
            </button>
            <span
              className="screen-progress-label"
              data-testid="screening-progress-label"
              title={
                assets.length < total
                  ? `已加载 ${fmtCount(assets.length)} / ${fmtCount(total)} 张，拖动可跨页定位，不会将跳过图片记为已看或已挑`
                  : "拖动定位当前位置，不会将跳过图片记为已看或已挑"
              }
            >
              {total > 0
                ? `${fmtCount(Math.max(1, (currentIndex >= 0 ? currentIndex : 0) + 1))} / ${fmtCount(total)}`
                : "0 / 0"}
            </span>
          </div>
        </section>

        {layout.rightOpen && (
          <>
            <div
              role="separator"
              tabIndex={0}
              data-testid="screening-right-splitter"
              aria-orientation="vertical"
              aria-label="调整右入选复看栏宽度"
              aria-valuemin={MIN_RIGHT_RAIL_WIDTH}
              aria-valuemax={MAX_RIGHT_RAIL_WIDTH}
              aria-valuenow={panes.right}
              title="拖动调整右栏宽度，双击或按 Home 复位"
              className="screen-splitter"
              onPointerDown={(e) => onSplitterPointerDown("right", e)}
              onPointerMove={onSplitterPointerMove}
              onPointerUp={endSplitterDrag}
              onPointerCancel={endSplitterDrag}
              onLostPointerCapture={endSplitterDrag}
              onDoubleClick={() =>
                updateLayout((prev) => ({
                  ...prev,
                  rightWidth: DEFAULT_RIGHT_RAIL_WIDTH,
                }))
              }
              onKeyDown={(e) => {
                if (e.key === "ArrowLeft" || e.key === "ArrowRight") {
                  e.preventDefault();
                  const delta = e.key === "ArrowLeft" ? 16 : -16;
                  updateLayout((prev) => ({
                    ...prev,
                    rightWidth: Math.min(
                      MAX_RIGHT_RAIL_WIDTH,
                      Math.max(MIN_RIGHT_RAIL_WIDTH, prev.rightWidth + delta),
                    ),
                  }));
                } else if (e.key === "Home") {
                  e.preventDefault();
                  updateLayout((prev) => ({
                    ...prev,
                    rightWidth: DEFAULT_RIGHT_RAIL_WIDTH,
                  }));
                }
              }}
            >
              <span className="screen-splitter-line" />
              <span className="screen-splitter-pill" />
            </div>
            <aside
              data-testid="screening-picked-rail"
              className="screen-picked-rail"
              style={{ width: panes.right }}
              aria-label="本轮入选复看栏"
            >
              <div className="screen-picked-head">
                <strong className="screen-picked-title">本轮入选</strong>
                <span
                  className="screen-picked-count"
                  data-testid="picked-rail-count"
                >
                  {fmtCount(pickedEntries.length)} 张
                </span>
                {reviewSession && (
                  <button
                    type="button"
                    className="screen-picked-back"
                    onClick={() => exitReview?.()}
                    title="返回原浏览位置（Esc）"
                  >
                    回原位
                  </button>
                )}
              </div>
              <div className="screen-picked-list">
                {pickedEntries.length === 0 ? (
                  <div
                    className="screen-picked-empty"
                    data-testid="screening-picked-empty"
                  >
                    <BookmarkCheck size={22} className="opacity-50" />
                    <p>本轮尚未入选图片</p>
                    <span>按空格或点左上角勾挑选好图，入选后可在此复看。</span>
                  </div>
                ) : (
                  pickedEntries.map(({ asset: pa, index: origIdx }, rank) => {
                    const isReviewing = reviewSession?.activeId === pa.id;
                    return (
                      <div
                        key={pa.id}
                        data-testid="picked-rail-item"
                        data-asset-id={pa.id}
                        className={`screen-picked-item${isReviewing ? " is-reviewing" : ""}`}
                      >
                        <button
                          type="button"
                          className="screen-picked-item-btn"
                          aria-pressed={isReviewing}
                          title={`复看 ${pa.filename}（原列表第 ${origIdx + 1} 张，按 Esc 回原位）`}
                          onClick={() => {
                            const scrollTop =
                              gridPaneRef.current?.scrollTop ??
                              lastGridScrollRef.current;
                            enterReview?.(pa.id, scrollTop);
                          }}
                        >
                          <span className="screen-picked-thumb">
                            {pa.content_hash ? (
                              <SafeImg
                                src={thumbUrl(pa.content_hash, 320)}
                                alt={pa.filename}
                                loading="lazy"
                                decoding="async"
                                draggable={false}
                              />
                            ) : (
                              <Users size={16} className="opacity-50" />
                            )}
                          </span>
                          <span className="screen-picked-meta">
                            <span className="screen-picked-name">
                              {pa.filename}
                            </span>
                            <span className="screen-picked-sub">
                              入选 #{rank + 1} · 原 #{origIdx + 1}
                            </span>
                          </span>
                        </button>
                        <button
                          type="button"
                          data-testid="picked-rail-remove"
                          className="screen-picked-remove"
                          aria-label={`从本轮入选移出 ${pa.filename}`}
                          title="移出本轮入选（Ctrl+Z 可撤销）"
                          onClick={(e) => {
                            e.stopPropagation();
                            removeFromReview?.(pa.id);
                          }}
                        >
                          <X size={13} />
                        </button>
                      </div>
                    );
                  })
                )}
              </div>
            </aside>
          </>
        )}
      </div>

      {outcome && (
        <div
          className={`screen-outcome is-${outcome.tone}`}
          role="status"
          data-testid="screening-outcome"
        >
          <div className="screen-outcome-row">
            <span>{outcome.message}</span>
            {outcome.kind === "trash" && outcome.opId && (
              <button
                type="button"
                className="screen-btn"
                disabled={!!busy}
                onClick={() => void undoTrash(outcome.opId as string)}
              >
                <RotateCcw size={12} />
                撤销移入
              </button>
            )}
            <button
              type="button"
              className="screen-btn"
              aria-label="关闭结果提示"
              onClick={dismissOutcome}
            >
              <X size={13} />
            </button>
          </div>
          {outcome.issues.length > 0 && (
            <ul className="screen-outcome-issues">
              {outcome.issues.slice(0, 8).map((it) => (
                <li key={it.id}>
                  {assets.find((a) => a.id === it.id)?.filename ?? `#${it.id}`}：
                  {it.reason}
                </li>
              ))}
              {outcome.issues.length > 8 && (
                <li>另有 {outcome.issues.length - 8} 项未列出</li>
              )}
            </ul>
          )}
        </div>
      )}

      <footer className="screen-footer">
        <span className="screen-footer-count" data-testid="screening-pick-count">
          已挑 {fmtCount(pickedIds.length)} 张
        </span>
        {busy && (
          <span className="text-[11px] text-[var(--text-muted)]">处理中…</span>
        )}
        <span className="screen-footer-hint">
          单击预览 · Ctrl 挑选 · Shift 连选（起点 #{anchorId ?? "—"}）· 空格入选
          {spaceAdvance ? "并前进" : "（停留）"} · Ctrl+Z 撤销挑选 · 右键回收单张
        </span>
        <div className="screen-footer-actions">
          <button
            type="button"
            className="screen-btn"
            data-testid="screening-undo-pick"
            disabled={pickHistory.length === 0 || !!busy}
            onClick={() => undoPick?.()}
            title={
              pickHistory.length > 0
                ? "撤销上一步挑选（Ctrl+Z）"
                : "本轮无可撤销的挑选（Ctrl+Z）"
            }
          >
            <RotateCcw size={12} />
            撤销
          </button>
          <button
            type="button"
            className="screen-btn"
            disabled={assets.length === 0 || !!busy}
            onClick={() => selectAllPicks?.()}
            title="全选当前已加载图片到本轮挑选（Ctrl+A）"
          >
            全选
          </button>
          <button
            type="button"
            className="screen-btn"
            disabled={assets.length === 0 || !!busy}
            onClick={() => invertPicks?.()}
            title="反选当前已加载图片的挑选状态"
          >
            反选
          </button>
          <button
            type="button"
            className="screen-btn"
            disabled={pickedIds.length === 0 || !!busy}
            onClick={() => clearPicks?.()}
            title="清空本轮挑选草稿"
          >
            清除多选
          </button>
          <button
            type="button"
            className="screen-btn screen-btn-primary"
            data-testid="screening-review-keep"
            disabled={pickedIds.length === 0 || !!busy || keepBlocked !== null}
            onClick={openKeepReview}
            title={
              keepBlocked ??
              (pickedIds.length === 0
                ? "请先勾选本轮好图再复核确认保留"
                : "复核本轮挑选并确认普通保留（不自动加爱心、不移动原图）")
            }
          >
            <BookmarkCheck size={13} />
            确认保留
          </button>
          <button
            type="button"
            className="screen-btn"
            disabled={pickedIds.length === 0 || !!busy}
            onClick={() => void favoritePicked?.()}
            title="收藏本轮已挑的好图（同步获得普通保留保护，不移动原图）"
          >
            <Heart size={13} />
            收藏
          </button>
          <button
            type="button"
            className="screen-btn"
            disabled={
              pickedIds.length === 0 || !!busy || assignBlocked !== null
            }
            onClick={() => openAssignFor(pickedIds)}
            title={assignBlocked ?? "将本轮已挑的图片指派到人物"}
          >
            <UserPlus size={13} />
            指派到…
          </button>
          <button
            type="button"
            className="screen-btn screen-btn-danger"
            disabled={
              selectedIds.length === 0 || !!busy || trashBlocked !== null
            }
            onClick={requestDeleteSelected}
            title={
              trashBlocked ??
              (selectedIds.length === 0
                ? "已挑好图受保护，不会随 Delete 回收；如需回收请右键图片"
                : "将已标记的文件目标移入回收站")
            }
          >
            <Trash2 size={13} />
            移入回收站
          </button>
        </div>
      </footer>

      {ctxMenu && ctxAsset && ctxDeleteScope && (
        <div
          className="screen-context"
          role="menu"
          aria-label="图片操作"
          ref={(el) => {
            if (!el) return;
            el.style.left = `${Math.max(4, Math.min(ctxMenu.x, innerWidth - el.offsetWidth - 4))}px`;
            el.style.top = `${Math.max(4, Math.min(ctxMenu.y, innerHeight - el.offsetHeight - 4))}px`;
          }}
          onContextMenu={(e) => e.preventDefault()}
          onClick={(e) => e.stopPropagation()}
        >
          <button
            type="button"
            role="menuitem"
            onClick={() => {
              setCtxMenu(null);
              setCurrent(ctxAsset.id);
              toggleFullscreen(true);
            }}
          >
            <Maximize2 size={13} />
            打开图片
          </button>
          <button
            type="button"
            role="menuitem"
            onClick={() => {
              setCtxMenu(null);
              togglePick?.(ctxAsset.id);
            }}
          >
            <Check size={13} />
            {pickedSet.has(ctxAsset.id) ? "移出本轮挑选" : "入选此图"}
          </button>
          {ctxAsset.kept === 1 && (
            <button
              type="button"
              role="menuitem"
              disabled={keepBlocked !== null || !!busy}
              title={keepBlocked ?? "仅取消普通保留标记，不删除或移动原图"}
              onClick={() => {
                setCtxMenu(null);
                void revokeKeep?.([ctxAsset.id]);
              }}
            >
              <Bookmark size={13} />
              取消普通保留
            </button>
          )}
          <button
            type="button"
            role="menuitem"
            disabled={assignBlocked !== null || !!busy}
            title={assignBlocked ?? undefined}
            onClick={() => {
              setCtxMenu(null);
              openAssignFor([ctxAsset.id]);
            }}
          >
            <UserPlus size={13} />
            移至其他人物…
          </button>
          <button
            type="button"
            role="menuitem"
            onClick={() => {
              setCtxMenu(null);
              void reveal(ctxAsset);
            }}
          >
            <FolderOpen size={13} />
            在资源管理器中显示
          </button>
          <hr />
          <button
            type="button"
            role="menuitem"
            className="is-danger"
            disabled={trashBlocked !== null || !!busy}
            title={trashBlocked ?? undefined}
            onClick={() => {
              setCtxMenu(null);
              requestDeleteFromContext(ctxAsset.id);
            }}
          >
            <Trash2 size={13} />
            移入回收站（
            {ctxDeleteScope.scope === "selected"
              ? `已选 ${fmtCount(ctxDeleteScope.ids.length)} 张`
              : "当前这 1 张"}
            ）
          </button>
        </div>
      )}

      {pendingDelete && (
        <ScreeningDeleteDialog
          ids={pendingDelete.ids}
          scope={pendingDelete.scope}
          assets={assets}
          busy={busy === "trash"}
          onCancel={cancelDelete}
          onConfirm={() => void confirmDelete()}
        />
      )}

      {assignModal && (
        <ScreeningAssignDialog
          count={assignModal.ids.length}
          characters={characters}
          current={character}
          target={assignModal.target}
          onTargetChange={(v) =>
            setAssignModal((prev) => (prev ? { ...prev, target: v } : null))
          }
          busy={busy === "assign"}
          onCancel={() => {
            if (busy !== "assign") setAssignModal(null);
          }}
          onConfirm={handleAssign}
        />
      )}

      {keepReviewOpen && (
        <ScreeningKeepReviewDialog
          ids={pickedIds}
          assets={assets}
          busy={busy === "keep"}
          error={keepReviewError}
          rejected={keepReviewRejected}
          onRemoveId={(id) => {
            togglePick?.(id);
            setKeepReviewRejected((prev) => prev.filter((r) => r.asset_id !== id));
          }}
          onRemoveRejected={() => {
            const badIds = keepReviewRejected.map((r) => r.asset_id);
            for (const id of badIds) {
              if (pickedSet.has(id)) togglePick?.(id);
            }
            setKeepReviewRejected([]);
            setKeepReviewError(null);
          }}
          onCancel={() => {
            if (busy !== "keep") setKeepReviewOpen(false);
          }}
          onConfirm={() => void handleConfirmKeep()}
        />
      )}

      {pendingGuard && (
        <ScreeningDraftGuardDialog
          character={character}
          pickedCount={pickedIds.length}
          actionLabel={pendingGuard.label}
          saving={savingDraftBeforeNav}
          onStay={() => setPendingGuard(null)}
          onSaveAndContinue={() => {
            if (savingDraftBeforeNav) return;
            const action = pendingGuard.run;
            setSavingDraftBeforeNav(true);
            void Promise.resolve(saveDraft?.(lastGridScrollRef.current))
              .then((ok) => {
                setSavingDraftBeforeNav(false);
                if (ok !== false) {
                  setPendingGuard(null);
                  action();
                } else {
                  setPendingGuard(null);
                }
              })
              .catch(() => {
                setSavingDraftBeforeNav(false);
                setPendingGuard(null);
              });
          }}
          onDiscardAndContinue={() => {
            if (savingDraftBeforeNav) return;
            const action = pendingGuard.run;
            setPendingGuard(null);
            clearPicks?.();
            void Promise.resolve(clearSavedDraft?.()).finally(() => {
              action();
            });
          }}
        />
      )}

      {fullscreen && current && (
        <div
          role="dialog"
          aria-modal="true"
          aria-label={`全屏查看：${current.filename}`}
          data-screening-fullscreen="true"
          className="screen-fullscreen"
        >
          <div className="screen-fullscreen-head">
            <div className="screen-fullscreen-title">
              {current.filename}
              <span>
                {currentIndex + 1} / {fmtCount(total)}
                {pickedIds.length > 0
                  ? ` · 已挑 ${fmtCount(pickedIds.length)} 张`
                  : ""}
              </span>
            </div>
            <button
              type="button"
              role="checkbox"
              aria-checked={pickedSet.has(current.id)}
              className="screen-fs-btn"
              onClick={() => void toggleCurrentPick?.()}
              title="切换当前图入选（空格）"
            >
              <Check size={14} />
              {pickedSet.has(current.id) ? "已入选" : "入选当前"}
            </button>
            <button
              type="button"
              className="screen-fs-btn"
              onClick={() => void step(-1)}
              disabled={currentIndex <= 0}
              title="上一张（←/↑）"
            >
              <ChevronLeft size={16} />
              上一张
            </button>
            <button
              type="button"
              className="screen-fs-btn"
              onClick={() => void step(1)}
              disabled={
                currentIndex >= assets.length - 1 && assets.length >= total
              }
              title="下一张（→/↓）"
            >
              <ChevronRight size={16} />
              下一张
            </button>
            <button
              type="button"
              className="screen-fs-btn"
              onClick={() => toggleFullscreen(false)}
              title="退出全屏（Esc）"
            >
              <X size={16} />
              退出
            </button>
          </div>
          <div className="screen-fullscreen-stage">
            <DetailPreview asset={current} />
          </div>
          <div className="screen-fullscreen-foot">
            Esc 退出全屏 · ←/→ 或 ↑/↓ 翻图 · 空格勾选
            {spaceAdvance ? "并前进" : "（停留当前图）"} · 退出后保留勾选
          </div>
        </div>
      )}
    </div>
  );
}
