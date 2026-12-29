import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";
import {
  ArrowLeft,
  Bookmark,
  Check,
  ChevronLeft,
  ChevronRight,
  Eye,
  EyeOff,
  FolderHeart,
  Heart,
  Image as ImageIcon,
  Pause,
  Pencil,
  Play,
  Plus,
  Repeat,
  Shield,
  Shuffle,
  Sparkles,
  Trash2,
  X,
} from "lucide-react";
import SafeImg from "@/components/SafeImg";
import { thumbUrl, type AssetDto, type CollectionDto } from "@/lib/ipc";
import { displayName, fmtCount, fmtDims } from "@/lib/format";
import { useUiStore } from "@/stores/ui";
import {
  SLIDESHOW_SPEEDS,
  createSlideshowController,
  extractArtworkTitle,
  filterFavoriteOnly,
  pickNextSlideshowIndex,
  resolveHallKeyAction,
  type SlideshowMode,
  type SlideshowSpeedMs,
} from "./favoritesHallLogic";
import { useFavoritesHallStore } from "./favoritesHallStore";
import "./favorites-hall.css";

const IDLE_HIDE_MS = 3500;

export interface FavoritesHallProps {
  /** Navigate back to Gallery and switch filter to "已保留" so user can pick favorites. */
  onGoToKept?: () => void;
  /** Navigate back to Gallery showing all images. */
  onGoToGallery?: () => void;
  /** Reserved extension slot for Batch R3-C (V3-19) manual collection switcher / membership UI. */
  collectionSlot?: ReactNode;
  /** Optional custom titles keyed by asset ID (V3-18: absent/blank hides title region). */
  customTitles?: Readonly<Record<number, string>>;
}

export interface FavoritesHallViewProps extends FavoritesHallProps {
  open: boolean;
  items: readonly AssetDto[];
  activeId: number | null;
  collections?: readonly CollectionDto[];
  selectedCollectionId?: number | null;
  activeMembershipIds?: readonly number[];
  loading: boolean;
  toggling: boolean;
  error: string | null;
  privacy: boolean;
  onClose: () => void;
  onSelectActiveId: (id: number | null) => void;
  onToggleFavorite: (assetId: number) => void;
  onSelectCollection?: (id: number | null) => void;
  onCreateManualCollection?: (name: string) => Promise<number>;
  onRenameManualCollection?: (id: number, newName: string) => Promise<void>;
  onDeleteManualCollection?: (id: number) => Promise<void>;
  onToggleAssetMembership?: (collectionId: number, assetId: number) => void;
}

export default function FavoritesHall(props: FavoritesHallProps) {
  const open = useFavoritesHallStore((s) => s.open);
  const rawItems = useFavoritesHallStore((s) => s.items);
  const activeId = useFavoritesHallStore((s) => s.activeId);
  const collections = useFavoritesHallStore((s) => s.collections);
  const selectedCollectionId = useFavoritesHallStore(
    (s) => s.selectedCollectionId,
  );
  const activeMembershipIds = useFavoritesHallStore(
    (s) => s.activeMembershipIds,
  );
  const loading = useFavoritesHallStore((s) => s.loading);
  const toggling = useFavoritesHallStore((s) => s.toggling);
  const error = useFavoritesHallStore((s) => s.error);
  const closeHall = useFavoritesHallStore((s) => s.closeHall);
  const setActiveId = useFavoritesHallStore((s) => s.setActiveId);
  const toggleFavoriteInHall = useFavoritesHallStore(
    (s) => s.toggleFavoriteInHall,
  );
  const selectCollection = useFavoritesHallStore((s) => s.selectCollection);
  const createManualCollection = useFavoritesHallStore(
    (s) => s.createManualCollection,
  );
  const renameManualCollection = useFavoritesHallStore(
    (s) => s.renameManualCollection,
  );
  const deleteManualCollection = useFavoritesHallStore(
    (s) => s.deleteManualCollection,
  );
  const toggleAssetMembership = useFavoritesHallStore(
    (s) => s.toggleAssetMembership,
  );
  const privacy = useUiStore((s) => s.privacy);

  return (
    <FavoritesHallView
      {...props}
      open={open}
      items={rawItems}
      activeId={activeId}
      collections={collections}
      selectedCollectionId={selectedCollectionId}
      activeMembershipIds={activeMembershipIds}
      loading={loading}
      toggling={toggling}
      error={error}
      privacy={privacy}
      onClose={closeHall}
      onSelectActiveId={setActiveId}
      onToggleFavorite={(id) => void toggleFavoriteInHall(id)}
      onSelectCollection={(id) => void selectCollection(id)}
      onCreateManualCollection={createManualCollection}
      onRenameManualCollection={renameManualCollection}
      onDeleteManualCollection={deleteManualCollection}
      onToggleAssetMembership={(cid, aid) =>
        void toggleAssetMembership(cid, aid)
      }
    />
  );
}

export function FavoritesHallView({
  open,
  items: rawItems,
  activeId,
  collections = [],
  selectedCollectionId = null,
  activeMembershipIds = [],
  loading,
  toggling,
  error,
  privacy,
  onClose: closeHall,
  onSelectActiveId: setActiveId,
  onToggleFavorite: toggleFavoriteInHall,
  onSelectCollection,
  onCreateManualCollection,
  onRenameManualCollection,
  onDeleteManualCollection,
  onToggleAssetMembership,
  onGoToKept,
  onGoToGallery,
  collectionSlot,
  customTitles,
}: FavoritesHallViewProps) {

  // Defense-in-depth: strictly enforce favorite === 1 in the hall view.
  const items = useMemo(() => filterFavoriteOnly(rawItems), [rawItems]);

  const activeIndex = useMemo(() => {
    if (items.length === 0) return -1;
    if (activeId !== null) {
      const idx = items.findIndex((a) => a.id === activeId);
      if (idx >= 0) return idx;
    }
    return 0;
  }, [items, activeId]);

  const active = activeIndex >= 0 ? items[activeIndex] : null;
  const canNavigate = items.length > 1;

  const [chromeHidden, setChromeHidden] = useState(false);
  const [playing, setPlaying] = useState(false);
  const [playMode, setPlayMode] = useState<SlideshowMode>("sequential");
  const [speedMs, setSpeedMs] = useState<SlideshowSpeedMs>(4000);
  const [membershipOpen, setMembershipOpen] = useState(false);
  const [colDialog, setColDialog] = useState<
    | { mode: "create" }
    | { mode: "rename"; id: number; initialName: string }
    | null
  >(null);
  const [colNameInput, setColNameInput] = useState("");
  const [colDialogError, setColDialogError] = useState<string | null>(null);
  const [colBusy, setColBusy] = useState(false);
  const [deleteTarget, setDeleteTarget] = useState<CollectionDto | null>(null);
  const idleTimerRef = useRef<number | null>(null);
  const lastPointerRef = useRef<{ x: number; y: number } | null>(null);
  const activeIndexRef = useRef(activeIndex);
  activeIndexRef.current = activeIndex;
  const itemsRef = useRef(items);
  itemsRef.current = items;
  const subOverlayOpen = Boolean(colDialog || deleteTarget || membershipOpen);
  const subOverlayOpenRef = useRef(subOverlayOpen);
  subOverlayOpenRef.current = subOverlayOpen;

  const manualCollections = useMemo(
    () => collections.filter((c) => c.kind === "manual"),
    [collections],
  );
  const selectedCollection = useMemo(
    () =>
      selectedCollectionId !== null
        ? (manualCollections.find((c) => c.id === selectedCollectionId) ?? null)
        : null,
    [manualCollections, selectedCollectionId],
  );

  const clearIdleTimer = useCallback(() => {
    if (idleTimerRef.current !== null) {
      window.clearTimeout(idleTimerRef.current);
      idleTimerRef.current = null;
    }
  }, []);

  const scheduleIdleHide = useCallback(() => {
    clearIdleTimer();
    if (!open || itemsRef.current.length === 0 || subOverlayOpenRef.current)
      return;
    idleTimerRef.current = window.setTimeout(() => {
      idleTimerRef.current = null;
      if (!subOverlayOpenRef.current) setChromeHidden(true);
    }, IDLE_HIDE_MS);
  }, [clearIdleTimer, open]);

  const stopPlayback = useCallback(() => {
    setPlaying(false);
  }, []);

  const handleClose = useCallback(() => {
    setPlaying(false);
    setChromeHidden(false);
    clearIdleTimer();
    closeHall();
  }, [clearIdleTimer, closeHall]);

  // Reset transient hall UI when opening or closing, and auto-stop playback when <= 1 item.
  useEffect(() => {
    if (!open) {
      setPlaying(false);
      setChromeHidden(false);
      clearIdleTimer();
      return;
    }
    return () => {
      clearIdleTimer();
    };
  }, [open, clearIdleTimer]);

  useEffect(() => {
    if (!canNavigate && playing) {
      setPlaying(false);
    }
  }, [canNavigate, playing]);

  const stepRelative = useCallback(
    (delta: number) => {
      const list = itemsRef.current;
      if (list.length <= 1) return;
      const cur = activeIndexRef.current >= 0 ? activeIndexRef.current : 0;
      const next = (cur + delta + list.length) % list.length;
      const target = list[next];
      if (target) setActiveId(target.id);
    },
    [setActiveId],
  );

  // Automatic slideshow timer + blur/visibility auto-stop with guaranteed cleanup (V3-18).
  useEffect(() => {
    if (!open || !playing || items.length <= 1) return;
    const ctrl = createSlideshowController(
      {
        setIntervalFn: (fn, ms) => window.setInterval(fn, ms),
        clearIntervalFn: (id) => window.clearInterval(id),
        addBlurListener: (fn) => window.addEventListener("blur", fn),
        removeBlurListener: (fn) => window.removeEventListener("blur", fn),
        addVisibilityListener: (fn) =>
          document.addEventListener("visibilitychange", fn),
        removeVisibilityListener: (fn) =>
          document.removeEventListener("visibilitychange", fn),
        isHidden: () => document.hidden,
      },
      () => {
        const list = itemsRef.current;
        if (list.length <= 1) {
          setPlaying(false);
          return;
        }
        const nextIdx = pickNextSlideshowIndex(
          list.length,
          activeIndexRef.current,
          playMode,
        );
        const nextAsset = list[nextIdx];
        if (nextAsset) setActiveId(nextAsset.id);
      },
      () => setPlaying(false),
    );
    ctrl.start(speedMs);
    return () => {
      ctrl.dispose();
    };
  }, [open, playing, items.length, playMode, speedMs, setActiveId]);

  // Isolated keyboard controls inside Favorites Hall (never leak to Gallery / Screening).
  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      const el = document.activeElement as HTMLElement | null;
      const tag = el?.tagName;
      const typing =
        tag === "INPUT" ||
        tag === "TEXTAREA" ||
        tag === "SELECT" ||
        !!el?.isContentEditable;

      const action = resolveHallKeyAction({
        key: e.key,
        ctrlKey: e.ctrlKey,
        metaKey: e.metaKey,
        altKey: e.altKey,
        typing,
        itemCount: itemsRef.current.length,
      });
      if (!action) {
        // Still block Space when <= 1 item so it never leaks to Gallery/Screening.
        if (!typing && !e.ctrlKey && !e.metaKey && !e.altKey && e.key === " ") {
          e.preventDefault();
          e.stopPropagation();
        }
        return;
      }

      e.preventDefault();
      e.stopPropagation();
      if (action === "close") {
        if (deleteTarget) {
          setDeleteTarget(null);
        } else if (colDialog) {
          setColDialog(null);
          setColDialogError(null);
        } else if (membershipOpen) {
          setMembershipOpen(false);
        } else {
          handleClose();
        }
      } else if (subOverlayOpenRef.current) {
        return;
      } else if (action === "toggle_chrome") {
        clearIdleTimer();
        setChromeHidden((prev) => !prev);
      } else if (action === "toggle_play") {
        setPlaying((p) => !p);
      } else if (action === "prev") {
        stepRelative(-1);
      } else if (action === "next") {
        stepRelative(1);
      } else if (action === "toggle_favorite") {
        const cur = itemsRef.current[activeIndexRef.current];
        if (cur) void toggleFavoriteInHall(cur.id);
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [
    open,
    deleteTarget,
    colDialog,
    membershipOpen,
    handleClose,
    clearIdleTimer,
    stepRelative,
    toggleFavoriteInHall,
  ]);

  const handlePointerMove = (e: React.PointerEvent<HTMLDivElement>) => {
    const prev = lastPointerRef.current;
    lastPointerRef.current = { x: e.clientX, y: e.clientY };
    if (prev && Math.hypot(e.clientX - prev.x, e.clientY - prev.y) < 4) {
      return;
    }
    if (chromeHidden) setChromeHidden(false);
    if (items.length > 0) {
      scheduleIdleHide();
    }
  };

  if (!open) return null;

  const customTitle = privacy ? null : extractArtworkTitle(active, customTitles);
  const activeHash = active?.content_hash ?? null;
  const backdropUrl = activeHash ? thumbUrl(activeHash, 1280) : null;

  return (
    <div
      role="dialog"
      aria-modal="true"
      aria-label="精品收藏馆"
      data-testid="favorites-hall"
      data-v3-favorites="true"
      data-privacy={privacy ? "true" : "false"}
      data-chrome-hidden={chromeHidden ? "true" : "false"}
      data-playing={playing ? "true" : "false"}
      data-play-mode={playMode}
      onPointerMove={handlePointerMove}
      className="fixed inset-0 z-50 flex flex-col overflow-hidden select-none"
    >
      {/* Low-saturation softened ambient backdrop */}
      {backdropUrl && (
        <div
          aria-hidden="true"
          data-testid="hall-backdrop"
          className="v3-hall-backdrop pointer-events-none absolute inset-[-36px]"
          style={{ backgroundImage: `url(${backdropUrl})` }}
        />
      )}
      <div
        aria-hidden="true"
        className="v3-hall-scrim pointer-events-none absolute inset-0"
      />

      {/* Top control bar */}
      <header
        data-testid="hall-topbar"
        className="v3-hall-chrome v3-hall-bar relative z-20 flex h-12 shrink-0 items-center gap-2 border-b border-[var(--border)] px-4"
      >
        <button
          type="button"
          data-testid="hall-close-btn"
          onClick={handleClose}
          className="flex shrink-0 items-center gap-1.5 whitespace-nowrap rounded-md border border-[var(--border)] bg-[var(--bg-panel)] px-2.5 py-1 text-xs font-medium text-[var(--text)] hover:bg-[var(--bg-hover)]"
        >
          <ArrowLeft size={13} />
          返回图库
        </button>

        <div className="flex min-w-0 items-center gap-2">
          <span className="flex shrink-0 items-center gap-1 text-xs font-semibold text-[var(--accent)]">
            <Sparkles size={13} />
            精品收藏馆
          </span>
          <span
            data-testid="hall-count"
            className="shrink-0 text-xs tabular-nums text-[var(--text-muted)]"
          >
            {items.length > 0
              ? `${activeIndex + 1} / ${fmtCount(items.length)} 张`
              : "0 张"}
          </span>
        </div>

        {/* Batch R3-C (V3-19) manual collections switcher & CRUD */}
        <div
          data-testid="hall-collection-slot"
          className="flex min-w-0 flex-1 items-center gap-1 overflow-x-auto"
        >
          {collectionSlot ?? (
            <>
              <button
                type="button"
                data-testid="hall-col-all"
                aria-pressed={selectedCollectionId === null}
                onClick={() => {
                  setMembershipOpen(false);
                  onSelectCollection?.(null);
                }}
                className={`shrink-0 whitespace-nowrap rounded-full border px-2.5 py-0.5 text-[11px] font-medium transition-colors ${
                  selectedCollectionId === null
                    ? "border-[var(--accent)] bg-[var(--accent-soft)] text-[var(--accent)]"
                    : "border-[var(--border)] bg-[var(--bg-elevated)] text-[var(--text-muted)] hover:text-[var(--text)]"
                }`}
              >
                全部收藏
              </button>
              {manualCollections.map((c) => {
                const isSel = selectedCollectionId === c.id;
                const favCnt = c.favorite_count ?? c.count;
                return (
                  <button
                    key={c.id}
                    type="button"
                    data-testid="hall-col-chip"
                    data-collection-id={c.id}
                    aria-pressed={isSel}
                    title={`手动收藏集「${c.name}」（带爱心 ${favCnt} 张 / 总归属 ${c.count} 张）`}
                    onClick={() => {
                      setMembershipOpen(false);
                      onSelectCollection?.(c.id);
                    }}
                    className={`flex shrink-0 items-center gap-1 whitespace-nowrap rounded-full border px-2.5 py-0.5 text-[11px] font-medium transition-colors ${
                      isSel
                        ? "border-[var(--accent)] bg-[var(--accent-soft)] text-[var(--accent)]"
                        : "border-[var(--border)] bg-[var(--bg-elevated)] text-[var(--text-muted)] hover:text-[var(--text)]"
                    }`}
                  >
                    <span className="max-w-[110px] truncate">{c.name}</span>
                    <span className="tabular-nums opacity-80">{favCnt}</span>
                  </button>
                );
              })}
              {selectedCollection && onRenameManualCollection && (
                <button
                  type="button"
                  data-testid="hall-col-rename-btn"
                  title={`重命名手动收藏集「${selectedCollection.name}」`}
                  onClick={() => {
                    setColDialog({
                      mode: "rename",
                      id: selectedCollection.id,
                      initialName: selectedCollection.name,
                    });
                    setColNameInput(selectedCollection.name);
                    setColDialogError(null);
                  }}
                  className="flex h-6 w-6 shrink-0 items-center justify-center rounded-full border border-[var(--border)] bg-[var(--bg-panel)] text-[var(--text-muted)] hover:bg-[var(--bg-hover)] hover:text-[var(--text)]"
                >
                  <Pencil size={11} />
                </button>
              )}
              {selectedCollection && onDeleteManualCollection && (
                <button
                  type="button"
                  data-testid="hall-col-delete-btn"
                  title={`删除手动收藏集「${selectedCollection.name}」（不删原图）`}
                  onClick={() => setDeleteTarget(selectedCollection)}
                  className="flex h-6 w-6 shrink-0 items-center justify-center rounded-full border border-[var(--border)] bg-[var(--bg-panel)] text-[var(--text-muted)] hover:bg-[var(--bg-hover)] hover:text-[var(--danger)]"
                >
                  <Trash2 size={11} />
                </button>
              )}
              {onCreateManualCollection && (
                <button
                  type="button"
                  data-testid="hall-col-create-btn"
                  title="新建手动收藏集"
                  onClick={() => {
                    setColDialog({ mode: "create" });
                    setColNameInput("");
                    setColDialogError(null);
                  }}
                  className="flex shrink-0 items-center gap-0.5 whitespace-nowrap rounded-full border border-dashed border-[var(--border-strong)] px-2 py-0.5 text-[11px] font-medium text-[var(--text-muted)] hover:border-[var(--accent)] hover:text-[var(--accent)]"
                >
                  <Plus size={11} />
                  新建集
                </button>
              )}
            </>
          )}
        </div>

        <div className="ml-auto flex shrink-0 items-center gap-1.5">
          {privacy && (
            <span
              data-testid="hall-privacy-badge"
              className="flex shrink-0 items-center gap-1 whitespace-nowrap rounded-md border border-[var(--border)] bg-[var(--bg-elevated)] px-2 py-1 text-[11px] font-medium text-[var(--text-muted)]"
            >
              <Shield size={12} />
              隐私保护已开启
            </span>
          )}

          {active && onToggleAssetMembership && (
            <div className="relative">
              <button
                type="button"
                data-testid="hall-membership-btn"
                aria-expanded={membershipOpen}
                disabled={toggling}
                onClick={() => setMembershipOpen((v) => !v)}
                title="管理当前图片所属手动收藏集（可同时归属多个集合）"
                className={`flex shrink-0 items-center gap-1 whitespace-nowrap rounded-md border px-2.5 py-1 text-xs font-medium transition-colors disabled:opacity-45 ${
                  activeMembershipIds.length > 0
                    ? "border-[var(--accent)] bg-[var(--accent-soft)] text-[var(--accent)]"
                    : "border-[var(--border)] bg-[var(--bg-panel)] text-[var(--text)] hover:bg-[var(--bg-hover)]"
                }`}
              >
                <FolderHeart size={13} />
                归属集
                {activeMembershipIds.length > 0 && (
                  <span className="tabular-nums">
                    ({activeMembershipIds.length})
                  </span>
                )}
              </button>
              {membershipOpen && (
                <div
                  data-testid="hall-membership-popover"
                  className="absolute right-0 top-full z-40 mt-1.5 w-60 rounded-xl border border-[var(--border)] bg-[var(--bg-panel)] p-2.5 shadow-xl"
                >
                  <div className="mb-1.5 flex items-center justify-between">
                    <span className="text-xs font-semibold text-[var(--text)]">
                      所属手动收藏集
                    </span>
                    <button
                      type="button"
                      aria-label="关闭归属集合面板"
                      onClick={() => setMembershipOpen(false)}
                      className="text-[var(--text-faint)] hover:text-[var(--text)]"
                    >
                      <X size={13} />
                    </button>
                  </div>
                  {manualCollections.length === 0 ? (
                    <p className="py-2 text-xs text-[var(--text-muted)]">
                      还没有手动收藏集，可先新建一个。
                    </p>
                  ) : (
                    <div className="flex max-h-52 flex-col gap-1 overflow-y-auto">
                      {manualCollections.map((c) => {
                        const checked = activeMembershipIds.includes(c.id);
                        return (
                          <button
                            key={c.id}
                            type="button"
                            role="checkbox"
                            aria-checked={checked}
                            data-testid="hall-membership-item"
                            data-collection-id={c.id}
                            disabled={toggling}
                            onClick={() => onToggleAssetMembership(c.id, active.id)}
                            className={`flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-xs transition-colors ${
                              checked
                                ? "bg-[var(--accent-soft)] text-[var(--accent)]"
                                : "text-[var(--text)] hover:bg-[var(--bg-hover)]"
                            }`}
                          >
                            <span
                              className={`flex h-4 w-4 shrink-0 items-center justify-center rounded border ${
                                checked
                                  ? "border-[var(--accent)] bg-[var(--accent-solid)] text-[color:var(--accent-fg,#112620)]"
                                  : "border-[var(--border-strong)] bg-[var(--bg-app)]"
                              }`}
                            >
                              {checked && <Check size={11} />}
                            </span>
                            <span className="min-w-0 flex-1 truncate">
                              {c.name}
                            </span>
                            <span className="shrink-0 text-[11px] tabular-nums text-[var(--text-muted)]">
                              {c.favorite_count ?? c.count}
                            </span>
                          </button>
                        );
                      })}
                    </div>
                  )}
                  {onCreateManualCollection && (
                    <button
                      type="button"
                      onClick={() => {
                        setMembershipOpen(false);
                        setColDialog({ mode: "create" });
                        setColNameInput("");
                        setColDialogError(null);
                      }}
                      className="mt-2 flex w-full items-center justify-center gap-1 rounded-md border border-dashed border-[var(--border-strong)] px-2 py-1 text-xs text-[var(--text-muted)] hover:border-[var(--accent)] hover:text-[var(--accent)]"
                    >
                      <Plus size={12} />
                      新建手动收藏集
                    </button>
                  )}
                </div>
              )}
            </div>
          )}

          {active && (
            <button
              type="button"
              data-testid="hall-unfavorite-btn"
              disabled={toggling}
              onClick={() => void toggleFavoriteInHall(active.id)}
              title="取消爱心收藏（仅取消收藏，不删除原图、不撤销普通保留，快捷键 F）"
              className="flex shrink-0 items-center gap-1 whitespace-nowrap rounded-md border border-[var(--border)] bg-[var(--bg-panel)] px-2.5 py-1 text-xs font-medium text-[var(--text)] hover:bg-[var(--bg-hover)] disabled:cursor-not-allowed disabled:opacity-45"
            >
              <Heart
                size={13}
                className="fill-current text-[var(--v3-heart)]"
              />
              取消收藏
            </button>
          )}

          {items.length > 0 && (
            <button
              type="button"
              data-testid="hall-immersive-btn"
              aria-pressed={chromeHidden}
              onClick={() => {
                clearIdleTimer();
                setChromeHidden((v) => !v);
              }}
              title="切换沉浸视图（隐藏/显示控制栏，快捷键 H）"
              className="flex shrink-0 items-center gap-1 whitespace-nowrap rounded-md border border-[var(--border)] bg-[var(--bg-panel)] px-2.5 py-1 text-xs font-medium text-[var(--text)] hover:bg-[var(--bg-hover)]"
            >
              {chromeHidden ? <Eye size={13} /> : <EyeOff size={13} />}
              沉浸 (H)
            </button>
          )}
        </div>
      </header>

      {error && (
        <div
          data-testid="hall-error"
          className="relative z-20 border-b border-[var(--danger)] bg-[var(--bg-panel)] px-4 py-1.5 text-xs text-[var(--danger)]"
        >
          {error}
        </div>
      )}

      {/* Main artwork stage */}
      <main
        data-testid="hall-stage"
        onClick={() => {
          if (chromeHidden) setChromeHidden(false);
        }}
        className="relative z-10 flex min-h-0 flex-1 items-center justify-center px-4 py-3"
      >
        {loading && items.length === 0 ? (
          <div className="text-sm text-[var(--text-muted)]">正在加载收藏馆…</div>
        ) : items.length === 0 ? (
          <div
            data-testid="hall-empty-state"
            className="flex max-w-md flex-col items-center rounded-2xl border border-[var(--border)] bg-[var(--bg-panel)] px-8 py-8 text-center shadow-lg"
          >
            <div className="mb-3 flex h-12 w-12 items-center justify-center rounded-full bg-[var(--accent-soft)] text-[var(--accent)]">
              <Heart size={22} />
            </div>
            <h2 className="text-base font-semibold text-[var(--text)]">
              {selectedCollection
                ? `「${selectedCollection.name}」暂无带爱心的图片`
                : "收藏馆还是空的"}
            </h2>
            <p className="mt-2 text-xs leading-relaxed text-[var(--text-muted)]">
              {selectedCollection
                ? "收藏馆默认仅展示该集合内已点亮爱心的图片；若此前取消了爱心，成员归属仍保留在图库中，重新点亮爱心即可自动恢复。"
                : "收藏馆仅展示主动点亮爱心的精选图片，不会混入普通保留图片。你可以在「已保留」或图库中为最喜欢的图片点亮爱心。"}
            </p>
            <div className="mt-5 flex flex-wrap items-center justify-center gap-2.5">
              {selectedCollection && onSelectCollection && (
                <button
                  type="button"
                  data-testid="hall-back-all-favs-btn"
                  onClick={() => onSelectCollection(null)}
                  className="v3-accent-btn flex items-center gap-1.5 rounded-md bg-[var(--accent-solid)] px-3.5 py-2 text-xs font-semibold text-[color:var(--accent-fg,#fff)] hover:bg-[var(--accent-solid-hover)]"
                >
                  <Sparkles size={14} />
                  查看全部收藏
                </button>
              )}
              <button
                type="button"
                data-testid="hall-go-kept-btn"
                onClick={() => {
                  handleClose();
                  onGoToKept?.();
                }}
                className={
                  selectedCollection
                    ? "flex items-center gap-1.5 rounded-md border border-[var(--border)] bg-[var(--bg-elevated)] px-3.5 py-2 text-xs font-medium text-[var(--text)] hover:bg-[var(--bg-hover)]"
                    : "v3-accent-btn flex items-center gap-1.5 rounded-md bg-[var(--accent-solid)] px-3.5 py-2 text-xs font-semibold text-[color:var(--accent-fg,#fff)] hover:bg-[var(--accent-solid-hover)]"
                }
              >
                <Bookmark size={14} />
                去已保留里挑爱心
              </button>
              <button
                type="button"
                data-testid="hall-go-gallery-btn"
                onClick={() => {
                  handleClose();
                  onGoToGallery?.();
                }}
                className="flex items-center gap-1.5 rounded-md border border-[var(--border)] bg-[var(--bg-elevated)] px-3.5 py-2 text-xs font-medium text-[var(--text)] hover:bg-[var(--bg-hover)]"
              >
                <ArrowLeft size={14} />
                返回图库
              </button>
            </div>
          </div>
        ) : (
          <>
            <button
              type="button"
              data-testid="hall-prev-btn"
              aria-label="上一张"
              disabled={!canNavigate}
              onClick={(e) => {
                e.stopPropagation();
                stepRelative(-1);
              }}
              className="v3-hall-chrome absolute left-4 top-1/2 z-20 flex h-10 w-10 -translate-y-1/2 items-center justify-center rounded-full border border-[var(--border)] bg-[var(--bg-panel)] text-[var(--text)] shadow-md hover:bg-[var(--bg-hover)] disabled:cursor-not-allowed disabled:opacity-35"
            >
              <ChevronLeft size={20} />
            </button>

            <div className="relative flex h-full w-full max-w-[calc(100%-112px)] flex-col items-center justify-center gap-2">
              {active && activeHash ? (
                <SafeImg
                  key={active.id}
                  data-testid="hall-main-img"
                  data-asset-id={active.id}
                  src={thumbUrl(activeHash, 1280)}
                  alt={privacy ? "隐私保护已开启" : displayName(active.filename)}
                  className="v3-hall-main-img max-h-full max-w-full rounded-xl object-contain shadow-[0_18px_48px_rgba(0,0,0,0.45)]"
                />
              ) : (
                <div className="flex h-48 w-48 items-center justify-center rounded-xl border border-[var(--border)] bg-[var(--bg-panel)] text-[var(--text-faint)]">
                  <ImageIcon size={32} />
                </div>
              )}

              {/* V3-18: Only render title region when an explicit custom title exists */}
              {customTitle !== null && (
                <h1
                  data-testid="hall-title-block"
                  title={customTitle}
                  className="v3-hall-title v3-hall-chrome max-w-[78%] truncate text-center text-[28px] font-semibold leading-tight text-[var(--text)]"
                >
                  {customTitle}
                </h1>
              )}
            </div>

            <button
              type="button"
              data-testid="hall-next-btn"
              aria-label="下一张"
              disabled={!canNavigate}
              onClick={(e) => {
                e.stopPropagation();
                stepRelative(1);
              }}
              className="v3-hall-chrome absolute right-4 top-1/2 z-20 flex h-10 w-10 -translate-y-1/2 items-center justify-center rounded-full border border-[var(--border)] bg-[var(--bg-panel)] text-[var(--text)] shadow-md hover:bg-[var(--bg-hover)] disabled:cursor-not-allowed disabled:opacity-35"
            >
              <ChevronRight size={20} />
            </button>
          </>
        )}
      </main>

      {/* Bottom playback bar & filmstrip rail */}
      {items.length > 0 && active && (
        <footer
          data-testid="hall-bottom-dock"
          className="v3-hall-chrome v3-hall-bar relative z-20 flex shrink-0 flex-col gap-2 border-t border-[var(--border)] px-4 py-2.5"
        >
          <div className="flex flex-wrap items-center gap-2">
            <button
              type="button"
              data-testid="hall-play-toggle"
              disabled={!canNavigate}
              onClick={() => {
                if (!canNavigate) return;
                setPlaying((p) => !p);
              }}
              title={
                canNavigate
                  ? "播放或暂停自动放映（快捷键 Space）"
                  : "仅 1 张收藏图时无法放映"
              }
              className="v3-accent-btn flex shrink-0 items-center gap-1.5 whitespace-nowrap rounded-md bg-[var(--accent-solid)] px-3 py-1 text-xs font-semibold text-[color:var(--accent-fg,#fff)] hover:bg-[var(--accent-solid-hover)] disabled:cursor-not-allowed disabled:opacity-45"
            >
              {playing ? <Pause size={13} /> : <Play size={13} />}
              {playing ? "暂停放映" : "开始放映"}
            </button>

            <div
              role="group"
              aria-label="放映顺序"
              className="flex shrink-0 items-center rounded-md border border-[var(--border)] bg-[var(--bg-app)] p-0.5"
            >
              <button
                type="button"
                data-testid="hall-mode-sequential"
                aria-pressed={playMode === "sequential"}
                disabled={!canNavigate}
                onClick={() => setPlayMode("sequential")}
                className={`flex items-center gap-1 whitespace-nowrap rounded px-2 py-0.5 text-xs transition-colors disabled:opacity-45 ${
                  playMode === "sequential"
                    ? "bg-[var(--accent-soft)] font-semibold text-[var(--accent)]"
                    : "text-[var(--text-muted)] hover:text-[var(--text)]"
                }`}
              >
                <Repeat size={12} />
                顺序
              </button>
              <button
                type="button"
                data-testid="hall-mode-random"
                aria-pressed={playMode === "random"}
                disabled={!canNavigate}
                onClick={() => setPlayMode("random")}
                className={`flex items-center gap-1 whitespace-nowrap rounded px-2 py-0.5 text-xs transition-colors disabled:opacity-45 ${
                  playMode === "random"
                    ? "bg-[var(--accent-soft)] font-semibold text-[var(--accent)]"
                    : "text-[var(--text-muted)] hover:text-[var(--text)]"
                }`}
              >
                <Shuffle size={12} />
                随机
              </button>
            </div>

            <label className="flex shrink-0 items-center gap-1.5 text-xs text-[var(--text-muted)]">
              <span>间隔</span>
              <select
                data-testid="hall-speed-select"
                aria-label="放映速度"
                disabled={!canNavigate}
                value={speedMs}
                onChange={(e) =>
                  setSpeedMs(Number(e.target.value) as SlideshowSpeedMs)
                }
                className="rounded-md border border-[var(--border)] bg-[var(--bg-panel)] px-2 py-0.5 text-xs text-[var(--text)] disabled:opacity-45"
              >
                {SLIDESHOW_SPEEDS.map((ms) => (
                  <option key={ms} value={ms}>
                    {ms / 1000} 秒
                  </option>
                ))}
              </select>
            </label>

            <span
              data-testid="hall-meta-caption"
              className="ml-auto min-w-0 truncate text-xs tabular-nums text-[var(--text-muted)]"
            >
              {privacy
                ? "隐私保护已开启 · 已隐藏人物与文件名"
                : `${displayName(active.folder)} · ${fmtDims(active.width, active.height)}`}
            </span>
          </div>

          <div
            data-testid="hall-filmstrip"
            className="flex items-center gap-1.5 overflow-x-auto pb-0.5"
          >
            {items.map((item) => {
              const isCur = item.id === active.id;
              return (
                <button
                  key={item.id}
                  type="button"
                  data-testid="hall-film-item"
                  data-asset-id={item.id}
                  aria-current={isCur ? "true" : undefined}
                  aria-label={privacy ? "隐私模式图片" : displayName(item.filename)}
                  onClick={() => {
                    stopPlayback();
                    setActiveId(item.id);
                  }}
                  className={`relative h-12 w-12 shrink-0 overflow-hidden rounded-md border bg-[var(--bg-hover)] transition-transform ${
                    isCur
                      ? "border-[var(--accent)] ring-2 ring-[var(--accent)]"
                      : "border-[var(--border)] opacity-80 hover:opacity-100"
                  }`}
                >
                  {item.content_hash ? (
                    <SafeImg
                      src={thumbUrl(item.content_hash, 320)}
                      alt={privacy ? "隐私保护" : displayName(item.filename)}
                      loading="lazy"
                      className="v3-hall-film-img h-full w-full object-cover"
                    />
                  ) : (
                    <div className="flex h-full w-full items-center justify-center text-[var(--text-faint)]">
                      <ImageIcon size={14} />
                    </div>
                  )}
                </button>
              );
            })}
          </div>
        </footer>
      )}
      {/* Create / Rename Manual Collection Dialog */}
      {colDialog && (
        <div
          data-testid="hall-manual-col-dialog"
          className="fixed inset-0 z-50 flex items-center justify-center bg-black/60 p-4"
          onClick={() => {
            if (!colBusy) {
              setColDialog(null);
              setColDialogError(null);
            }
          }}
        >
          <form
            onClick={(e) => e.stopPropagation()}
            onSubmit={(e) => {
              e.preventDefault();
              const trimmed = colNameInput.trim();
              if (!trimmed) {
                setColDialogError("收藏集名称不能为空");
                return;
              }
              setColBusy(true);
              setColDialogError(null);
              const run =
                colDialog.mode === "create"
                  ? onCreateManualCollection?.(trimmed).then(() => undefined)
                  : onRenameManualCollection?.(colDialog.id, trimmed);
              void Promise.resolve(run)
                .then(() => {
                  setColDialog(null);
                  setColNameInput("");
                })
                .catch((err) => {
                  setColDialogError(String(err));
                })
                .finally(() => setColBusy(false));
            }}
            className="w-full max-w-sm rounded-xl border border-[var(--border)] bg-[var(--bg-panel)] p-4 shadow-xl"
          >
            <h3 className="text-sm font-semibold text-[var(--text)]">
              {colDialog.mode === "create"
                ? "新建手动收藏集"
                : "重命名手动收藏集"}
            </h3>
            <p className="mt-1 text-xs text-[var(--text-muted)]">
              手动收藏集仅记录归属关系，绝不移动或修改原图，也不会覆盖同名智能集合。
            </p>
            <input
              type="text"
              autoFocus
              data-testid="hall-manual-col-input"
              value={colNameInput}
              onChange={(e) => setColNameInput(e.target.value)}
              placeholder="例如：精选立绘 / 壁纸候选"
              className="mt-3 w-full rounded-md border border-[var(--border)] bg-[var(--bg-app)] px-3 py-1.5 text-sm text-[var(--text)]"
            />
            {colDialogError && (
              <p
                data-testid="hall-manual-col-error"
                className="mt-2 text-xs text-[var(--danger)]"
              >
                {colDialogError}
              </p>
            )}
            <div className="mt-4 flex justify-end gap-2">
              <button
                type="button"
                disabled={colBusy}
                onClick={() => {
                  setColDialog(null);
                  setColDialogError(null);
                }}
                className="rounded-md border border-[var(--border)] px-3 py-1.5 text-xs text-[var(--text-muted)] hover:bg-[var(--bg-hover)]"
              >
                取消
              </button>
              <button
                type="submit"
                data-testid="hall-manual-col-submit"
                disabled={colBusy}
                className="v3-accent-btn rounded-md bg-[var(--accent-solid)] px-3 py-1.5 text-xs font-semibold text-[color:var(--accent-fg,#fff)] hover:bg-[var(--accent-solid-hover)] disabled:opacity-45"
              >
                {colBusy ? "保存中…" : "确定"}
              </button>
            </div>
          </form>
        </div>
      )}

      {/* Delete Manual Collection Confirmation Dialog */}
      {deleteTarget && (
        <div
          data-testid="hall-manual-col-delete-dialog"
          className="fixed inset-0 z-50 flex items-center justify-center bg-black/60 p-4"
          onClick={() => !colBusy && setDeleteTarget(null)}
        >
          <div
            onClick={(e) => e.stopPropagation()}
            className="w-full max-w-sm rounded-xl border border-[var(--border)] bg-[var(--bg-panel)] p-4 shadow-xl"
          >
            <h3 className="text-sm font-semibold text-[var(--text)]">
              删除手动收藏集「{deleteTarget.name}」？
            </h3>
            <p className="mt-2 text-xs leading-relaxed text-[var(--text-muted)]">
              此操作仅删除集合名称与归属关系，
              <strong className="text-[var(--text)]">
                不会删除或移动任何磁盘原图
              </strong>
              ，也不会取消爱心收藏或普通保留。
            </p>
            <div className="mt-4 flex justify-end gap-2">
              <button
                type="button"
                disabled={colBusy}
                onClick={() => setDeleteTarget(null)}
                className="rounded-md border border-[var(--border)] px-3 py-1.5 text-xs text-[var(--text-muted)] hover:bg-[var(--bg-hover)]"
              >
                取消
              </button>
              <button
                type="button"
                data-testid="hall-manual-col-delete-confirm"
                disabled={colBusy}
                onClick={() => {
                  setColBusy(true);
                  void Promise.resolve(
                    onDeleteManualCollection?.(deleteTarget.id),
                  )
                    .then(() => setDeleteTarget(null))
                    .finally(() => setColBusy(false));
                }}
                className="rounded-md bg-[var(--danger)] px-3 py-1.5 text-xs font-semibold text-white hover:opacity-90 disabled:opacity-45"
              >
                {colBusy ? "删除中…" : "确认删除集合"}
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
