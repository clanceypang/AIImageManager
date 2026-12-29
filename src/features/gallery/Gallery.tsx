import {
  memo,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
} from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import {
  Bookmark,
  FolderHeart,
  FolderOpen,
  Image as ImageIcon,
  LayoutGrid,
  Maximize2,
  MoreHorizontal,
  PanelRight,
  Pencil,
  RefreshCw,
  Rows3,
  Search,
  Sparkles,
  Check,
  Trash2,
  X,
  Users,
  Star,
  Heart,
  Plus,
} from "lucide-react";
import { open } from "@tauri-apps/plugin-dialog";
import {
  thumbUrl,
  revealInExplorer,
  type AssetDto,
  type CollectionDto,
  type CollectionRules,
} from "@/lib/ipc";
import { displayName, fmtCount, formatSize } from "@/lib/format";
import SafeImg from "@/components/SafeImg";
import CharacterPicker from "@/components/CharacterPicker";
import { requestConfirm } from "@/components/ConfirmDialog";
import AssetContextMenu, {
  type ContextMenuEntry,
} from "@/components/AssetContextMenu";
import TrashConfirmDialog, {
  type TrashConfirmItem,
} from "@/components/TrashConfirmDialog";
import TaskBlockedBanner from "@/components/TaskBlockedBanner";
import { deleteTargets } from "@/features/characters/screeningLogic";
import { useGalleryStore } from "./galleryStore";
import {
  clampGalleryDensity,
  computeJustifiedRows,
  computeUniformGridMetrics,
  GALLERY_DENSITY_MAX,
  GALLERY_DENSITY_MIN,
  GALLERY_DENSITY_STEP,
  readGalleryPrefs,
  stepGalleryDensity,
  writeGalleryPrefs,
  type GalleryLayoutMode,
  type GalleryLayoutPrefs,
} from "./justifiedLayout";
import Lightbox from "@/features/lightbox/Lightbox";
import Inspector from "@/features/inspector/Inspector";
import FavoritesHall from "@/features/favorites/FavoritesHall";
import { useFavoritesHallStore } from "@/features/favorites/favoritesHallStore";
import { useTaskGate, blockedReason } from "@/lib/taskGate";
import "./gallery-v3.css";

const useIsomorphicLayoutEffect =
  typeof window !== "undefined" ? useLayoutEffect : useEffect;

const maxInspWidth = () =>
  Math.max(
    280,
    (typeof window === "undefined" ? 1440 : window.innerWidth) - 650,
  );
const clampInspWidth = (width: number) =>
  Math.min(maxInspWidth(), Math.max(280, width));

export default function Gallery() {
  const active = useTaskGate((s) => s.active);
  const scanBlocked = blockedReason("scan_library", active);
  const assignBlocked = blockedReason("ops_assign", active);
  const trashBlocked = blockedReason("trash_assets", active);
  const keepBlocked = blockedReason("keeps_revoke", active);
  const {
    assets,
    folders,
    chars,
    tags,
    total,
    loading,
    loadingMore,
    error,
    selectedIds,
    toast,
    loaded,
    load,
    loadMore,
    scan,
    selectFolder,
    selectTag,
    toggleFavoritesOnly,
    favoritesOnly,
    toggleKeptOnly,
    keptOnly,
    keptCount,
    revokeKeep,
    reloadTags,
    toggleSelect,
    selectAll,
    invertSelection,
    clearSelection,
    clearFilters,
    assign,
    undoLast,
    trashOne,
    trashIds,
    batchRate,
    batchFavorite,
    dismissToast,
    setRating,
    toggleFavorite,
    collections,
    activeCollection,
    createCollection,
    createManualCollection,
    renameManualCollection,
    deleteCollection,
    addAssetsToManualCollection,
    removeAssetsFromManualCollection,
    applyCollection,
    selectedFolder,
    selectedTag,
    search,
  } = useGalleryStore();

  const [lightboxId, setLightboxId] = useState<number | null>(null);
  const favoritesHallOpen = useFavoritesHallStore((s) => s.open);
  const openFavoritesHall = useFavoritesHallStore((s) => s.openHall);
  const [assignIds, setAssignIds] = useState<number[] | null>(null);
  const assignOpen = assignIds !== null;
  const [collectionOpen, setCollectionOpen] = useState(false);
  const [manualColDialog, setManualColDialog] = useState<
    | { mode: "create" }
    | { mode: "rename"; id: number; initialName: string }
    | null
  >(null);
  const [deleteColTarget, setDeleteColTarget] = useState<CollectionDto | null>(
    null,
  );
  const [manualAssignIds, setManualAssignIds] = useState<number[] | null>(null);
  const [inspectorOpen, setInspectorOpen] = useState(
    () => selectedIds.length > 0,
  );
  const [previewId, setPreviewId] = useState<number | null>(
    () => selectedIds[selectedIds.length - 1] ?? null,
  );
  const [ctxMenu, setCtxMenu] = useState<{
    assetId: number;
    x: number;
    y: number;
  } | null>(null);
  const [pendingTrash, setPendingTrash] = useState<{
    items: TrashConfirmItem[];
    scope: "selected" | "single";
  } | null>(null);
  const [revealRequest, setRevealRequest] = useState({ index: -1, n: 0 });
  const [layoutPrefs, setLayoutPrefs] = useState<GalleryLayoutPrefs>(() =>
    readGalleryPrefs(),
  );
  const captureAnchorRef = useRef<(() => void) | null>(null);
  const updateLayoutPrefs = useCallback(
    (updater: (prev: GalleryLayoutPrefs) => GalleryLayoutPrefs) => {
      captureAnchorRef.current?.();
      setLayoutPrefs((prev) => {
        const next = updater(prev);
        if (
          next.density === prev.density &&
          next.layoutMode === prev.layoutMode
        ) {
          return prev;
        }
        writeGalleryPrefs(next);
        return next;
      });
    },
    [],
  );
  const setDensity = useCallback(
    (nextDensity: number) => {
      const clamped = clampGalleryDensity(nextDensity);
      updateLayoutPrefs((prev) => ({ ...prev, density: clamped }));
    },
    [updateLayoutPrefs],
  );
  const setLayoutMode = useCallback(
    (nextMode: GalleryLayoutMode) => {
      updateLayoutPrefs((prev) => ({ ...prev, layoutMode: nextMode }));
    },
    [updateLayoutPrefs],
  );
  const stepDensityByWheel = useCallback(
    (deltaY: number) => {
      updateLayoutPrefs((prev) => ({
        ...prev,
        density: stepGalleryDensity(prev.density, deltaY),
      }));
    },
    [updateLayoutPrefs],
  );
  const [barMoreOpen, setBarMoreOpen] = useState(false);
  const [barNarrow, setBarNarrow] = useState(false);
  const barRef = useRef<HTMLDivElement | null>(null);
  const hoverTimer = useRef<number | null>(null);
  const inspectorOpenRef = useRef(inspectorOpen);
  inspectorOpenRef.current = inspectorOpen;
  const prefetchFor = useRef(-1);
  useEffect(() => {
    if (selectedIds.length > 0 && previewId === null) {
      setPreviewId(selectedIds[selectedIds.length - 1]);
    }
  }, [selectedIds, previewId]);
  useEffect(
    () => () => window.clearTimeout(hoverTimer.current ?? undefined),
    [],
  );
  useEffect(() => {
    const el = barRef.current;
    if (!el || typeof ResizeObserver === "undefined") return;
    const update = () => setBarNarrow(el.clientWidth < 760);
    update();
    const ro = new ResizeObserver(update);
    ro.observe(el);
    return () => ro.disconnect();
  }, [assets.length]);
  useEffect(() => {
    if (!barMoreOpen) return;
    const onDown = (e: MouseEvent) => {
      const target = e.target as HTMLElement | null;
      if (target?.closest?.('[data-gallery-bar-more="true"]')) return;
      setBarMoreOpen(false);
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setBarMoreOpen(false);
    };
    window.addEventListener("mousedown", onDown);
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("mousedown", onDown);
      window.removeEventListener("keydown", onKey);
    };
  }, [barMoreOpen]);
  const [inspWidth, setInspWidth] = useState(() => {
    const viewport = typeof window === "undefined" ? 1440 : window.innerWidth;
    let saved = 0;
    try {
      saved = Number(window.localStorage.getItem("gallery:inspector-width"));
    } catch {
      /* SSR or disabled storage */
    }
    return Math.min(
      maxInspWidth(),
      Math.max(280, saved > 0 ? saved : viewport * 0.36),
    );
  });
  const inspDrag = useRef<{ startX: number; startW: number } | null>(null);
  useEffect(() => {
    const onResize = () => setInspWidth((width) => clampInspWidth(width));
    window.addEventListener("resize", onResize);
    return () => window.removeEventListener("resize", onResize);
  }, []);
  useEffect(() => {
    try {
      window.localStorage.setItem("gallery:inspector-width", String(inspWidth));
    } catch {
      /* Storage is optional. */
    }
  }, [inspWidth]);

  useEffect(() => {
    void load();
  }, [load]);

  const pickRoot = async () => {

    try {
      const dir = await open({ directory: true, title: "选择图库根目录" });
      if (dir) await scan(dir as string);
    } catch (e) {
      useGalleryStore.setState({ error: String(e) });
    }
  };

  // Stable callbacks so memoized cards skip re-rendering when only the
  // selection changes.
  const onCardClick = useCallback(
    (id: number, e: React.MouseEvent) => {
      window.clearTimeout(hoverTimer.current ?? undefined);
      hoverTimer.current = null;
      setPreviewId(id);
      if (e.ctrlKey || e.metaKey || e.shiftKey) {
        toggleSelect(id, { ctrl: e.ctrlKey || e.metaKey, shift: e.shiftKey });
        return;
      }
      setInspectorOpen(true);
      useGalleryStore.setState({ selectedIds: [id], anchor: id });
    },
    [toggleSelect],
  );
  const onCardToggleCheck = useCallback(
    (id: number) => {
      window.clearTimeout(hoverTimer.current ?? undefined);
      hoverTimer.current = null;
      setPreviewId(id);
      toggleSelect(id, { ctrl: true, shift: false });
    },
    [toggleSelect],
  );
  const onCardHover = useCallback((id: number) => {
    if (!inspectorOpenRef.current) return;
    window.clearTimeout(hoverTimer.current ?? undefined);
    hoverTimer.current = window.setTimeout(() => {
      hoverTimer.current = null;
      setPreviewId(id);
    }, 40);
  }, []);
  const onCardContextMenu = useCallback(
    (id: number, e: React.MouseEvent) => {
      e.preventDefault();
      e.stopPropagation();
      setPreviewId(id);
      setCtxMenu({ assetId: id, x: e.clientX, y: e.clientY });
    },
    [],
  );
  const onOpen = useCallback((id: number) => setLightboxId(id), []);
  const prefetchMore = useCallback(() => {
    if (prefetchFor.current === assets.length) return;
    prefetchFor.current = assets.length;
    void loadMore().catch((err) =>
      useGalleryStore.setState({ error: String(err) }),
    );
  }, [assets.length, loadMore]);
  const onReachEnd = useCallback(() => {
    void loadMore();
  }, [loadMore]);

  const lightboxIndex =
    lightboxId === null ? -1 : assets.findIndex((a) => a.id === lightboxId);
  const lightboxAsset = lightboxIndex >= 0 ? assets[lightboxIndex] : null;
  const goLightbox = (delta: number) => {
    if (lightboxIndex < 0) return;
    const next = lightboxIndex + delta;
    if (next >= 0 && next < assets.length) setLightboxId(assets[next].id);
  };
  const selectedCount = selectedIds.length;
  const selectedBytes = useMemo(() => {
    const sel = new Set(selectedIds);
    return assets.reduce((n, a) => (sel.has(a.id) ? n + a.size : n), 0);
  }, [assets, selectedIds]);
  const focused =
    selectedCount === 1
      ? (assets.find((a) => a.id === selectedIds[0]) ?? null)
      : null;
  const previewAsset = useMemo(() => {
    if (previewId !== null) {
      const hit = assets.find((a) => a.id === previewId);
      if (hit) return hit;
    }
    if (selectedIds.length > 0) {
      const last = selectedIds[selectedIds.length - 1];
      const hit = assets.find((a) => a.id === last);
      if (hit) return hit;
    }
    return assets[0] ?? null;
  }, [assets, previewId, selectedIds]);
  const focusedIndex = focused
    ? assets.findIndex((a) => a.id === focused.id)
    : -1;
  const prefetchIndex = lightboxId !== null ? lightboxIndex : focusedIndex;
  useEffect(() => {
    if (prefetchIndex >= 0 && assets.length - prefetchIndex <= 8)
      prefetchMore();
    else prefetchFor.current = -1;
  }, [assets.length, prefetchIndex, prefetchMore]);
  const visibleTags = tags.filter((t) => t.name && t.name.trim());
  const manualCollections = useMemo(
    () => (collections ?? []).filter((c) => c.kind === "manual"),
    [collections],
  );
  const smartCollections = useMemo(
    () => (collections ?? []).filter((c) => c.kind !== "manual"),
    [collections],
  );
  const activeManualCollection = useMemo(
    () =>
      activeCollection !== null
        ? (manualCollections.find((c) => c.id === activeCollection) ?? null)
        : null,
    [activeCollection, manualCollections],
  );

  const requestTrashByIds = useCallback(
    (ids: number[], scope: "selected" | "single") => {
      if (ids.length === 0 || trashBlocked !== null) return;
      const byId = new Map(assets.map((a) => [a.id, a]));
      const items: TrashConfirmItem[] = ids.map((id) => {
        const found = byId.get(id);
        return {
          id,
          filename: found?.filename ?? `#${id}`,
          content_hash: found?.content_hash ?? null,
        };
      });
      setPendingTrash({ items, scope });
    },
    [assets, trashBlocked],
  );

  // Warm the 1280 px preview for the active preview asset shortly after
  // settling, so double-click / "查看大图" opens without waiting for it.
  const previewHash = previewAsset?.content_hash ?? null;
  useEffect(() => {
    if (!previewHash) return;
    const t = window.setTimeout(() => {
      const img = new Image();
      img.decoding = "async";
      img.src = thumbUrl(previewHash, 1280);
    }, 120);
    return () => window.clearTimeout(t);
  }, [previewHash]);

  const hasFilters =
    selectedFolder !== null ||
    selectedTag !== null ||
    search.trim() !== "" ||
    favoritesOnly ||
    keptOnly ||
    activeCollection !== null;
  // `total` is the filtered count; 0 with no filters means the library itself
  // is empty (onboarding). 0 with filters means nothing matched.
  const libraryEmpty = !hasFilters && total === 0 && assets.length === 0;
  const libraryTotal = folders.reduce((sum, f) => sum + f.count, 0);
  const queryKey = `${selectedFolder ?? ""}|${selectedTag ?? ""}|${search}|${favoritesOnly}|${keptOnly}|${activeCollection ?? ""}`;

  // If the asset shown in the Lightbox disappears (favorited-only filter
  // refresh, rescan, trash...), clear the stale id so shortcuts keep working.
  useEffect(() => {
    if (lightboxId !== null && lightboxIndex < 0) setLightboxId(null);
  }, [lightboxId, lightboxIndex]);

  // Keyboard shortcuts (documented in docs/04 §6 and history panel).
  // Disabled while typing, while a dialog/Lightbox owns the keyboard, or
  // while focus is on another interactive control (so Enter/Space/Delete
  // activate that control instead of the selected image). The focused
  // asset card itself is the exception for Enter/Space (open Lightbox).
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.defaultPrevented || e.isComposing) return;
      const el = e.target as HTMLElement | null;
      const tag = el?.tagName;
      if (
        tag === "INPUT" ||
        tag === "TEXTAREA" ||
        tag === "SELECT" ||
        el?.isContentEditable
      )
        return;
      if (
        lightboxId !== null ||
        favoritesHallOpen ||
        assignOpen ||
        collectionOpen ||
        manualColDialog !== null ||
        deleteColTarget !== null ||
        manualAssignIds !== null ||
        pendingTrash
      )
        return;
      if (e.key === "Escape") {
        if (ctxMenu) {
          setCtxMenu(null);
          return;
        }
        clearSelection();
        return;
      }
      const mod = e.ctrlKey || e.metaKey;
      if (mod && !e.shiftKey && e.key.toLowerCase() === "a") {
        e.preventDefault();
        useGalleryStore.setState({
          selectedIds: assets.map((a) => a.id),
          anchor: assets[0]?.id ?? null,
        });
        return;
      }
      if (mod && !e.shiftKey && e.key.toLowerCase() === "d") {
        e.preventDefault();
        clearSelection();
        return;
      }
      if (mod || e.altKey) return;
      const interactive = el?.closest?.(
        "button, a, [role='button'], [role='tab'], [role='menuitem']",
      );
      const onCard = !!el?.closest?.("[data-asset-card]");
      const onCardKey =
        onCard &&
        (e.key === "Enter" ||
          e.key === " " ||
          e.key.toLowerCase() === "f" ||
          e.key.startsWith("Arrow"));
      if (interactive && !onCardKey) return;
      if (e.key === "Delete" || e.key === "Backspace") {
        if (selectedIds.length === 0) return;
        e.preventDefault();
        requestTrashByIds(selectedIds, "selected");
        return;
      }
      if (!focused) return;
      if (/^[1-5]$/.test(e.key)) {
        e.preventDefault();
        const n = Number(e.key);
        void setRating(focused.id, focused.rating === n ? 0 : n);
      } else if (e.key.toLowerCase() === "f") {
        e.preventDefault();
        void toggleFavorite(focused.id);
      } else if (e.key.startsWith("Arrow")) {
        e.preventDefault();
        const i = assets.findIndex((a) => a.id === focused.id);
        const nextIdx =
          i + (e.key === "ArrowLeft" || e.key === "ArrowUp" ? -1 : 1);
        const next = assets[nextIdx];
        if (next) {
          useGalleryStore.setState({ selectedIds: [next.id], anchor: next.id });
          setPreviewId(next.id);
          setRevealRequest((r) => ({ index: nextIdx, n: r.n + 1 }));
        }
      } else if (e.key === "Enter" || e.key === " ") {
        e.preventDefault();
        setLightboxId(focused.id);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [
    assets,
    focused,
    selectedIds,
    lightboxId,
    favoritesHallOpen,
    assignOpen,
    collectionOpen,
    manualColDialog,
    deleteColTarget,
    manualAssignIds,
    pendingTrash,
    ctxMenu,
    clearSelection,
    requestTrashByIds,
    setRating,
    toggleFavorite,
  ]);

  return (
    <div data-v3-gallery="true" className="relative flex h-full">
      {/* Folder rail */}
      <aside className="flex w-[232px] shrink-0 flex-col border-r border-[var(--border)] bg-[var(--bg-panel)]">
        <div className="p-2 text-xs font-medium uppercase tracking-wide text-[var(--text-faint)]">
          人物
        </div>
        <div className="flex-1 overflow-auto p-1">
          <FolderButton
            active={
              selectedFolder === null &&
              activeCollection === null &&
              !favoritesOnly &&
              !keptOnly &&
              selectedTag === null
            }
            label="全部图片"
            count={libraryTotal}
            onClick={() => void selectFolder(null)}
          />
          <button
            type="button"
            data-testid="gallery-kept-filter"
            aria-pressed={keptOnly}
            onClick={() => void toggleKeptOnly?.()}
            className={`flex w-full items-center gap-1.5 rounded-md px-2.5 py-1.5 text-left text-sm transition-colors ${
              keptOnly
                ? "bg-[var(--accent-soft)] text-[var(--accent)]"
                : "text-[var(--text-muted)] hover:bg-[var(--bg-hover)] hover:text-[var(--text)]"
            }`}
          >
            <Bookmark size={14} className={keptOnly ? "fill-current" : ""} />
            已保留
            <span className="ml-auto text-xs tabular-nums">
              {fmtCount(keptOnly ? total : (keptCount ?? 0))}
            </span>
          </button>
          <button
            type="button"
            data-testid="gallery-favorites-filter"
            aria-pressed={favoritesOnly}
            onClick={() => void toggleFavoritesOnly()}
            className={`flex w-full items-center gap-1.5 rounded-md px-2.5 py-1.5 text-left text-sm transition-colors ${
              favoritesOnly
                ? "bg-[var(--accent-soft)] text-[var(--accent)]"
                : "text-[var(--text-muted)] hover:bg-[var(--bg-hover)] hover:text-[var(--text)]"
            }`}
          >
            <Heart size={14} className={favoritesOnly ? "fill-current" : ""} />
            我的收藏
            {favoritesOnly && (
              <span className="ml-auto text-xs tabular-nums">
                {fmtCount(total)}
              </span>
            )}
          </button>
          {folders.map((f) => (
            <FolderButton
              key={f.name}
              active={selectedFolder === f.name}
              label={f.name}
              count={f.count}
              onClick={() => void selectFolder(f.name)}
            />
          ))}
          {visibleTags.length > 0 && (
            <>
              <div className="mt-4 px-2 pb-1 text-xs font-medium uppercase tracking-wide text-[var(--text-faint)]">
                标签
              </div>
              {visibleTags.map((t) => (
                <button
                  key={t.name}
                  onClick={() =>
                    void selectTag(selectedTag === t.name ? null : t.name)
                  }
                  title={`#${t.name}`}
                  className={`flex w-full items-center justify-between gap-2 rounded-md px-2.5 py-1.5 text-left text-sm transition-colors ${
                    selectedTag === t.name
                      ? "bg-[var(--accent-soft)] text-[var(--accent)]"
                      : "text-[var(--text-muted)] hover:bg-[var(--bg-hover)] hover:text-[var(--text)]"
                  }`}
                >
                  <span className="min-w-0 truncate">#{t.name}</span>
                  <span className="shrink-0 text-xs text-[var(--text-faint)]">
                    {fmtCount(t.count)}
                  </span>
                </button>
              ))}
            </>
          )}
          <div
            data-testid="gallery-manual-collections-section"
            className="mt-4"
          >
            <div className="flex items-center justify-between px-2 pb-1">
              <span className="text-xs font-medium uppercase tracking-wide text-[var(--text-faint)]">
                手动收藏集
              </span>
              <button
                type="button"
                data-testid="gallery-create-manual-col-btn"
                onClick={() => {
                  useGalleryStore.setState({ error: null });
                  setManualColDialog({ mode: "create" });
                }}
                className="text-[var(--text-faint)] hover:text-[var(--accent)]"
                title="新建手动收藏集"
              >
                <Plus size={13} />
              </button>
            </div>
            {manualCollections.length === 0 ? (
              <p className="px-2.5 py-1 text-[11px] text-[var(--text-faint)]">
                暂无手动收藏集
              </p>
            ) : (
              manualCollections.map((c) => (
                <div
                  key={c.id}
                  data-testid="gallery-manual-col-item"
                  data-collection-id={c.id}
                  className="group flex items-center"
                >
                  <button
                    type="button"
                    onClick={() => void applyCollection(c.id)}
                    title={`手动收藏集「${c.name}」（总归属 ${c.count} 张 / 带爱心 ${c.favorite_count ?? 0} 张）`}
                    className={`flex min-w-0 flex-1 items-center justify-between gap-2 rounded-md px-2.5 py-1.5 text-left text-sm transition-colors ${
                      activeCollection === c.id
                        ? "bg-[var(--accent-soft)] text-[var(--accent)]"
                        : "text-[var(--text-muted)] hover:bg-[var(--bg-hover)] hover:text-[var(--text)]"
                    }`}
                  >
                    <span className="flex min-w-0 items-center gap-1.5">
                      <FolderHeart size={13} className="shrink-0 opacity-80" />
                      <span className="min-w-0 truncate">{c.name}</span>
                    </span>
                    <span className="shrink-0 text-xs tabular-nums text-[var(--text-faint)]">
                      {fmtCount(c.count)}
                    </span>
                  </button>
                  <button
                    type="button"
                    data-testid="gallery-rename-manual-col-btn"
                    onClick={() => {
                      useGalleryStore.setState({ error: null });
                      setManualColDialog({
                        mode: "rename",
                        id: c.id,
                        initialName: c.name,
                      });
                    }}
                    className="px-1 text-[var(--text-faint)] opacity-0 hover:text-[var(--accent)] focus-visible:opacity-100 group-hover:opacity-100"
                    title={`重命名手动收藏集「${c.name}」`}
                  >
                    <Pencil size={11} />
                  </button>
                  <button
                    type="button"
                    data-testid="gallery-delete-manual-col-btn"
                    onClick={() => setDeleteColTarget(c)}
                    className="px-1 text-[var(--text-faint)] opacity-0 hover:text-[var(--danger)] focus-visible:opacity-100 group-hover:opacity-100"
                    title={`删除手动收藏集「${c.name}」（不删原图）`}
                  >
                    <X size={12} />
                  </button>
                </div>
              ))
            )}
          </div>
          <div
            data-testid="gallery-smart-collections-section"
            className="mt-4"
          >
            <div className="flex items-center justify-between px-2 pb-1">
              <span className="text-xs font-medium uppercase tracking-wide text-[var(--text-faint)]">
                智能集合
              </span>
              <button
                type="button"
                data-testid="gallery-create-smart-col-btn"
                onClick={() => {
                  useGalleryStore.setState({ error: null });
                  setCollectionOpen(true);
                }}
                className="text-[var(--text-faint)] hover:text-[var(--accent)]"
                title="新建智能集合"
              >
                <Plus size={13} />
              </button>
            </div>
            {smartCollections.map((c) => (
              <div
                key={c.id}
                data-testid="gallery-smart-col-item"
                data-collection-id={c.id}
                className="group flex items-center"
              >
                <button
                  type="button"
                  onClick={() => void applyCollection(c.id)}
                  title={c.name}
                  className={`flex min-w-0 flex-1 items-center justify-between gap-2 rounded-md px-2.5 py-1.5 text-left text-sm transition-colors ${
                    activeCollection === c.id
                      ? "bg-[var(--accent-soft)] text-[var(--accent)]"
                      : "text-[var(--text-muted)] hover:bg-[var(--bg-hover)] hover:text-[var(--text)]"
                  }`}
                >
                  <span className="min-w-0 truncate">{c.name}</span>
                  <span className="shrink-0 text-xs tabular-nums text-[var(--text-faint)]">
                    {fmtCount(c.count)}
                  </span>
                </button>
                <button
                  type="button"
                  onClick={() => void deleteCollection(c.id)}
                  className="px-1 text-[var(--text-faint)] opacity-0 hover:text-[var(--danger)] focus-visible:opacity-100 group-hover:opacity-100"
                  title="删除智能集合"
                >
                  <X size={12} />
                </button>
              </div>
            ))}
          </div>
          {folders.length === 0 && !loaded && (
            <p className="px-2 py-4 text-xs text-[var(--text-faint)]">
              尚未扫描图库。
            </p>
          )}
        </div>
      </aside>

      {/* Main */}
      <div className="flex min-w-0 flex-1 flex-col">
        <div
          data-testid="gallery-toolbar"
          className="flex h-11 shrink-0 flex-nowrap items-center gap-1.5 border-b border-[var(--border)] bg-[var(--bg-panel)] px-3"
        >
          {<button
            onClick={pickRoot}
            disabled={scanBlocked !== null}
            title={scanBlocked ?? undefined}
            className="v3-accent-btn flex shrink-0 items-center gap-1 whitespace-nowrap rounded-md bg-[var(--accent-solid)] px-2.5 py-1 text-xs font-medium text-[color:var(--accent-fg,#fff)] hover:bg-[var(--accent-solid-hover)] disabled:cursor-not-allowed disabled:opacity-50"
          >
            <FolderOpen size={14} />
            选择图库目录
          </button>}
          <button
            onClick={() => void load()}
            disabled={loading}
            className="flex shrink-0 items-center gap-1 whitespace-nowrap rounded-md border border-[var(--border)] px-2 py-1 text-xs text-[var(--text-muted)] hover:bg-[var(--bg-hover)] disabled:opacity-50"
          >
            <RefreshCw size={13} className={loading ? "animate-spin" : ""} />
            刷新
          </button>
          {(favoritesOnly || activeManualCollection !== null) && (
            <button
              type="button"
              data-testid="gallery-enter-favorites-hall"
              onClick={() =>
                void openFavoritesHall(
                  focused?.id ?? null,
                  activeManualCollection?.id ?? null,
                )
              }
              title="进入精品收藏馆沉浸欣赏与自动放映"
              className="v3-accent-btn flex shrink-0 items-center gap-1 whitespace-nowrap rounded-md bg-[var(--accent-solid)] px-2.5 py-1 text-xs font-medium text-[color:var(--accent-fg,#fff)] hover:bg-[var(--accent-solid-hover)]"
            >
              <Sparkles size={13} />
              收藏馆
            </button>
          )}
          {assets.length > 0 && (
            <>
              <div
                role="group"
                aria-label="图库布局模式"
                data-testid="gallery-layout-toggle"
                className="flex shrink-0 items-center rounded-md border border-[var(--border)] bg-[var(--bg-app)] p-0.5"
              >
                <button
                  type="button"
                  data-testid="gallery-layout-grid"
                  aria-pressed={layoutPrefs.layoutMode === "grid"}
                  onClick={() => setLayoutMode("grid")}
                  title="整齐网格布局（统一正方形缩略图）"
                  className={`flex items-center gap-1 whitespace-nowrap rounded px-1.5 py-0.5 text-xs transition-colors ${
                    layoutPrefs.layoutMode === "grid"
                      ? "bg-[var(--accent-soft)] font-semibold text-[var(--accent)]"
                      : "text-[var(--text-muted)] hover:text-[var(--text)]"
                  }`}
                >
                  <LayoutGrid size={12} />
                  整齐
                </button>
                <button
                  type="button"
                  data-testid="gallery-layout-justified"
                  aria-pressed={layoutPrefs.layoutMode === "justified"}
                  onClick={() => setLayoutMode("justified")}
                  title="原比例布局（等高无裁切展示横竖图全貌）"
                  className={`flex items-center gap-1 whitespace-nowrap rounded px-1.5 py-0.5 text-xs transition-colors ${
                    layoutPrefs.layoutMode === "justified"
                      ? "bg-[var(--accent-soft)] font-semibold text-[var(--accent)]"
                      : "text-[var(--text-muted)] hover:text-[var(--text)]"
                  }`}
                >
                  <Rows3 size={12} />
                  原比例
                </button>
              </div>
              <div
                data-testid="gallery-density-control"
                className="flex shrink-0 items-center gap-1.5 whitespace-nowrap"
                title="拖动调节缩略图密度（120–340px，也可在图库内 Ctrl+滚轮缩放）"
              >
                <input
                  type="range"
                  data-testid="gallery-density-slider"
                  aria-label="缩略图密度"
                  min={GALLERY_DENSITY_MIN}
                  max={GALLERY_DENSITY_MAX}
                  step={GALLERY_DENSITY_STEP}
                  value={layoutPrefs.density}
                  onChange={(e) => setDensity(Number(e.target.value))}
                  className="v3-density-slider h-4 w-20 cursor-pointer"
                />
                <span
                  data-testid="gallery-density-value"
                  className="w-[38px] text-right text-[11px] tabular-nums text-[var(--text-faint)]"
                >
                  {layoutPrefs.density}px
                </span>
              </div>
            </>
          )}
          <span className="ml-auto shrink-0 whitespace-nowrap text-xs tabular-nums text-[var(--text-faint)]">
            {loading
              ? "处理中…"
              : `${fmtCount(assets.length)} / ${fmtCount(total)} 张`}
          </span>
          {assets.length > 0 && (
            <button
              type="button"
              aria-pressed={inspectorOpen}
              onClick={() => {
                setInspectorOpen((v) => {
                  const next = !v;
                  if (next && previewId === null && assets[0]) {
                    setPreviewId(assets[0].id);
                  }
                  return next;
                });
              }}
              title={
                inspectorOpen
                  ? "收起右侧预览栏（开启时悬停图片实时切换预览）"
                  : "打开右侧常驻预览栏（悬停图片实时预览）"
              }
              className={`flex shrink-0 items-center gap-1 whitespace-nowrap rounded-md border px-2 py-1 text-xs transition-colors ${
                inspectorOpen
                  ? "border-[var(--accent)] bg-[var(--accent-soft)] text-[var(--accent)]"
                  : "border-[var(--border)] text-[var(--text-muted)] hover:bg-[var(--bg-hover)] hover:text-[var(--text)]"
              }`}
            >
              <PanelRight size={13} />
              预览
            </button>
          )}
        </div>

        {error && (
          <div className="border-b border-[var(--danger)] bg-[var(--bg-panel)] px-4 py-2 text-sm text-[var(--danger)]">
            {error}
          </div>
        )}

        <TaskBlockedBanner
          activeTask={active}
          blocked={scanBlocked ?? assignBlocked ?? trashBlocked}
          actionHint="扫描、指派与移入回收站按钮"
          currentView="library"
        />

        {assets.length === 0 && !loading ? (
          <div className="flex-1 overflow-auto px-4 pb-6">
            {libraryEmpty ? (
              <EmptyState onPick={pickRoot} />
            ) : (
              <FilterEmptyState
                favoritesOnly={favoritesOnly && !search.trim()}
                keptOnly={keptOnly && !search.trim()}
                onClear={() => void (clearFilters ? clearFilters() : load())}
                onEnterHall={
                  favoritesOnly && !search.trim()
                    ? () => void openFavoritesHall(null)
                    : undefined
                }
                onGoKept={
                  favoritesOnly && !search.trim()
                    ? () => {
                        if (!keptOnly) void toggleKeptOnly?.();
                      }
                    : undefined
                }
              />
            )}
          </div>
        ) : (
          <VirtualAssetGrid
            assets={assets}
            selectedIds={selectedIds}
            previewId={inspectorOpen ? (previewAsset?.id ?? null) : null}
            density={layoutPrefs.density}
            layoutMode={layoutPrefs.layoutMode}
            captureAnchorRef={captureAnchorRef}
            onWheelDensity={stepDensityByWheel}
            onCardClick={onCardClick}
            onCardToggleCheck={onCardToggleCheck}
            onCardHover={onCardHover}
            onCardContextMenu={onCardContextMenu}
            onOpen={onOpen}
            onReachEnd={onReachEnd}
            loadingMore={loadingMore}
            resetKey={queryKey}
            revealRequest={revealRequest}
          />
        )}

        {/* Fixed single-line selection bar (always mounted when list has items to avoid layout jumps) */}
        {assets.length > 0 && (
          <div
            ref={barRef}
            data-testid="gallery-selection-bar"
            className="relative flex h-11 shrink-0 flex-nowrap items-center gap-1.5 border-t border-[var(--border)] bg-[var(--bg-panel)] px-3"
          >
            <span
              title={
                selectedCount > 0
                  ? `已选 ${fmtCount(selectedCount)} 张 · ${formatSize(selectedBytes)}`
                  : "未选择图片"
              }
              className="min-w-[68px] shrink-0 whitespace-nowrap text-xs font-medium tabular-nums text-[var(--text-muted)]"
            >
              已选 {fmtCount(selectedCount)} 张
              {!barNarrow && selectedCount > 0 && (
                <span className="hidden 2xl:inline">
                  {" "}
                  · {formatSize(selectedBytes)}
                </span>
              )}
            </span>
            <button
              type="button"
              onClick={() => {
                useGalleryStore.setState({ error: null });
                setAssignIds([...selectedIds]);
              }}
              disabled={selectedCount === 0 || assignBlocked !== null}
              title={
                assignBlocked ??
                (selectedCount === 0 ? "请先勾选图片" : "指派到人物")
              }
              className="v3-accent-btn flex shrink-0 items-center gap-1 whitespace-nowrap rounded-md bg-[var(--accent-solid)] px-2 py-1 text-xs font-medium text-[color:var(--accent-fg,#fff)] hover:bg-[var(--accent-solid-hover)] disabled:cursor-not-allowed disabled:opacity-45"
            >
              <Users size={13} />
              {barNarrow ? "指派" : "指派到…"}
            </button>
            {!barNarrow && (
              <div
                className="flex shrink-0 items-center gap-0.5"
                title="批量评分"
              >
                {[1, 2, 3, 4, 5].map((n) => (
                  <button
                    key={n}
                    type="button"
                    disabled={selectedCount === 0}
                    onClick={() => void batchRate(n)}
                    title={`批量设为 ${n} 星`}
                    className="rounded p-0.5 text-[var(--text-faint)] hover:text-[var(--star)] disabled:cursor-not-allowed disabled:opacity-40"
                  >
                    <Star size={13} />
                    <span className="sr-only">{n} 星</span>
                  </button>
                ))}
              </div>
            )}
            <button
              type="button"
              disabled={selectedCount === 0}
              onClick={() => void batchFavorite()}
              title={
                selectedCount === 0
                  ? "请先勾选图片"
                  : "收藏选中项（仅添加）"
              }
              className="flex shrink-0 items-center gap-1 whitespace-nowrap rounded-md border border-[var(--border)] px-2 py-1 text-xs text-[var(--text-muted)] hover:bg-[var(--bg-hover)] disabled:cursor-not-allowed disabled:opacity-45"
            >
              <Heart size={13} />
              收藏
            </button>
            {!barNarrow && (
              <button
                type="button"
                data-testid="gallery-batch-add-manual-btn"
                disabled={selectedCount === 0}
                onClick={() => {
                  useGalleryStore.setState({ error: null });
                  setManualAssignIds([...selectedIds]);
                }}
                title={
                  selectedCount === 0
                    ? "请先勾选图片"
                    : "将选中图片加入手动收藏集（不移动原图）"
                }
                className="flex shrink-0 items-center gap-1 whitespace-nowrap rounded-md border border-[var(--border)] px-2 py-1 text-xs text-[var(--text-muted)] hover:bg-[var(--bg-hover)] hover:text-[var(--text)] disabled:cursor-not-allowed disabled:opacity-45"
              >
                <FolderHeart size={13} />
                加入集…
              </button>
            )}
            {!barNarrow && activeManualCollection && (
              <button
                type="button"
                data-testid="gallery-batch-remove-manual-btn"
                disabled={selectedCount === 0}
                onClick={() =>
                  void removeAssetsFromManualCollection?.(
                    activeManualCollection.id,
                    selectedIds,
                  )
                }
                title={`将选中图片移出「${activeManualCollection.name}」（不删原图、不影响其他集合）`}
                className="flex shrink-0 items-center gap-1 whitespace-nowrap rounded-md border border-[var(--border)] px-2 py-1 text-xs text-[var(--text-muted)] hover:bg-[var(--bg-hover)] hover:text-[var(--text)] disabled:cursor-not-allowed disabled:opacity-45"
              >
                移出集
              </button>
            )}
            <button
              type="button"
              onClick={() => requestTrashByIds(selectedIds, "selected")}
              disabled={selectedCount === 0 || trashBlocked !== null}
              aria-label={`移入回收站（${fmtCount(selectedCount)} 张）`}
              title={
                trashBlocked ??
                (selectedCount === 0
                  ? "未勾选时不执行删除"
                  : `移入回收站（${fmtCount(selectedCount)} 张）`)
              }
              className="flex shrink-0 items-center gap-1 whitespace-nowrap rounded-md border border-[var(--danger)] px-2 py-1 text-xs tabular-nums text-[var(--danger)] hover:bg-[var(--danger)] hover:text-white disabled:cursor-not-allowed disabled:opacity-45"
            >
              <Trash2 size={13} />
              {barNarrow
                ? `回收（${fmtCount(selectedCount)}）`
                : `移入回收站（${fmtCount(selectedCount)} 张）`}
            </button>
            {barNarrow ? (
              <div
                className="relative ml-auto shrink-0"
                data-gallery-bar-more="true"
              >
                <button
                  type="button"
                  aria-expanded={barMoreOpen}
                  aria-label="更多批量操作"
                  title="更多批量操作（全选、反选、清除多选、批量评分）"
                  onClick={() => setBarMoreOpen((v) => !v)}
                  className="flex shrink-0 items-center gap-1 whitespace-nowrap rounded-md border border-[var(--border)] px-2 py-1 text-xs text-[var(--text-muted)] hover:bg-[var(--bg-hover)] hover:text-[var(--text)]"
                >
                  <MoreHorizontal size={13} />
                  更多
                </button>
                {barMoreOpen && (
                  <div className="absolute bottom-full right-0 z-30 mb-1.5 flex w-44 flex-col gap-1 rounded-lg border border-[var(--border)] bg-[var(--bg-elevated)] p-2 shadow-[var(--shadow)]">
                    <div className="flex items-center justify-between px-1 py-0.5 text-[11px] text-[var(--text-faint)]">
                      <span>批量评分</span>
                      <span className="flex items-center gap-0.5">
                        {[1, 2, 3, 4, 5].map((n) => (
                          <button
                            key={n}
                            type="button"
                            disabled={selectedCount === 0}
                            onClick={() => {
                              setBarMoreOpen(false);
                              void batchRate(n);
                            }}
                            title={`批量设为 ${n} 星`}
                            className="rounded p-0.5 text-[var(--text-faint)] hover:text-[var(--star)] disabled:cursor-not-allowed disabled:opacity-40"
                          >
                            <Star size={12} />
                            <span className="sr-only">{n} 星</span>
                          </button>
                        ))}
                      </span>
                    </div>
                    <button
                      type="button"
                      disabled={selectedCount === 0}
                      onClick={() => {
                        setBarMoreOpen(false);
                        useGalleryStore.setState({ error: null });
                        setManualAssignIds([...selectedIds]);
                      }}
                      className="rounded px-2 py-1 text-left text-xs text-[var(--text-muted)] hover:bg-[var(--bg-hover)] hover:text-[var(--text)] disabled:cursor-not-allowed disabled:opacity-45"
                    >
                      加入手动收藏集…
                    </button>
                    {activeManualCollection && (
                      <button
                        type="button"
                        disabled={selectedCount === 0}
                        onClick={() => {
                          setBarMoreOpen(false);
                          void removeAssetsFromManualCollection?.(
                            activeManualCollection.id,
                            selectedIds,
                          );
                        }}
                        className="rounded px-2 py-1 text-left text-xs text-[var(--text-muted)] hover:bg-[var(--bg-hover)] hover:text-[var(--text)] disabled:cursor-not-allowed disabled:opacity-45"
                      >
                        移出当前手动集
                      </button>
                    )}
                    <button
                      type="button"
                      onClick={() => {
                        setBarMoreOpen(false);
                        selectAll?.();
                      }}
                      className="rounded px-2 py-1 text-left text-xs text-[var(--text-muted)] hover:bg-[var(--bg-hover)] hover:text-[var(--text)]"
                    >
                      全选
                    </button>
                    <button
                      type="button"
                      onClick={() => {
                        setBarMoreOpen(false);
                        invertSelection?.();
                      }}
                      className="rounded px-2 py-1 text-left text-xs text-[var(--text-muted)] hover:bg-[var(--bg-hover)] hover:text-[var(--text)]"
                    >
                      反选
                    </button>
                    <button
                      type="button"
                      disabled={selectedCount === 0}
                      onClick={() => {
                        setBarMoreOpen(false);
                        clearSelection();
                      }}
                      className="rounded px-2 py-1 text-left text-xs text-[var(--text-muted)] hover:bg-[var(--bg-hover)] hover:text-[var(--text)] disabled:cursor-not-allowed disabled:opacity-45"
                    >
                      清除多选
                    </button>
                  </div>
                )}
              </div>
            ) : (
              <div className="ml-auto flex shrink-0 items-center gap-1">
                <button
                  type="button"
                  onClick={() => selectAll?.()}
                  title="全选当前列表中的图片（Ctrl+A）"
                  className="shrink-0 whitespace-nowrap rounded-md border border-[var(--border)] px-2 py-1 text-xs text-[var(--text-muted)] hover:bg-[var(--bg-hover)] hover:text-[var(--text)]"
                >
                  全选
                </button>
                <button
                  type="button"
                  onClick={() => invertSelection?.()}
                  title="反选当前列表中的图片"
                  className="shrink-0 whitespace-nowrap rounded-md border border-[var(--border)] px-2 py-1 text-xs text-[var(--text-muted)] hover:bg-[var(--bg-hover)] hover:text-[var(--text)]"
                >
                  反选
                </button>
                <button
                  type="button"
                  disabled={selectedCount === 0}
                  onClick={clearSelection}
                  title="清除所有多选（Esc）"
                  className="shrink-0 whitespace-nowrap rounded-md border border-[var(--border)] px-2 py-1 text-xs text-[var(--text-muted)] hover:bg-[var(--bg-hover)] hover:text-[var(--text)] disabled:cursor-not-allowed disabled:opacity-45"
                >
                  清除多选
                </button>
              </div>
            )}
          </div>
        )}
      </div>

      {/* Inspector (stays mounted across multi-select & tracks latest hovered/clicked image) */}
      {previewAsset && inspectorOpen && (
        <aside
          data-testid="gallery-inspector"
          style={{ width: inspWidth }}
          className="relative flex shrink-0 flex-col border-l border-[var(--border)] bg-[var(--bg-panel)]"
        >
          <div
            onPointerDown={(e) => {
              e.preventDefault();
              e.currentTarget.setPointerCapture(e.pointerId);
              inspDrag.current = { startX: e.clientX, startW: inspWidth };
            }}
            onPointerMove={(e) => {
              const d = inspDrag.current;
              if (d)
                setInspWidth(clampInspWidth(d.startW + d.startX - e.clientX));
            }}
            onPointerUp={(e) => {
              if (e.currentTarget.hasPointerCapture(e.pointerId))
                e.currentTarget.releasePointerCapture(e.pointerId);
              inspDrag.current = null;
            }}
            onPointerCancel={(e) => {
              if (e.currentTarget.hasPointerCapture(e.pointerId))
                e.currentTarget.releasePointerCapture(e.pointerId);
              inspDrag.current = null;
            }}
            onKeyDown={(e) => {
              if (e.key !== "ArrowLeft" && e.key !== "ArrowRight") return;
              e.preventDefault();
              setInspWidth((w) =>
                clampInspWidth(w + (e.key === "ArrowLeft" ? 16 : -16)),
              );
            }}
            onDoubleClick={() =>
              setInspWidth(
                clampInspWidth(
                  (typeof window === "undefined" ? 1440 : window.innerWidth) *
                    0.36,
                ),
              )
            }
            onLostPointerCapture={() => {
              inspDrag.current = null;
            }}
            role="separator"
            aria-valuemin={280}
            aria-valuemax={maxInspWidth()}
            aria-valuenow={Math.round(inspWidth)}
            aria-orientation="vertical"
            aria-label="调整预览栏宽度"
            tabIndex={0}
            className="group absolute -left-[5px] touch-none bottom-0 top-0 z-10 flex w-[10px] cursor-col-resize items-center justify-center rounded-full outline-none focus-visible:ring-2 focus-visible:ring-[var(--accent-solid)]"
            title="拖动调整宽度，双击复位"
          >
            <span className="pointer-events-none absolute inset-y-0 left-1/2 w-px -translate-x-1/2 bg-[var(--border)] group-hover:bg-[var(--accent-solid)]" />
            <span className="pointer-events-none relative h-12 w-1.5 rounded-full bg-[var(--accent-solid)] shadow-md ring-2 ring-[var(--bg-panel)]" />
          </div>
          <Inspector
            asset={previewAsset}
            selectedCount={selectedCount}
            onClose={() => setInspectorOpen(false)}
            onAssign={(id) => {
              useGalleryStore.setState({ error: null });
              setAssignIds([id]);
            }}
            onOpen={() => setLightboxId(previewAsset.id)}
            onTrash={(id) => requestTrashByIds([id], "single")}
          />
        </aside>
      )}

      {ctxMenu &&
        (() => {
          const ctxAsset = assets.find((a) => a.id === ctxMenu.assetId);
          if (!ctxAsset) return null;
          const isChecked = selectedIds.includes(ctxAsset.id);
          const del = deleteTargets(selectedIds, ctxAsset.id);
          const menuItems: ContextMenuEntry[] = [
            {
              key: "open",
              label: "查看大图",
              icon: <Maximize2 size={13} />,
              onClick: () => setLightboxId(ctxAsset.id),
            },
            {
              key: "assign",
              label: `指派人物（${isChecked ? selectedIds.length : 1} 张）…`,
              icon: <Users size={13} />,
              disabled: !!assignBlocked,
              title: assignBlocked ?? undefined,
              onClick: () => setAssignIds(isChecked ? [...selectedIds] : [ctxAsset.id]),
            },
            {
              key: "manual-col-add",
              label: "加入手动收藏集…",
              icon: <FolderHeart size={13} />,
              onClick: () => {
                useGalleryStore.setState({ error: null });
                const ids = isChecked && selectedIds.length > 0 ? [...selectedIds] : [ctxAsset.id];
                setManualAssignIds(ids);
              },
            },
            ...(activeManualCollection
              ? [
                  {
                    key: "manual-col-remove",
                    label: "移出当前收藏集",
                    icon: <X size={13} />,
                    onClick: () => {
                      const ids =
                        isChecked && selectedIds.length > 0
                          ? [...selectedIds]
                          : [ctxAsset.id];
                      void removeAssetsFromManualCollection?.(
                        activeManualCollection.id,
                        ids,
                      );
                    },
                  } as ContextMenuEntry,
                ]
              : []),
            ...(ctxAsset.kept === 1
              ? [
                  {
                    key: "revoke-keep",
                    label: "取消普通保留",
                    icon: <Bookmark size={13} />,
                    disabled: keepBlocked !== null,
                    title: keepBlocked ?? "仅取消普通保留标记，不删除或移动原图",
                    onClick: () => void revokeKeep?.([ctxAsset.id]),
                  } as ContextMenuEntry,
                ]
              : []),
            {
              key: "reveal",
              label: "定位原图",
              icon: <FolderOpen size={13} />,
              onClick: () =>
                void revealInExplorer(ctxAsset.path).catch((err) =>
                  useGalleryStore.setState({ error: String(err) }),
                ),
            },
            { type: "separator", key: "sep-trash" },
            {
              key: "trash",
              label: `移入回收站（${
                del.scope === "selected"
                  ? `已选 ${fmtCount(del.ids.length)} 张`
                  : "当前这 1 张"
              }）`,
              icon: <Trash2 size={13} />,
              danger: true,
              disabled: trashBlocked !== null,
              title: trashBlocked ?? undefined,
              onClick: () => requestTrashByIds(del.ids, del.scope),
            },
          ];
          return (
            <AssetContextMenu
              x={ctxMenu.x}
              y={ctxMenu.y}
              items={menuItems}
              onClose={() => setCtxMenu(null)}
            />
          );
        })()}

      {pendingTrash && (
        <TrashConfirmDialog
          items={pendingTrash.items}
          scope={pendingTrash.scope}
          busy={loading}
          onCancel={() => setPendingTrash(null)}
          onConfirm={() => {
            const ids = pendingTrash.items.map((it) => it.id);
            setPendingTrash(null);
            if (trashIds) void trashIds(ids);
            else if (ids.length === 1) void trashOne(ids[0]);
          }}
        />
      )}

      {/* Toast */}
      {toast && (
        <div className="absolute bottom-4 left-1/2 -translate-x-1/2 rounded-lg border border-[var(--border)] bg-[var(--bg-elevated)] px-4 py-2 shadow-[var(--shadow)]">
          <div className="flex items-center gap-3">
            <span className="text-sm">{toast.message}</span>
            {toast.opId && (
              <button
                onClick={() => void undoLast()}
                className="v3-accent-hover rounded-md bg-[var(--accent-soft)] px-2 py-1 text-sm font-medium text-[var(--accent)] hover:bg-[var(--accent-solid)] hover:text-[color:var(--accent-fg,#fff)]"
              >
                撤销
              </button>
            )}
            <button
              onClick={dismissToast}
              className="text-[var(--text-faint)] hover:text-[var(--text)]"
            >
              <X size={15} />
            </button>
          </div>
        </div>
      )}

      {/* Manual collection create/rename dialog */}
      {manualColDialog && (
        <ManualCollectionNameDialog
          mode={manualColDialog.mode}
          initialName={
            manualColDialog.mode === "rename" ? manualColDialog.initialName : ""
          }
          error={error}
          onClose={() => setManualColDialog(null)}
          onSave={async (name) => {
            if (manualColDialog.mode === "create") {
              await createManualCollection?.(name);
            } else {
              await renameManualCollection?.(manualColDialog.id, name);
            }
            setManualColDialog(null);
          }}
        />
      )}

      {/* Manual collection delete confirmation dialog */}
      {deleteColTarget && (
        <ManualCollectionDeleteDialog
          collection={deleteColTarget}
          onClose={() => setDeleteColTarget(null)}
          onConfirm={async () => {
            const id = deleteColTarget.id;
            setDeleteColTarget(null);
            await deleteCollection(id);
          }}
        />
      )}

      {/* Add assets to manual collection(s) dialog */}
      {manualAssignIds && (
        <ManualCollectionAssignDialog
          assetCount={manualAssignIds.length}
          collections={manualCollections}
          error={error}
          onClose={() => setManualAssignIds(null)}
          onCreateManual={async (name) => {
            if (!createManualCollection) return 0;
            return await createManualCollection(name);
          }}
          onConfirm={async (collectionIds) => {
            for (const cid of collectionIds) {
              await addAssetsToManualCollection?.(cid, manualAssignIds);
            }
            setManualAssignIds(null);
          }}
        />
      )}

      {/* Collection dialog */}
      {collectionOpen && (
        <CollectionDialog
          folders={folders.map((f) => f.name)}
          tags={tags.map((t) => t.name)}
          error={error}
          onClose={() => setCollectionOpen(false)}
          onSave={async (name, rules) => {
            // Store actions rethrow on failure; keep the dialog open so the
            // error stays visible and the user can retry.
            await createCollection(name, rules);
            setCollectionOpen(false);
          }}
        />
      )}

      {/* Assign dialog */}
      {assignOpen && (
        <AssignDialog
          chars={chars}
          error={error}
          onClose={() => setAssignIds(null)}
          onAssign={async (char) => {
            const ok = await requestConfirm({
              title: "确认指派人物",
              message: `将这 ${assignIds.length} 张原图移动到「${char}」？`,
              confirmLabel: "确认移动",
            });
            if (!ok) return;
            await assign(char, assignIds);
            setAssignIds(null);
          }}
        />
      )}

      {favoritesHallOpen && (
        <FavoritesHall
          onGoToKept={() => {
            if (!keptOnly) void toggleKeptOnly?.();
          }}
          onGoToGallery={() =>
            void (clearFilters ? clearFilters() : selectFolder(null))
          }
        />
      )}

      {lightboxAsset && (
        <Lightbox
          asset={lightboxAsset}
          onClose={() => {
            setInspectorOpen(true);
            if (lightboxId !== null) {
              setPreviewId(lightboxId);
              if (useGalleryStore.getState().selectedIds.length <= 1)
                useGalleryStore.setState({
                  selectedIds: [lightboxId],
                  anchor: lightboxId,
                });
              setRevealRequest((prev) => ({
                index: lightboxIndex,
                n: prev.n + 1,
              }));
            }
            setLightboxId(null);
          }}
          onRate={(r) => void setRating(lightboxAsset.id, r)}
          onToggleFavorite={() => void toggleFavorite(lightboxAsset.id)}
          onTagsChanged={() => void reloadTags()}
          onPrev={lightboxIndex > 0 ? () => goLightbox(-1) : undefined}
          onNext={
            lightboxIndex >= 0 && lightboxIndex < assets.length - 1
              ? () => goLightbox(1)
              : undefined
          }
          items={assets}
          onSelect={(id) => setLightboxId(id)}
        />
      )}
    </div>
  );
}

/**
 * Virtualized square grid. Falls back to a plain CSS grid when the container
 * width is not measurable yet (SSR tests / first paint). Infinite scroll:
 * scrolling near the bottom calls `onReachEnd` to fetch the next page.
 */
function VirtualAssetGrid({
  assets,
  selectedIds,
  previewId,
  density,
  layoutMode,
  captureAnchorRef,
  onWheelDensity,
  onCardClick,
  onCardToggleCheck,
  onCardHover,
  onCardContextMenu,
  onOpen,
  onReachEnd,
  loadingMore,
  resetKey,
  revealRequest,
}: {
  assets: AssetDto[];
  selectedIds: number[];
  previewId: number | null;
  density: number;
  layoutMode: GalleryLayoutMode;
  captureAnchorRef: React.MutableRefObject<(() => void) | null>;
  onWheelDensity: (deltaY: number) => void;
  onCardClick: (id: number, e: React.MouseEvent) => void;
  onCardToggleCheck: (id: number) => void;
  onCardHover: (id: number) => void;
  onCardContextMenu: (id: number, e: React.MouseEvent) => void;
  onOpen: (id: number) => void;
  onReachEnd: () => void;
  loadingMore: boolean;
  resetKey: string;
  revealRequest: { index: number; n: number };
}) {
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const [width, setWidth] = useState(0);
  const gap = 8;
  const pendingAnchorRef = useRef<{
    assetId: number;
    offsetInViewport: number;
  } | null>(null);
  const selectedIdsRef = useRef(selectedIds);
  selectedIdsRef.current = selectedIds;

  useEffect(() => {
    const el = scrollRef.current;
    if (!el) return;
    const update = () => setWidth(el.clientWidth);
    update();
    const ro = new ResizeObserver(update);
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  // Capture the currently visible anchor card right before density or layoutMode
  // changes so the user's visual anchor stays steady in the viewport (V3-14/15).
  const captureVisibleAnchor = useCallback(() => {
    const el = scrollRef.current;
    if (!el || el.scrollTop <= 0) {
      pendingAnchorRef.current = null;
      return;
    }
    const sr = el.getBoundingClientRect();
    const cards = Array.from(
      el.querySelectorAll<HTMLElement>("[data-asset-card]"),
    );
    if (cards.length === 0) return;

    // Prefer single focused/selected card when it is currently inside viewport.
    const sel = selectedIdsRef.current;
    if (sel.length === 1) {
      const selEl = el.querySelector<HTMLElement>(
        `[data-asset-card="${sel[0]}"]`,
      );
      if (selEl) {
        const r = selEl.getBoundingClientRect();
        if (r.bottom > sr.top + 8 && r.top < sr.bottom - 8) {
          pendingAnchorRef.current = {
            assetId: sel[0],
            offsetInViewport: Math.max(
              0,
              Math.min(sr.height - 24, r.top - sr.top),
            ),
          };
          return;
        }
      }
    }

    let best: { assetId: number; top: number; left: number } | null = null;
    for (const c of cards) {
      const r = c.getBoundingClientRect();
      if (r.bottom <= sr.top + 8 || r.top >= sr.bottom) continue;
      const id = Number(c.getAttribute("data-asset-card"));
      if (!Number.isFinite(id)) continue;
      if (
        !best ||
        r.top < best.top - 4 ||
        (Math.abs(r.top - best.top) <= 4 && r.left < best.left)
      ) {
        best = { assetId: id, top: r.top, left: r.left };
      }
    }
    if (best) {
      pendingAnchorRef.current = {
        assetId: best.assetId,
        offsetInViewport: Math.max(
          0,
          Math.min(sr.height - 24, best.top - sr.top),
        ),
      };
    }
  }, []);

  useEffect(() => {
    captureAnchorRef.current = captureVisibleAnchor;
    return () => {
      if (captureAnchorRef.current === captureVisibleAnchor) {
        captureAnchorRef.current = null;
      }
    };
  }, [captureAnchorRef, captureVisibleAnchor]);

  // Ctrl+Wheel density zoom inside the grid container (blocks browser zoom).
  useEffect(() => {
    const el = scrollRef.current;
    if (!el) return;
    const onWheel = (e: WheelEvent) => {
      if (!(e.ctrlKey || e.metaKey)) return;
      e.preventDefault();
      onWheelDensity(e.deltaY);
    };
    el.addEventListener("wheel", onWheel, { passive: false });
    return () => el.removeEventListener("wheel", onWheel);
  }, [onWheelDensity]);

  useEffect(() => {
    pendingAnchorRef.current = null;
    scrollRef.current?.scrollTo({ top: 0 });
  }, [resetKey]);

  const innerWidth = Math.max(0, width - 32); // px-4 on both sides
  const uniform = useMemo(
    () => computeUniformGridMetrics(assets.length, innerWidth, density, gap),
    [assets.length, innerWidth, density, gap],
  );
  const justified = useMemo(
    () =>
      layoutMode === "justified"
        ? computeJustifiedRows(assets, innerWidth, density, gap)
        : null,
    [layoutMode, assets, innerWidth, density, gap],
  );

  const rowCount =
    layoutMode === "justified"
      ? (justified?.rows.length ?? 0)
      : uniform.rowCount;
  const virtualEnabled = width > 0 && innerWidth > 0 && rowCount > 0;

  const estimateRowSize = useCallback(
    (index: number) => {
      if (layoutMode === "justified" && justified) {
        const row = justified.rows[index];
        return row ? row.height + gap : density + gap;
      }
      return uniform.rowHeight || density + gap;
    },
    [layoutMode, justified, uniform.rowHeight, density, gap],
  );

  const virtualizer = useVirtualizer({
    count: virtualEnabled ? rowCount : 0,
    getScrollElement: () => scrollRef.current,
    estimateSize: estimateRowSize,
    overscan: 3,
  });

  // Synchronously re-measure rows and restore the captured visible anchor
  // whenever density, layoutMode, or container width changes.
  useIsomorphicLayoutEffect(() => {
    virtualizer.measure();
    const anchor = pendingAnchorRef.current;
    const el = scrollRef.current;
    if (!anchor || !el || !virtualEnabled) return;
    pendingAnchorRef.current = null;

    let targetRowTop: number | undefined;
    if (layoutMode === "justified" && justified) {
      const rowIdx = justified.rowIndexByAssetId.get(anchor.assetId);
      if (rowIdx !== undefined) {
        targetRowTop = justified.rows[rowIdx]?.top;
      }
    } else {
      const itemIdx = assets.findIndex((a) => a.id === anchor.assetId);
      if (itemIdx >= 0) {
        targetRowTop =
          Math.floor(itemIdx / uniform.cols) * uniform.rowHeight;
      }
    }
    if (targetRowTop !== undefined) {
      const maxScroll = Math.max(0, virtualizer.getTotalSize() - el.clientHeight);
      const nextTop = Math.max(
        0,
        Math.min(maxScroll, Math.round(targetRowTop - anchor.offsetInViewport)),
      );
      el.scrollTop = nextTop;
      virtualizer.scrollToOffset(nextTop);
    }
  }, [
    layoutMode,
    density,
    innerWidth,
    uniform.rowHeight,
    uniform.cols,
    justified,
    virtualEnabled,
  ]);

  const virtualItems = virtualizer.getVirtualItems();
  const selectedSet = useMemo(() => new Set(selectedIds), [selectedIds]);
  const colsRef = useRef(uniform.cols);
  colsRef.current = uniform.cols;
  const justifiedRef = useRef(justified);
  justifiedRef.current = justified;
  const layoutModeRef = useRef(layoutMode);
  layoutModeRef.current = layoutMode;
  const virtualEnabledRef = useRef(virtualEnabled);
  virtualEnabledRef.current = virtualEnabled;

  // Scroll only on explicit keyboard navigation (revealRequest), never when
  // checkbox selection changes (0->1 or 2->1 across screens) or columns reflow.
  useEffect(() => {
    if (
      virtualEnabledRef.current &&
      revealRequest.n > 0 &&
      revealRequest.index >= 0
    ) {
      const targetRow =
        layoutModeRef.current === "justified" && justifiedRef.current
          ? (justifiedRef.current.rowIndexByItemIndex[revealRequest.index] ?? 0)
          : Math.floor(revealRequest.index / colsRef.current);
      virtualizer.scrollToIndex(targetRow, { align: "auto" });
    }
  }, [revealRequest, virtualizer]);
  const lastVirtualRow =
    virtualItems.length > 0 ? virtualItems[virtualItems.length - 1].index : -1;

  // Warm the next couple of rows' thumbnails just beyond the mounted overscan
  // so fast scrolling reveals already-cached images.
  useEffect(() => {
    if (!virtualEnabled || lastVirtualRow < 0) return;
    let startIdx: number;
    let endIdx: number;
    if (layoutMode === "justified" && justified) {
      const nextRow = justified.rows[lastVirtualRow + 1];
      const farRow =
        justified.rows[Math.min(justified.rows.length - 1, lastVirtualRow + 3)];
      if (!nextRow || !farRow) return;
      startIdx = nextRow.boxes[0]?.index ?? assets.length;
      const lastBox = farRow.boxes[farRow.boxes.length - 1];
      endIdx = lastBox ? lastBox.index + 1 : startIdx;
    } else {
      startIdx = (lastVirtualRow + 1) * uniform.cols;
      endIdx = Math.min(assets.length, (lastVirtualRow + 3) * uniform.cols);
    }
    if (startIdx >= endIdx) return;
    const t = window.setTimeout(() => {
      for (let i = startIdx; i < endIdx; i++) {
        const hash = assets[i]?.content_hash;
        if (!hash) continue;
        const img = new Image();
        img.decoding = "async";
        img.src = thumbUrl(hash, 320);
      }
    }, 80);
    return () => window.clearTimeout(t);
  }, [
    lastVirtualRow,
    layoutMode,
    justified,
    uniform.cols,
    assets,
    virtualEnabled,
  ]);

  const onScroll = () => {
    const el = scrollRef.current;
    if (!el) return;
    if (el.scrollHeight - el.scrollTop - el.clientHeight < 800) onReachEnd();
  };

  return (
    <div
      ref={scrollRef}
      onScroll={onScroll}
      data-testid="gallery-scroll-container"
      data-layout-mode={layoutMode}
      data-density={density}
      className="flex-1 overflow-auto px-4 pb-6"
    >
      {!virtualEnabled ? (
        <div
          className="grid gap-2"
          style={{
            gridTemplateColumns: `repeat(auto-fill, minmax(${density}px, 1fr))`,
          }}
        >
          {assets.map((a) => (
            <AssetCard
              key={a.id}
              a={a}
              layoutMode="grid"
              selected={selectedSet.has(a.id)}
              previewed={previewId === a.id}
              onCardClick={onCardClick}
              onCardToggleCheck={onCardToggleCheck}
              onCardHover={onCardHover}
              onCardContextMenu={onCardContextMenu}
              onOpen={onOpen}
            />
          ))}
        </div>
      ) : layoutMode === "justified" && justified ? (
        <div
          style={{
            height: justified.totalHeight,
            position: "relative",
            width: "100%",
          }}
        >
          {virtualItems.map((vi) => {
            const row = justified.rows[vi.index];
            if (!row) return null;
            return (
              <div
                key={`jrow-${vi.index}`}
                data-justified-row={vi.index}
                style={{
                  position: "absolute",
                  top: 0,
                  left: 0,
                  width: "100%",
                  height: row.height,
                  transform: `translateY(${row.top}px)`,
                }}
              >
                {row.boxes.map((box) => (
                  <AssetCard
                    key={box.item.id}
                    a={box.item}
                    layoutMode="justified"
                    style={{
                      position: "absolute",
                      left: box.left,
                      top: 0,
                      width: box.width,
                      height: box.height,
                    }}
                    selected={selectedSet.has(box.item.id)}
                    previewed={previewId === box.item.id}
                    onCardClick={onCardClick}
                    onCardToggleCheck={onCardToggleCheck}
                    onCardHover={onCardHover}
                    onCardContextMenu={onCardContextMenu}
                    onOpen={onOpen}
                  />
                ))}
              </div>
            );
          })}
        </div>
      ) : (
        <div
          style={{
            height: virtualizer.getTotalSize(),
            position: "relative",
            width: "100%",
          }}
        >
          {virtualItems.map((vi) => {
            const start = vi.index * uniform.cols;
            return (
              <div
                key={`grow-${vi.index}`}
                style={{
                  position: "absolute",
                  top: 0,
                  left: 0,
                  width: "100%",
                  transform: `translateY(${vi.start}px)`,
                  display: "grid",
                  gridTemplateColumns: `repeat(${uniform.cols}, minmax(0, 1fr))`,
                  gap,
                  height: uniform.rowHeight,
                }}
              >
                {assets.slice(start, start + uniform.cols).map((a) => (
                  <AssetCard
                    key={a.id}
                    a={a}
                    layoutMode="grid"
                    selected={selectedSet.has(a.id)}
                    previewed={previewId === a.id}
                    onCardClick={onCardClick}
                    onCardToggleCheck={onCardToggleCheck}
                    onCardHover={onCardHover}
                    onCardContextMenu={onCardContextMenu}
                    onOpen={onOpen}
                  />
                ))}
              </div>
            );
          })}
        </div>
      )}
      {loadingMore && (
        <div className="py-3 text-center text-xs text-[var(--text-faint)]">
          加载更多…
        </div>
      )}
    </div>
  );
}

const AssetCard = memo(function AssetCard({
  a,
  layoutMode,
  style,
  selected,
  previewed,
  onCardClick,
  onCardToggleCheck,
  onCardHover,
  onCardContextMenu,
  onOpen,
}: {
  a: AssetDto;
  layoutMode: GalleryLayoutMode;
  style?: CSSProperties;
  selected: boolean;
  previewed: boolean;
  onCardClick: (id: number, e: React.MouseEvent) => void;
  onCardToggleCheck: (id: number) => void;
  onCardHover: (id: number) => void;
  onCardContextMenu: (id: number, e: React.MouseEvent) => void;
  onOpen: (id: number) => void;
}) {
  const isJustified = layoutMode === "justified";
  return (
    <div
      style={style}
      className={
        isJustified ? "group relative" : "group relative aspect-square"
      }
      onMouseEnter={() => onCardHover(a.id)}
    >
      <button
        onContextMenu={(e) => onCardContextMenu(a.id, e)}
        data-asset-card={a.id}
        data-layout-mode={layoutMode}
        data-previewed={previewed ? "true" : undefined}
        onClick={(e) => onCardClick(a.id, e)}
        onDoubleClick={() => onOpen(a.id)}
        aria-description="双击全屏查看，右键打开操作菜单"
        title={`${a.filename} · ${displayName(a.folder)}`}
        className={`relative h-full w-full overflow-hidden rounded-md bg-[var(--bg-hover)] text-left ${
          selected
            ? "-outline-offset-2 outline outline-2 outline-[var(--accent)]"
            : previewed
              ? "-outline-offset-2 outline outline-2 outline-[var(--border-strong)]"
              : ""
        }`}
      >
        {a.content_hash ? (
          <SafeImg
            src={thumbUrl(a.content_hash, 320)}
            alt={a.filename}
            loading="lazy"
            decoding="async"
            draggable={false}
            className={
              isJustified
                ? "h-full w-full object-contain transition-transform duration-200 ease-out"
                : "h-full w-full object-cover transition-transform duration-300 ease-out group-hover:scale-[1.03]"
            }
          />
        ) : (
          <div className="flex h-full w-full items-center justify-center text-[var(--text-faint)]">
            <ImageIcon size={28} />
          </div>
        )}

        {/* filename overlay (hover or keyboard focus-within) */}
        <div className="pointer-events-none absolute inset-x-0 bottom-0 flex h-12 items-end bg-gradient-to-t from-black/75 to-transparent px-2 pb-1.5 opacity-0 transition-opacity group-focus-within:opacity-100 group-hover:opacity-100">
          <span className="truncate text-[10px] text-white/90">
            {a.filename}
          </span>
        </div>

        {/* badges (kept bookmark & star rating always visible) */}
        <div className="absolute right-9 top-1.5 flex items-center gap-1">
          {a.kept === 1 && (
            <span
              data-testid="card-kept-badge"
              title={
                a.keep_content_changed
                  ? "普通保留（原文件内容已变化）"
                  : "已普通保留"
              }
              className={`flex h-5 w-5 items-center justify-center rounded bg-black/65 backdrop-blur-sm ${
                a.keep_content_changed
                  ? "text-[var(--warning)]"
                  : "v3-card-kept text-[color:var(--v3-keep,#93e2c9)]"
              }`}
            >
              <Bookmark size={10} className="fill-current" />
            </span>
          )}
          {a.rating > 0 && (
            <span className="flex items-center gap-0.5 rounded bg-black/50 px-1 py-0.5 text-[10px] text-white backdrop-blur-sm">
              <Star
                size={9}
                className="fill-[var(--star)] text-[var(--star)]"
              />
              {a.rating}
            </span>
          )}
        </div>
      </button>
      {/* independent selection checkbox (keyboard focus-visible reachable) */}
      <button
        type="button"
        role="checkbox"
        aria-checked={selected}
        aria-label={`${selected ? "取消勾选" : "勾选"} ${a.filename}`}
        title={selected ? "取消勾选" : "勾选（多选）"}
        onClick={(e) => {
          e.stopPropagation();
          onCardToggleCheck(a.id);
        }}
        onDoubleClick={(e) => e.stopPropagation()}
        className={`v3-card-check absolute left-1.5 top-1.5 z-10 flex h-[26px] w-[26px] items-center justify-center rounded-full border transition-opacity focus-visible:opacity-100 ${
          selected
            ? "border-[var(--accent)] bg-[var(--accent-solid)] text-[color:var(--accent-fg,#fff)] opacity-100"
            : "border-white/75 bg-black/45 text-white opacity-0 hover:bg-black/65 group-focus-within:opacity-100 group-hover:opacity-100"
        }`}
      >
        {selected && <Check size={13} />}
      </button>
      <button
        aria-pressed={a.favorite === 1}
        aria-label={a.favorite === 1 ? "取消收藏" : "收藏"}
        title={a.favorite === 1 ? "取消收藏" : "收藏"}
        onClick={(e) => {
          e.stopPropagation();
          void useGalleryStore.getState().toggleFavorite(a.id);
        }}
        onDoubleClick={(e) => e.stopPropagation()}
        className="v3-card-heart absolute right-1.5 top-1.5 z-10 flex h-[26px] w-[26px] items-center justify-center rounded-full bg-black/65 text-white shadow-sm backdrop-blur-sm transition-colors hover:bg-black/80"
      >
        <Heart
          size={14}
          className={
            a.favorite === 1
              ? "fill-[var(--v3-heart,var(--danger))] text-[color:var(--v3-heart,var(--danger))]"
              : ""
          }
        />
      </button>
    </div>
  );
});

function FolderButton({
  active,
  label,
  count,
  onClick,
}: {
  active: boolean;
  label: string;
  count: number;
  onClick: () => void;
}) {
  const nm = displayName(label);
  return (
    <button
      onClick={onClick}
      title={nm}
      className={`flex w-full items-center justify-between gap-2 rounded-md px-2.5 py-1.5 text-left text-sm transition-colors ${
        active
          ? "bg-[var(--accent-soft)] text-[var(--accent)]"
          : "text-[var(--text-muted)] hover:bg-[var(--bg-hover)] hover:text-[var(--text)]"
      }`}
    >
      <span className="min-w-0 truncate">{nm}</span>
      <span className="shrink-0 text-xs text-[var(--text-faint)]">
        {fmtCount(count)}
      </span>
    </button>
  );
}

function CollectionDialog({
  folders,
  tags,
  error,
  onClose,
  onSave,
}: {
  folders: string[];
  tags: string[];
  error?: string | null;
  onClose: () => void;
  onSave: (name: string, rules: CollectionRules) => Promise<void>;
}) {
  const [name, setName] = useState("");
  const [folder, setFolder] = useState("");
  const [tag, setTag] = useState("");
  const [minRating, setMinRating] = useState(0);
  const [favorite, setFavorite] = useState(false);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (
        e.defaultPrevented ||
        document.querySelector("[role='alertdialog'][aria-modal='true']")
      ) {
        return;
      }
      if (e.key === "Escape") {
        e.preventDefault();
        onClose();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  const save = async () => {
    if (!name.trim() || busy) return;
    setBusy(true);
    try {
      await onSave(name.trim(), {
        folder: folder || null,
        tag: tag || null,
        min_rating: minRating || null,
        favorite: favorite ? true : null,
      });
    } catch {
      // Error is shown from the store via `error`; keep the dialog open.
    } finally {
      setBusy(false);
    }
  };

  return (
    <div
      role="dialog"
      aria-modal="true"
      aria-label="新建智能集合"
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/60"
      onClick={onClose}
    >
      <div
        className="w-80 rounded-xl border border-[var(--border)] bg-[var(--bg-panel)] p-4 shadow-[var(--shadow)]"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="mb-3 flex items-center justify-between">
          <h3 className="text-sm font-semibold">新建智能集合</h3>
          <button
            onClick={onClose}
            className="text-[var(--text-faint)] hover:text-[var(--text)]"
          >
            <X size={16} />
          </button>
        </div>
        <div className="flex flex-col gap-2 text-sm">
          <label className="flex flex-col gap-1">
            <span className="text-xs text-[var(--text-faint)]">名称</span>
            <input
              value={name}
              onChange={(e) => setName(e.target.value)}
              placeholder="如：五星美杜莎"
              className="rounded-md border border-[var(--border)] bg-[var(--bg-elevated)] px-2 py-1.5"
              autoFocus
            />
          </label>
          <label className="flex flex-col gap-1">
            <span className="text-xs text-[var(--text-faint)]">人物</span>
            <select
              value={folder}
              onChange={(e) => setFolder(e.target.value)}
              className="rounded-md border border-[var(--border)] bg-[var(--bg-elevated)] px-2 py-1.5"
            >
              <option value="">全部人物</option>
              {folders.map((f) => (
                <option key={f} value={f}>
                  {displayName(f)}
                </option>
              ))}
            </select>
          </label>
          <label className="flex flex-col gap-1">
            <span className="text-xs text-[var(--text-faint)]">标签</span>
            <select
              value={tag}
              onChange={(e) => setTag(e.target.value)}
              className="rounded-md border border-[var(--border)] bg-[var(--bg-elevated)] px-2 py-1.5"
            >
              <option value="">全部标签</option>
              {tags.map((t) => (
                <option key={t} value={t}>
                  {t}
                </option>
              ))}
            </select>
          </label>
          <label className="flex flex-col gap-1">
            <span className="text-xs text-[var(--text-faint)]">最低评分</span>
            <select
              value={minRating}
              onChange={(e) => setMinRating(Number(e.target.value))}
              className="rounded-md border border-[var(--border)] bg-[var(--bg-elevated)] px-2 py-1.5"
            >
              <option value={0}>不限</option>
              {[1, 2, 3, 4, 5].map((n) => (
                <option key={n} value={n}>
                  {n} 星及以上
                </option>
              ))}
            </select>
          </label>
          <label className="flex items-center gap-2">
            <input
              type="checkbox"
              checked={favorite}
              onChange={(e) => setFavorite(e.target.checked)}
            />
            仅收藏
          </label>
          {error && (
            <p className="break-words rounded-md border border-[var(--danger)] px-2 py-1 text-xs text-[var(--danger)]">
              {error}
            </p>
          )}
        </div>
        <div className="mt-4 flex justify-end gap-2">
          <button
            onClick={onClose}
            className="rounded-md px-3 py-1.5 text-sm text-[var(--text-muted)] hover:bg-[var(--bg-hover)]"
          >
            取消
          </button>
          <button
            onClick={() => void save()}
            disabled={!name.trim() || busy}
            className="v3-accent-btn rounded-md bg-[var(--accent-solid)] px-3 py-1.5 text-sm font-medium text-[color:var(--accent-fg,#fff)] hover:bg-[var(--accent-solid-hover)] disabled:opacity-50"
          >
            保存集合
          </button>
        </div>
      </div>
    </div>
  );
}

function AssignDialog({
  chars,
  error,
  onClose,
  onAssign,
}: {
  chars: { name: string; count: number }[];
  error?: string | null;
  onClose: () => void;
  onAssign: (char: string) => Promise<void>;
}) {
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (
        e.defaultPrevented ||
        document.querySelector("[role='alertdialog'][aria-modal='true']")
      ) {
        return;
      }
      if (e.key === "Escape") {
        e.preventDefault();
        onClose();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  const pick = async (char: string) => {
    if (busy) return;
    setBusy(true);
    try {
      await onAssign(char);
    } catch {
      // Error is shown from the store via `error`; keep the dialog open.
    } finally {
      setBusy(false);
    }
  };

  return (
    <div
      role="dialog"
      aria-modal="true"
      aria-label="指派到人物"
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/60"
      onClick={onClose}
    >
      <div
        className="w-96 rounded-xl border border-[var(--border)] bg-[var(--bg-panel)] p-4 shadow-[var(--shadow)]"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="mb-3 flex items-center justify-between">
          <h3 className="text-sm font-semibold">指派到人物</h3>
          <button
            onClick={onClose}
            className="text-[var(--text-faint)] hover:text-[var(--text)]"
            title="关闭"
          >
            <X size={16} />
          </button>
        </div>
        {error && (
          <p className="mb-2 break-words rounded-md border border-[var(--danger)] px-2 py-1 text-xs text-[var(--danger)]">
            {error}
          </p>
        )}
        <CharacterPicker
          chars={chars}
          onPick={(name) => void pick(name)}
          autoFocus
          allowCreate
          disabled={busy}
          placeholder="姓名、拼音或首字母，也可输入新名字"
          ariaLabel="指派到人物"
        />
        <p className="mt-2 text-[11px] text-[var(--text-faint)]">
          {busy
            ? "正在指派…"
            : chars.length === 0
              ? "暂无人物，可直接输入新人物名创建并指派。"
              : "最近使用的人物置顶；↑↓ 选择，Enter 确认指派。"}
        </p>
      </div>
    </div>
  );
}

function FilterEmptyState({
  onClear,
  favoritesOnly = false,
  keptOnly = false,
  onEnterHall,
  onGoKept,
}: {
  onClear: () => void;
  favoritesOnly?: boolean;
  keptOnly?: boolean;
  onEnterHall?: () => void;
  onGoKept?: () => void;
}) {
  return (
    <div className="flex h-full flex-col items-center justify-center px-6 pb-16 text-center">
      <div className="mb-3 flex h-12 w-12 items-center justify-center rounded-full bg-[var(--bg-hover)] text-[var(--text-faint)]">
        {favoritesOnly ? (
          <Heart size={22} />
        ) : keptOnly ? (
          <Bookmark size={22} />
        ) : (
          <Search size={22} />
        )}
      </div>
      <h3 className="text-sm font-semibold text-[var(--text-muted)]">
        {favoritesOnly
          ? "还没有收藏的图片"
          : keptOnly
            ? "还没有普通保留的图片"
            : "没有找到匹配的图片"}
      </h3>
      <p className="mt-1 max-w-xs text-xs text-[var(--text-faint)]">
        {favoritesOnly
          ? "点卡片爱心或选中后按 F 收藏，也可以先去「已保留」挑选或直接打开收藏馆。"
          : keptOnly
            ? "在人物筛图中勾选并确认保留，或点卡片爱心收藏后会自动出现在这里。"
            : "试试更换搜索关键词，或清除人物 / 标签 / 收藏筛选。"}
      </p>
      <div className="mt-4 flex flex-wrap items-center justify-center gap-2">
        {favoritesOnly && onGoKept && (
          <button
            type="button"
            onClick={onGoKept}
            className="v3-accent-btn flex items-center gap-1.5 rounded-md bg-[var(--accent-solid)] px-3.5 py-2 text-sm font-medium text-[color:var(--accent-fg,#fff)] transition-colors hover:bg-[var(--accent-solid-hover)]"
          >
            <Bookmark size={14} />
            去已保留里挑爱心
          </button>
        )}
        {favoritesOnly && onEnterHall && (
          <button
            type="button"
            onClick={onEnterHall}
            className="flex items-center gap-1.5 rounded-md border border-[var(--border)] px-3.5 py-2 text-sm text-[var(--text-muted)] transition-colors hover:bg-[var(--bg-hover)] hover:text-[var(--text)]"
          >
            <Sparkles size={14} />
            打开收藏馆
          </button>
        )}
        <button
          type="button"
          onClick={onClear}
          className="flex items-center gap-1.5 rounded-md border border-[var(--border)] px-3.5 py-2 text-sm text-[var(--text-muted)] transition-colors hover:bg-[var(--bg-hover)] hover:text-[var(--text)]"
        >
          {favoritesOnly || keptOnly ? "返回全部图片" : "清除筛选"}
        </button>
      </div>
    </div>
  );
}

function EmptyState({ onPick }: { onPick: () => void }) {
  const active = useTaskGate((s) => s.active);
  const scanBlocked = blockedReason("scan_library", active);
  return (
    <div className="flex h-full flex-col items-center justify-center px-6 pb-16 text-center">
      <div className="mb-3 flex h-12 w-12 items-center justify-center rounded-full bg-[var(--bg-hover)] text-[var(--text-faint)]">
        <Search size={22} />
      </div>
      <h3 className="text-sm font-semibold text-[var(--text-muted)]">
        还没有可浏览的图片
      </h3>
      <p className="mt-1 max-w-xs text-xs text-[var(--text-faint)]">
        选择一个图库根目录，扫描后即可在此浏览。
      </p>
      <button
        onClick={onPick}
        disabled={scanBlocked !== null}
        title={scanBlocked ?? undefined}
        className="v3-accent-btn mt-4 flex items-center gap-1.5 rounded-md bg-[var(--accent-solid)] px-3.5 py-2 text-sm font-medium text-[color:var(--accent-fg,#fff)] transition-colors hover:bg-[var(--accent-solid-hover)] disabled:cursor-not-allowed disabled:opacity-50"
      >
        <FolderOpen size={15} />
        选择图库目录
      </button>
    </div>
  );
}

function ManualCollectionNameDialog({
  mode,
  initialName,
  error,
  onClose,
  onSave,
}: {
  mode: "create" | "rename";
  initialName: string;
  error: string | null;
  onClose: () => void;
  onSave: (name: string) => Promise<void>;
}) {
  const [name, setName] = useState(initialName);
  const [localError, setLocalError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);

  const submit = async () => {
    const trimmed = name.trim();
    if (!trimmed) {
      setLocalError("收藏集名称不能为空");
      return;
    }
    setSaving(true);
    setLocalError(null);
    try {
      await onSave(trimmed);
    } catch (e) {
      setLocalError(String(e));
    } finally {
      setSaving(false);
    }
  };

  return (
    <div
      role="dialog"
      aria-modal="true"
      data-testid="gallery-manual-col-dialog"
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/60 p-4"
      onClick={() => !saving && onClose()}
    >
      <div
        className="w-full max-w-sm rounded-xl border border-[var(--border)] bg-[var(--bg-panel)] p-4 shadow-[var(--shadow)]"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="mb-2 flex items-center justify-between">
          <h3 className="text-sm font-semibold">
            {mode === "create" ? "新建手动收藏集" : "重命名手动收藏集"}
          </h3>
          <button
            type="button"
            onClick={onClose}
            disabled={saving}
            className="text-[var(--text-faint)] hover:text-[var(--text)]"
          >
            <X size={16} />
          </button>
        </div>
        <p className="mb-3 text-xs text-[var(--text-muted)]">
          手动收藏集仅记录归属关系，绝不移动原图，也不会覆盖同名智能集合。
        </p>
        <input
          type="text"
          autoFocus
          data-testid="gallery-manual-col-input"
          value={name}
          onChange={(e) => setName(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter") void submit();
            else if (e.key === "Escape" && !saving) onClose();
          }}
          placeholder="例如：精选立绘 / 壁纸候选"
          className="w-full rounded-md border border-[var(--border)] bg-[var(--bg-app)] px-3 py-1.5 text-sm text-[var(--text)]"
        />
        {(localError || error) && (
          <p
            data-testid="gallery-manual-col-error"
            className="mt-2 text-xs text-[var(--danger)]"
          >
            {localError ?? error}
          </p>
        )}
        <div className="mt-4 flex justify-end gap-2">
          <button
            type="button"
            disabled={saving}
            onClick={onClose}
            className="rounded-md border border-[var(--border)] px-3 py-1.5 text-xs text-[var(--text-muted)] hover:bg-[var(--bg-hover)]"
          >
            取消
          </button>
          <button
            type="button"
            data-testid="gallery-manual-col-submit"
            disabled={saving}
            onClick={() => void submit()}
            className="v3-accent-btn rounded-md bg-[var(--accent-solid)] px-3 py-1.5 text-xs font-medium text-[color:var(--accent-fg,#fff)] hover:bg-[var(--accent-solid-hover)] disabled:opacity-50"
          >
            {saving ? "保存中…" : "确定"}
          </button>
        </div>
      </div>
    </div>
  );
}

function ManualCollectionDeleteDialog({
  collection,
  onClose,
  onConfirm,
}: {
  collection: CollectionDto;
  onClose: () => void;
  onConfirm: () => Promise<void>;
}) {
  const [busy, setBusy] = useState(false);
  return (
    <div
      role="dialog"
      aria-modal="true"
      data-testid="gallery-manual-col-delete-dialog"
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/60 p-4"
      onClick={() => !busy && onClose()}
    >
      <div
        className="w-full max-w-sm rounded-xl border border-[var(--border)] bg-[var(--bg-panel)] p-4 shadow-[var(--shadow)]"
        onClick={(e) => e.stopPropagation()}
      >
        <h3 className="text-sm font-semibold">
          删除手动收藏集「{collection.name}」？
        </h3>
        <p className="mt-2 text-xs leading-relaxed text-[var(--text-muted)]">
          仅删除手动收藏集名称与归属关系，
          <strong className="text-[var(--text)]">
            不会删除或移动任何磁盘原图
          </strong>
          ，也不会取消爱心收藏或普通保留。
        </p>
        <div className="mt-4 flex justify-end gap-2">
          <button
            type="button"
            disabled={busy}
            onClick={onClose}
            className="rounded-md border border-[var(--border)] px-3 py-1.5 text-xs text-[var(--text-muted)] hover:bg-[var(--bg-hover)]"
          >
            取消
          </button>
          <button
            type="button"
            data-testid="gallery-manual-col-delete-confirm"
            disabled={busy}
            onClick={() => {
              setBusy(true);
              void onConfirm().finally(() => setBusy(false));
            }}
            className="rounded-md bg-[var(--danger)] px-3 py-1.5 text-xs font-semibold text-white hover:opacity-90 disabled:opacity-50"
          >
            {busy ? "删除中…" : "确认删除集合"}
          </button>
        </div>
      </div>
    </div>
  );
}

function ManualCollectionAssignDialog({
  assetCount,
  collections,
  error,
  onClose,
  onCreateManual,
  onConfirm,
}: {
  assetCount: number;
  collections: CollectionDto[];
  error: string | null;
  onClose: () => void;
  onCreateManual: (name: string) => Promise<number>;
  onConfirm: (collectionIds: number[]) => Promise<void>;
}) {
  const [checkedIds, setCheckedIds] = useState<number[]>(() =>
    collections[0] ? [collections[0].id] : [],
  );
  const [newName, setNewName] = useState("");
  const [localError, setLocalError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const toggleId = (id: number) => {
    setCheckedIds((prev) =>
      prev.includes(id) ? prev.filter((x) => x !== id) : [...prev, id],
    );
  };

  const quickCreate = async () => {
    const trimmed = newName.trim();
    if (!trimmed) return;
    setBusy(true);
    setLocalError(null);
    try {
      const id = await onCreateManual(trimmed);
      setNewName("");
      if (id > 0) {
        setCheckedIds((prev) => (prev.includes(id) ? prev : [...prev, id]));
      }
    } catch (e) {
      setLocalError(String(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div
      role="dialog"
      aria-modal="true"
      data-testid="gallery-manual-assign-dialog"
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/60 p-4"
      onClick={() => !busy && onClose()}
    >
      <div
        className="w-full max-w-sm rounded-xl border border-[var(--border)] bg-[var(--bg-panel)] p-4 shadow-[var(--shadow)]"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="mb-2 flex items-center justify-between">
          <h3 className="text-sm font-semibold">
            将 {fmtCount(assetCount)} 张图片加入手动收藏集
          </h3>
          <button
            type="button"
            disabled={busy}
            onClick={onClose}
            className="text-[var(--text-faint)] hover:text-[var(--text)]"
          >
            <X size={16} />
          </button>
        </div>
        <p className="mb-3 text-xs text-[var(--text-muted)]">
          同一张图片可同时归属多个手动收藏集，仅记录数据库归属，不移动原图。
        </p>
        <div className="max-h-48 space-y-1 overflow-y-auto pr-1">
          {collections.length === 0 ? (
            <p className="py-2 text-xs text-[var(--text-faint)]">
              还没有手动收藏集，可在下方直接新建。
            </p>
          ) : (
            collections.map((c) => {
              const checked = checkedIds.includes(c.id);
              return (
                <button
                  key={c.id}
                  type="button"
                  role="checkbox"
                  aria-checked={checked}
                  data-testid="gallery-manual-assign-option"
                  data-collection-id={c.id}
                  onClick={() => toggleId(c.id)}
                  className={`flex w-full items-center gap-2 rounded-md border px-2.5 py-1.5 text-left text-xs transition-colors ${
                    checked
                      ? "border-[var(--accent)] bg-[var(--accent-soft)] text-[var(--accent)]"
                      : "border-[var(--border)] text-[var(--text)] hover:bg-[var(--bg-hover)]"
                  }`}
                >
                  <span
                    className={`flex h-4 w-4 shrink-0 items-center justify-center rounded border ${
                      checked
                        ? "border-[var(--accent)] bg-[var(--accent-solid)] text-[color:var(--accent-fg,#fff)]"
                        : "border-[var(--border-strong)] bg-[var(--bg-app)]"
                    }`}
                  >
                    {checked && <Check size={11} />}
                  </span>
                  <span className="min-w-0 flex-1 truncate">{c.name}</span>
                  <span className="shrink-0 tabular-nums text-[var(--text-faint)]">
                    {fmtCount(c.count)}
                  </span>
                </button>
              );
            })
          )}
        </div>
        <div className="mt-3 flex gap-1.5">
          <input
            type="text"
            value={newName}
            onChange={(e) => setNewName(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") void quickCreate();
            }}
            placeholder="快速新建手动收藏集…"
            className="min-w-0 flex-1 rounded-md border border-[var(--border)] bg-[var(--bg-app)] px-2.5 py-1 text-xs text-[var(--text)]"
          />
          <button
            type="button"
            disabled={busy || !newName.trim()}
            onClick={() => void quickCreate()}
            className="rounded-md border border-[var(--border)] px-2.5 py-1 text-xs text-[var(--text-muted)] hover:bg-[var(--bg-hover)] disabled:opacity-45"
          >
            新建
          </button>
        </div>
        {(localError || error) && (
          <p className="mt-2 text-xs text-[var(--danger)]">
            {localError ?? error}
          </p>
        )}
        <div className="mt-4 flex justify-end gap-2">
          <button
            type="button"
            disabled={busy}
            onClick={onClose}
            className="rounded-md border border-[var(--border)] px-3 py-1.5 text-xs text-[var(--text-muted)] hover:bg-[var(--bg-hover)]"
          >
            取消
          </button>
          <button
            type="button"
            data-testid="gallery-manual-assign-confirm"
            disabled={busy || checkedIds.length === 0}
            onClick={() => {
              setBusy(true);
              setLocalError(null);
              void onConfirm(checkedIds)
                .catch((e) => setLocalError(String(e)))
                .finally(() => setBusy(false));
            }}
            className="v3-accent-btn rounded-md bg-[var(--accent-solid)] px-3 py-1.5 text-xs font-medium text-[color:var(--accent-fg,#fff)] hover:bg-[var(--accent-solid-hover)] disabled:opacity-45"
          >
            {busy ? "加入中…" : `加入已选（${checkedIds.length}）`}
          </button>
        </div>
      </div>
    </div>
  );
}
