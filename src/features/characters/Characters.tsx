import Lightbox from "@/features/lightbox/Lightbox";
import CharacterPicker from "@/components/CharacterPicker";
import { requestConfirm } from "@/components/ConfirmDialog";
import {
  lazy,
  Suspense,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import {
  ArrowLeft,
  FolderOpen,
  Image as ImageIcon,
  RefreshCw,
  Search,
  Star,
  Trash2,
  Users,
  X,
} from "lucide-react";
import {
  revealInExplorer,
  screeningDraftsSummary,
  thumbUrl,
  type AssetDto,
  type CharacterDto,
} from "@/lib/ipc";
import { displayName, fmtCount } from "@/lib/format";
import SafeImg from "@/components/SafeImg";
import CoverImage from "@/components/CoverImage";
import AssetContextMenu, {
  type ContextMenuEntry,
} from "@/components/AssetContextMenu";
import TrashConfirmDialog from "@/components/TrashConfirmDialog";
import { useCharactersStore } from "./charactersStore";
import { CoverFramingBar } from "./CoverFramingControls";
import { useCoverFramingStore } from "./coverFramingStore";
import "./characters-v3.css";

const useIsomorphicLayoutEffect =
  typeof window !== "undefined" ? useLayoutEffect : useEffect;

const ScreeningView = lazy(() => import("./ScreeningView"));

export default function Characters() {
  const {
    characters,
    unnamed,
    detail,
    detailAssets,
    detailTotal,
    detailName,
    wallScrollTop,
    loading,
    error,
    load,
    setWallScrollTop,
    openDetail,
    loadMoreDetail,
    closeDetail,
    update,
    setCover,
    trashAsset,
    rename,
    merge,
    undoLast,
    toast,
    dismissToast,
    create,
    remove,
    clearError,
  } = useCharactersStore();

  const [query, setQuery] = useState("");
  const [editOpen, setEditOpen] = useState(false);
  const [createOpen, setCreateOpen] = useState(false);
  const [screening, setScreening] = useState(false);
  const wallScrollRef = useRef<HTMLDivElement | null>(null);
  const wallScrollLiveRef = useRef(wallScrollTop ?? 0);
  wallScrollLiveRef.current = wallScrollTop ?? 0;

  useEffect(() => {
    void load();
    return () => {
      closeDetail();
      clearError();
    };
  }, [load, closeDetail, clearError]);

  useEffect(() => {
    if (!detailName) setScreening(false);
  }, [detailName]);

  // Restore character wall scrollTop precisely after returning from detail/screening (V3-16).
  useIsomorphicLayoutEffect(() => {
    if (detailName && detail) return;
    const el = wallScrollRef.current;
    const target = wallScrollTop ?? 0;
    if (!el || target <= 0) return;
    const apply = () => {
      const maxScroll = Math.max(0, el.scrollHeight - el.clientHeight);
      el.scrollTop = Math.min(target, maxScroll);
    };
    apply();
    const raf = window.requestAnimationFrame(apply);
    return () => window.cancelAnimationFrame(raf);
  }, [detailName, detail, characters.length, wallScrollTop]);

  const enterCharacterDetail = (name: string) => {
    const curScroll = wallScrollRef.current?.scrollTop ?? wallScrollLiveRef.current;
    setWallScrollTop?.(curScroll);
    void openDetail(name);
  };

  if (detailName && detail) {
    if (screening) {
      return (
        <Suspense
          fallback={
            <div className="flex h-full items-center justify-center text-sm text-[var(--text-muted)]">
              正在打开筛图…
            </div>
          }
        >
          <ScreeningView
            character={detail.name}
            characters={characters}
            onSwitchCharacter={(nextChar) => {
              void useCharactersStore.getState().openDetail(nextChar);
            }}
            onExit={() => {
              setScreening(false);
              void useCharactersStore.getState().openDetail(detail.name);
            }}
          />
        </Suspense>
      );
    }
    return (
      <div data-v3-characters="true" className="relative flex h-full flex-col">
        <DetailView
          detail={detail}
          assets={detailAssets}
          assetsTotal={detailTotal}
          onLoadMore={() => void loadMoreDetail()}
          characters={characters}
          error={error}
          onClearError={clearError}
          onBack={closeDetail}
          onStartScreening={() => setScreening(true)}
          onEdit={() => setEditOpen(true)}
          onSetCover={(id) => {
            const name = detail.name;
            const oldHash = detail.cover_hash;
            void setCover(name, id).then(async () => {
              const nextHash = useCharactersStore.getState().detail?.cover_hash;
              if (oldHash && nextHash && oldHash !== nextHash) {
                await useCoverFramingStore.getState().clear(name).catch(() => {});
              }
            });
          }}
          onTrashAsset={(id) => void trashAsset?.(id)}
          editOpen={editOpen}
          onCloseEdit={() => setEditOpen(false)}
          onSave={async (displayName, source, author, rating, note) => {
            await update(detail.name, displayName, source, author, rating, note);
            setEditOpen(false);
          }}
          onRename={async (oldName, newName) => {
            await rename(oldName, newName);
            await useCoverFramingStore.getState().move(oldName, newName).catch(() => {});
          }}
          onMerge={async (from, to) => {
            await merge(from, to);
            // Merged source disappears; keep the target's own framing only.
            await useCoverFramingStore.getState().drop(from).catch(() => {});
          }}
          onDelete={async () => {
            const name = detail.name;
            const msg =
              detail.count === 0
                ? `删除空人物「${charLabel(detail)}」？`
                : `将「${charLabel(detail)}」的全部图片移入回收站？可在提示条中撤销。`;
            if (
              await requestConfirm({
                title: "删除人物",
                message: msg,
                confirmLabel: "确认删除",
                danger: true,
              })
            ) {
              await remove(name);
              await useCoverFramingStore.getState().drop(name).catch(() => {});
            }
          }}
        />
        {toast && (
          <ToastBar
            message={toast.message}
            onUndo={toast.opId ? () => void undoLast() : undefined}
            onClose={dismissToast}
          />
        )}
      </div>
    );
  }

  const q = query.trim().toLowerCase();
  const filtered = characters.filter(
    (c) =>
      !q ||
      (c.name ?? "").toLowerCase().includes(q) ||
      (charLabel(c) ?? "").toLowerCase().includes(q) ||
      (c.source ?? "").toLowerCase().includes(q) ||
      (c.author ?? "").toLowerCase().includes(q),
  );
  const unnamedMatches = !q || "未命名".includes(q);

  return (
    <div
      data-v3-characters="true"
      data-testid="characters-wall"
      className="relative flex h-full flex-col"
    >
      <div
        data-testid="characters-header"
        className="flex items-center gap-3 border-b border-[var(--border)] bg-[var(--bg-panel)] px-4 py-2"
      >
        <div className="min-w-0">
          <div className="text-sm font-semibold">人物库</div>
          <div className="text-xs text-[var(--text-faint)] tabular-nums">
            {fmtCount(characters.length)} 位人物 · 按图片数排序
          </div>
        </div>
        <button
          type="button"
          data-testid="characters-create-btn"

          onClick={() => setCreateOpen(true)}
          className="v3-accent-btn ml-auto flex h-8 shrink-0 items-center gap-1 whitespace-nowrap rounded-md bg-[var(--accent-solid)] px-3 text-xs font-medium text-[color:var(--accent-fg,#fff)] hover:bg-[var(--accent-solid-hover)]"
        >
          + 新建人物
        </button>
        <div className="flex h-8 w-56 shrink-0 items-center gap-2 rounded-md border border-[var(--border)] bg-[var(--bg-hover)] px-2.5">
          <Search size={14} className="shrink-0 text-[var(--text-faint)]" />
          <input
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="搜索人物 / 作品 / 作者"
            className="min-w-0 flex-1 bg-transparent text-xs"
          />
        </div>
      </div>

      {createOpen && (
        <CreateDialog
          onClose={() => setCreateOpen(false)}
          onSave={async (name) => {
            await create(name);
            setCreateOpen(false);
          }}
        />
      )}

      {error && (
        <div className="flex items-center justify-between border-b border-[var(--danger)] bg-[var(--bg-panel)] px-4 py-2 text-sm text-[var(--danger)]">
          <span>{error}</span>
          <button
            onClick={clearError}
            className="text-xs text-[var(--text-muted)] hover:text-[var(--text)]"
          >
            关闭
          </button>
        </div>
      )}

      <div
        ref={wallScrollRef}
        data-testid="characters-wall-scroll"
        onScroll={(e) => {
          const top = e.currentTarget.scrollTop;
          wallScrollLiveRef.current = top;
          setWallScrollTop?.(top);
        }}
        className="flex-1 overflow-auto p-5"
      >
        {loading && characters.length === 0 ? (
          <p className="text-sm text-[var(--text-muted)]">加载中…</p>
        ) : filtered.length === 0 && !(unnamed > 0 && unnamedMatches) && q ? (
          <div className="flex h-full flex-col items-center justify-center gap-2 text-center text-[var(--text-faint)]">
            <Search size={28} className="opacity-60" />
            <p className="text-sm">没有找到匹配的人物</p>
            <button
              onClick={() => setQuery("")}
              className="rounded-md border border-[var(--border)] px-3 py-1.5 text-xs text-[var(--text-muted)] hover:bg-[var(--bg-hover)] hover:text-[var(--text)]"
            >
              清除搜索
            </button>
          </div>
        ) : filtered.length === 0 && unnamed === 0 ? (
          <div className="flex h-full flex-col items-center justify-center text-center text-[var(--text-faint)]">
            <Users size={28} className="mb-2 opacity-60" />
            <p className="text-sm">还没有人物，先扫描一个图库目录。</p>
          </div>
        ) : (
          <div className="grid grid-cols-[repeat(auto-fill,minmax(172px,1fr))] gap-3.5">
            {filtered.map((c) => (
              <CharCard
                key={c.name}
                c={c}
                onClick={() => enterCharacterDetail(c.name)}
              />
            ))}
            {unnamed > 0 && unnamedMatches && (
              <button
                type="button"
                data-testid="char-card-unnamed"
                data-character-name="未命名"
                onClick={() => enterCharacterDetail("未命名")}
                className="group min-w-0 overflow-hidden rounded-[10px] border border-[var(--border)] bg-[var(--bg-panel)] text-left hover:border-[var(--border-strong)] hover:shadow-[var(--shadow)]"
              >
                <div className="relative flex aspect-[4/5] items-center justify-center bg-[var(--bg-hover)] text-[var(--text-faint)]">
                  <Users size={30} />
                  <span className="absolute left-2 top-2 rounded bg-black/55 px-1.5 py-0.5 text-[10px] text-white backdrop-blur">
                    待归类
                  </span>
                </div>
                <div className="p-2.5">
                  <div className="truncate text-[13px] font-semibold" title="未命名">
                    未命名
                  </div>
                  <div className="mt-0.5 truncate text-[10px] text-[var(--text-faint)]">
                    还没有人物线索的图片
                  </div>
                  <div className="mt-2 flex items-center">
                    <StarRow rating={0} />
                    <span className="ml-auto text-[10px] tabular-nums text-[var(--text-faint)]">
                      {fmtCount(unnamed)} 张
                    </span>
                  </div>
                </div>
              </button>
            )}
          </div>
        )}
      </div>
      {toast && (
        <ToastBar
          message={toast.message}
          onUndo={toast.opId ? () => void undoLast() : undefined}
          onClose={dismissToast}
        />
      )}
    </div>
  );
}

function ToastBar({
  message,
  onUndo,
  onClose,
}: {
  message: string;
  onUndo?: () => void;
  onClose: () => void;
}) {
  return (
    <div className="absolute bottom-4 left-1/2 z-50 flex -translate-x-1/2 items-center gap-3 rounded-lg border border-[var(--border)] bg-[var(--bg-elevated)] px-4 py-2 shadow-[var(--shadow)]">
      <span className="text-sm">{message}</span>
      {onUndo && (
        <button
          onClick={onUndo}
          className="v3-accent-hover rounded-md bg-[var(--accent-soft)] px-2 py-1 text-sm font-medium text-[var(--accent)] hover:bg-[var(--accent-solid)] hover:text-[color:var(--accent-fg,#fff)]"
        >
          撤销
        </button>
      )}
      <button
        onClick={onClose}
        className="text-[var(--text-faint)] hover:text-[var(--text)]"
      >
        <X size={15} />
      </button>
    </div>
  );
}

function CharCard({ c, onClick }: { c: CharacterDto; onClick: () => void }) {
  const nm = charLabel(c);
  const meta = `${c.source || "未知作品"} · ${c.author || "作者未填"}`;
  const [coverBroken, setCoverBroken] = useState(false);

  useEffect(() => {
    setCoverBroken(false);
  }, [c.cover_hash]);

  return (
    <button
      type="button"
      data-testid="char-card"
      data-character-name={c.name}
      data-cover-hash={c.cover_hash ?? ""}
      onClick={onClick}
      title={nm}
      className="group min-w-0 overflow-hidden rounded-[10px] border border-[var(--border)] bg-[var(--bg-panel)] text-left hover:border-[var(--border-strong)] hover:shadow-[var(--shadow)]"
    >
      <div className="relative aspect-[4/5] overflow-hidden bg-[var(--bg-hover)]">
        {c.cover_hash && !coverBroken ? (
          <CoverImage
            name={c.name}
            hash={c.cover_hash}
            alt={nm}
            loading="lazy"
            onError={() => setCoverBroken(true)}
            className="h-full w-full"
          />
        ) : (
          <div className="flex h-full w-full flex-col items-center justify-center gap-1.5 text-[var(--text-faint)]">
            <Users size={28} />
            {coverBroken && (
              <span
                data-testid="char-card-cover-broken"
                className="rounded bg-black/55 px-1.5 py-0.5 text-[10px] text-white"
              >
                封面失效，点此重选
              </span>
            )}
          </div>
        )}
      </div>
      <div className="p-2.5">
        <div className="flex items-center gap-1.5">
          <div className="min-w-0 flex-1 truncate text-[13px] font-semibold" title={nm}>
            {nm}
          </div>
          {c.rating >= 5 && (
            <span className="shrink-0 rounded bg-[var(--bg-elevated)] px-1.5 py-0.5 text-[10px] text-[var(--text-muted)]">
              挚爱
            </span>
          )}
          {c.count === 0 && (
            <span
              data-testid="char-card-empty-badge"
              className="shrink-0 rounded bg-[var(--bg-elevated)] px-1.5 py-0.5 text-[10px] text-[var(--text-muted)]"
            >
              空人物
            </span>
          )}
        </div>
        <div
          className="mt-0.5 truncate text-[10px] text-[var(--text-faint)]"
          title={meta}
        >
          {meta}
        </div>
        <div className="mt-2 flex items-center">
          <StarRow rating={c.rating} />
          <span className="ml-auto text-[10px] tabular-nums text-[var(--text-faint)]">
            {fmtCount(c.count)} 张
          </span>
        </div>
      </div>
    </button>
  );
}

function StarRow({ rating, light }: { rating: number; light?: boolean }) {
  return (
    <span className="flex gap-px">
      {[1, 2, 3, 4, 5].map((n) => (
        <Star
          key={n}
          size={10}
          className={
            n <= rating
              ? "fill-[var(--star)] text-[var(--star)]"
              : light
                ? "text-white/30"
                : "text-[var(--border-strong)]"
          }
        />
      ))}
    </span>
  );
}

function DetailView({
  detail,
  assets,
  assetsTotal,
  onLoadMore,
  characters,
  error,
  onClearError,
  onBack,
  onStartScreening,
  onEdit,
  onSetCover,
  onTrashAsset,
  editOpen,
  onCloseEdit,
  onSave,
  onRename,
  onMerge,
  onDelete,
}: {
  detail: CharacterDto;
  assets: ReturnType<typeof useCharactersStore.getState>["detailAssets"];
  assetsTotal: number;
  onLoadMore: () => void;
  characters: CharacterDto[];
  error: string | null;
  onClearError: () => void;
  onBack: () => void;
  onStartScreening: () => void;
  onEdit: () => void;
  onSetCover: (id: number) => void;
  onTrashAsset: (id: number) => void;
  editOpen: boolean;
  onCloseEdit: () => void;
  onSave: (
    displayName: string,
    source: string,
    author: string,
    rating: number,
    note: string,
  ) => Promise<void>;
  onRename: (oldName: string, newName: string) => Promise<void>;
  onMerge: (from: string, to: string) => Promise<void>;
  onDelete: () => Promise<void>;
}) {
  const [photo, setPhoto] = useState<number | null>(null);
  const scroll = useRef<HTMLDivElement>(null);
  const origin = useRef({ top: 0, id: 0 });
  const index = assets.findIndex((a) => a.id === photo);
  const activePhoto = assets[index];
  const openPhoto = (id: number) => {
    origin.current = { top: scroll.current?.scrollTop ?? 0, id };
    setPhoto(id);
  };
  // Keep the detail grid mounted. Fullscreen may temporarily clamp its scrollTop.
  useLayoutEffect(() => {
    if (photo !== null || !origin.current.id || !scroll.current) return;
    const el = scroll.current;
    const { top, id } = origin.current;
    origin.current.id = 0;
    el.querySelector<HTMLElement>(`[data-view-photo="${id}"]`)?.focus({ preventScroll: true });
    el.scrollTop = top;
    const observer = new ResizeObserver(() => { el.scrollTop = top; });
    observer.observe(el);
    const stop = () => observer.disconnect();
    const timer = window.setTimeout(stop, 600);
    el.addEventListener("wheel", stop, { once: true });
    return () => {
      clearTimeout(timer);
      el.removeEventListener("wheel", stop);
      stop();
    };
  }, [photo]);
  const needsMore = index >= 0 && index >= assets.length - 5 && assets.length < assetsTotal;
  const loadMoreRef = useRef(onLoadMore);
  loadMoreRef.current = onLoadMore;
  useEffect(() => {
    if (needsMore) loadMoreRef.current();
  }, [needsMore, assets.length]);
  const cover = detail.cover_hash;
  const nm = charLabel(detail);
  const [renameOpen, setRenameOpen] = useState(false);
  const [mergeOpen, setMergeOpen] = useState(false);
  const [coverPickerOpen, setCoverPickerOpen] = useState(false);
  const [coverBroken, setCoverBroken] = useState(false);
  const [ctxMenu, setCtxMenu] = useState<{
    asset: AssetDto;
    x: number;
    y: number;
  } | null>(null);
  const [pendingTrash, setPendingTrash] = useState<AssetDto | null>(null);
  const [savedDraftCount, setSavedDraftCount] = useState<number>(0);

  useEffect(() => {
    setCoverBroken(false);
  }, [cover, detail.name]);

  useEffect(() => {
    setPhoto(null);
  }, [detail.name]);

  useEffect(() => {
    let cancelled = false;
    setSavedDraftCount(0);
    (async () => {
      try {
        if (typeof screeningDraftsSummary !== "function") return;
        const rows = await screeningDraftsSummary();
        if (cancelled) return;
        const hit = rows.find((r) => r.character_name === detail.name);
        setSavedDraftCount(hit?.picked_count ?? 0);
      } catch {
        /* ignore summary read errors */
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [detail.name]);
  return (
    <div className="flex h-full flex-col">
      <div className="flex items-center px-4 pt-3">
        <button
          onClick={onBack}
          className="flex h-7 items-center gap-1 rounded-md pl-1.5 pr-2 text-xs text-[var(--text-muted)] hover:bg-[var(--bg-hover)] hover:text-[var(--text)]"
        >
          <ArrowLeft size={14} />
          返回人物库
        </button>
      </div>

      {error && (
        <div className="mx-4 mb-2 flex items-center justify-between rounded-md border border-[var(--danger)] bg-[var(--bg-panel)] px-3 py-2 text-xs text-[var(--danger)]">
          <span className="min-w-0 break-words">{error}</span>
          <button
            onClick={onClearError}
            className="ml-2 shrink-0 text-[var(--text-muted)] hover:text-[var(--text)]"
          >
            关闭
          </button>
        </div>
      )}

      <div ref={scroll} className="flex-1 overflow-auto px-4 pb-6 pt-2">
        <div className="relative mb-4 min-h-[218px] overflow-hidden rounded-xl bg-[var(--bg-hover)]">
          {cover && !coverBroken && (
            <div
              className="v3-char-hero-bg absolute inset-[-30px] bg-cover bg-center opacity-55 blur-2xl"
              style={{ backgroundImage: `url(${thumbUrl(cover, 320)})` }}
            />
          )}
          <div className="absolute inset-0 bg-gradient-to-r from-black/75 via-black/45 to-black/15" />
          <div className="relative flex min-h-[218px] items-end gap-[18px] p-5 text-white">
            {cover && !coverBroken ? (
              <span className="block h-[140px] w-[112px] shrink-0 overflow-hidden rounded-lg shadow-[0_12px_30px_rgba(0,0,0,.45)]">
                <CoverImage
                  data-testid="char-detail-cover"
                  name={detail.name}
                  hash={cover}
                  alt={nm}
                  onError={() => setCoverBroken(true)}
                  className="h-full w-full"
                />
              </span>
            ) : (
              <div
                data-testid="char-detail-cover-fallback"
                className="flex h-[140px] w-[112px] shrink-0 flex-col items-center justify-center gap-2 rounded-lg border border-dashed border-white/30 bg-black/35 p-2 text-center text-white/80"
              >
                <ImageIcon size={24} className="opacity-70" />
                <span className="text-[11px] leading-tight">
                  {coverBroken ? "封面加载失败" : "尚未设置封面"}
                </span>
                {assets.length > 0 && (
                  <button
                    type="button"
                    data-testid="char-reselect-cover-btn"
                    onClick={() => setCoverPickerOpen(true)}
                    className="v3-accent-btn flex items-center gap-1 rounded bg-[var(--accent-solid)] px-2 py-1 text-[11px] font-medium text-[color:var(--accent-fg,#fff)] hover:bg-[var(--accent-solid-hover)]"
                  >
                    <RefreshCw size={11} />
                    重选封面
                  </button>
                )}
              </div>
            )}
            <div className="min-w-0 flex-1 pb-1">
              <div
                data-testid="char-detail-title"
                className="line-clamp-2 break-all text-[24px] font-bold leading-tight tracking-tight"
                title={nm}
              >
                {nm}
              </div>
              <div className="mt-1 flex items-center gap-1.5 text-[11px] text-white/75">
                <span className="min-w-0 truncate">
                  {detail.source || "未知作品"} · {detail.author || "作者未填"} ·
                </span>
                <StarRow rating={detail.rating} light />
              </div>
              <div className="mt-3 flex gap-5">
                <HeroStat value={detail.count} label="图片" />
                <HeroStat value={detail.favorite_count} label="收藏" />
                <HeroStat value={`${detail.rating}/5`} label="评分" />
              </div>
            </div>
            <div className="flex shrink-0 flex-col gap-1">
              <button
                type="button"
                data-testid="char-start-screening-btn"
                onClick={onStartScreening}
                title="仅浏览该人物的图片，右侧预览并勾选收藏 / 指派 / 移入回收站"
                className="v3-accent-btn rounded-md border border-transparent bg-[var(--accent-solid)] px-3 py-1.5 text-xs font-medium text-[color:var(--accent-fg,#fff)] backdrop-blur hover:bg-[var(--accent-solid-hover)]"
              >
                开始筛图
                {savedDraftCount > 0 && (
                  <span
                    data-testid="char-draft-badge"
                    className="ml-1.5 rounded bg-black/25 px-1.5 py-0.5 text-[10px]"
                  >
                    可续筛 {fmtCount(savedDraftCount)} 张
                  </span>
                )}
              </button>
              {assets.length > 0 && (
                <button
                  type="button"
                  data-testid="char-pick-cover-btn"
                  onClick={() => setCoverPickerOpen(true)}
                  className="rounded-md border border-white/25 bg-white/10 px-3 py-1.5 text-xs text-white backdrop-blur hover:bg-white/20"
                >
                  {coverBroken ? "重选封面" : "更换封面"}
                </button>
              )}
              <button
                type="button"
                onClick={onEdit}
                className="rounded-md border border-white/25 bg-white/10 px-3 py-1.5 text-xs text-white backdrop-blur hover:bg-white/20"
              >
                编辑资料
              </button>
              {detail.name !== "未命名" && (
                <>
                  <button
                    onClick={() => setRenameOpen(true)}
                    className="rounded-md border border-white/25 bg-white/10 px-3 py-1.5 text-xs text-white backdrop-blur hover:bg-white/20"
                  >
                    重命名
                  </button>
                  <button
                    onClick={() => setMergeOpen(true)}
                    className="rounded-md border border-white/25 bg-white/10 px-3 py-1.5 text-xs text-white backdrop-blur hover:bg-white/20"
                  >
                    合并到…
                  </button>
                  <button
                    onClick={() => void onDelete().catch(() => {})}
                    className="rounded-md border border-red-300/40 bg-red-500/20 px-3 py-1.5 text-xs text-red-100 backdrop-blur hover:bg-red-500/40"
                  >
                    删除人物…
                  </button>
                </>
              )}
            </div>
          </div>
        </div>

        {cover && !coverBroken && (
          <CoverFramingBar name={detail.name} coverHash={cover} />
        )}

        <div className="mb-2 flex items-center gap-2">
          <span className="text-sm font-semibold">图片</span>
          <span className="text-xs text-[var(--text-faint)]">
            {assets.length < assetsTotal
              ? `已显示 ${fmtCount(assets.length)} / ${fmtCount(assetsTotal)} 张`
              : `${fmtCount(assets.length)} 张`}
          </span>
          <span className="ml-auto text-[11px] text-[var(--text-faint)]">
            {assets.length > 0 ? "点击看大图 · 悬停设封面 · 右键更多操作" : ""}
          </span>
        </div>

        {assets.length === 0 ? (
          <p className="rounded-lg border border-dashed border-[var(--border)] px-4 py-8 text-center text-xs text-[var(--text-faint)]">
            该人物还没有图片。可在图库选择图片后点「指派到…」归入此人物。
          </p>
        ) : null}

        <div className="grid grid-cols-[repeat(auto-fill,minmax(150px,1fr))] gap-1.5">
          {assets.map((a) => (
            <div
              key={a.id}
              onContextMenu={(e) => {
                e.preventDefault();
                e.stopPropagation();
                setCtxMenu({ asset: a, x: e.clientX, y: e.clientY });
              }}
              className="group relative aspect-square overflow-hidden rounded-md bg-[var(--bg-hover)]"
              title={`${a.filename}（右键打开操作菜单）`}
            >
              <button type="button" data-view-photo={a.id} aria-label={`查看大图 ${a.filename}`}
                className="absolute inset-0 h-full w-full cursor-zoom-in"
                onClick={() => openPhoto(a.id)}>
              {a.content_hash ? (
                <SafeImg
                  src={thumbUrl(a.content_hash, 320)}
                  alt={a.filename}
                  loading="lazy"
                  className="h-full w-full object-contain"
                />
              ) : (
                <div className="flex h-full items-center justify-center text-[var(--text-faint)]">
                  <Users size={22} />
                </div>
              )}
              </button>
              <div className="pointer-events-none absolute inset-x-0 bottom-0 flex items-end justify-between gap-1 bg-gradient-to-t from-black/75 to-transparent p-2 opacity-0 transition-opacity group-focus-within:opacity-100 group-hover:opacity-100">
                <span className="min-w-0 truncate text-[10px] text-white/90">
                  {a.filename}
                </span>
                <button
                  type="button"
                  data-testid="char-set-cover-btn"
                  data-asset-id={a.id}
                  onClick={() => onSetCover(a.id)}
                  className="pointer-events-auto shrink-0 rounded bg-white/20 px-1.5 py-0.5 text-[10px] text-white hover:bg-white/35 focus-visible:opacity-100"
                >
                  设为封面
                </button>
              </div>
            </div>
          ))}
        </div>
        {assets.length < assetsTotal && (
          <div className="mt-3 flex justify-center">
            <button
              onClick={onLoadMore}
              className="rounded-md border border-[var(--border)] px-3 py-1.5 text-xs text-[var(--text-muted)] hover:bg-[var(--bg-hover)] hover:text-[var(--text)]"
            >
              加载更多（剩余 {fmtCount(assetsTotal - assets.length)} 张）
            </button>
          </div>
        )}
      </div>

      {activePhoto && (
        <Lightbox readOnly asset={activePhoto} items={assets} onSelect={setPhoto}
          onPrev={index > 0 ? () => setPhoto(assets[index - 1].id) : undefined}
          onNext={index + 1 < assets.length ? () => setPhoto(assets[index + 1].id) : undefined}
          onClose={() => setPhoto(null)}
          onRate={() => {}} onToggleFavorite={() => {}} onTagsChanged={() => {}}
        />
      )}

      {editOpen && (
        <EditDialog
          detail={detail}
          onClose={onCloseEdit}
          onSave={onSave}
        />
      )}

      {coverPickerOpen && (
        <CoverPickerDialog
          characterLabel={nm}
          assets={assets}
          currentHash={cover}
          onClose={() => setCoverPickerOpen(false)}
          onPick={(assetId) => {
            setCoverPickerOpen(false);
            setCoverBroken(false);
            onSetCover(assetId);
          }}
        />
      )}

      {renameOpen && (
        <RenameDialog
          current={detail.name}
          onClose={() => setRenameOpen(false)}
          onSave={async (newName) => {
            await onRename(detail.name, newName);
            setRenameOpen(false);
          }}
        />
      )}

      {mergeOpen && (
        <MergeDialog
          from={detail.name}
          characters={characters}
          onClose={() => setMergeOpen(false)}
          onSave={async (to) => {
            await onMerge(detail.name, to);
            setMergeOpen(false);
          }}
        />
      )}

      {ctxMenu &&
        (() => {
          const target = ctxMenu.asset;
          const items: ContextMenuEntry[] = [
            {
              key: "view",
              label: "查看大图",
              icon: <ImageIcon size={13} />,
              onClick: () => openPhoto(target.id),
            },
            {
              key: "cover",
              label: "设为封面",
              icon: <Star size={13} />,
              onClick: () => onSetCover(target.id),
            },
            {
              key: "reveal",
              label: "在资源管理器中显示",
              icon: <FolderOpen size={13} />,
              onClick: () =>
                void revealInExplorer(target.path).catch((err) =>
                  useCharactersStore.setState({ error: String(err) }),
                ),
            },
            { type: "separator", key: "sep-trash" },
            {
              key: "trash",
              label: "移入回收站（当前这 1 张）",
              icon: <Trash2 size={13} />,
              danger: true,
              onClick: () => setPendingTrash(target),
            },
          ];
          return (
            <AssetContextMenu
              x={ctxMenu.x}
              y={ctxMenu.y}
              items={items}
              onClose={() => setCtxMenu(null)}
            />
          );
        })()}

      {pendingTrash && (
        <TrashConfirmDialog
          items={[
            {
              id: pendingTrash.id,
              filename: pendingTrash.filename,
              content_hash: pendingTrash.content_hash,
            },
          ]}
          scope="single"
          onCancel={() => setPendingTrash(null)}
          onConfirm={() => {
            const id = pendingTrash.id;
            setPendingTrash(null);
            onTrashAsset(id);
          }}
        />
      )}
    </div>
  );
}

function useEscape(onClose: () => void) {
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        onClose();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);
}

function RenameDialog({
  current,
  onClose,
  onSave,
}: {
  current: string;
  onClose: () => void;
  onSave: (newName: string) => Promise<void>;
}) {
  const [name, setName] = useState(current);
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  useEscape(onClose);
  const save = async () => {
    setErr(null);
    setBusy(true);
    try {
      await onSave(name.trim());
    } catch (e) {
      setErr(String(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <div
      role="dialog"
      aria-modal="true"
      aria-label="重命名人物"
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/60"
      onClick={onClose}
    >
      <div
        className="w-80 rounded-xl border border-[var(--border)] bg-[var(--bg-panel)] p-4 shadow-[var(--shadow)]"
        onClick={(e) => e.stopPropagation()}
      >
        <h3 className="mb-3 text-sm font-semibold">重命名人物</h3>
        <input
          value={name}
          onChange={(e) => setName(e.target.value)}
          className="w-full rounded-md border border-[var(--border)] bg-[var(--bg-hover)] px-2 py-1.5 text-sm"
          autoFocus
        />
        <p className="mt-2 text-xs text-[var(--text-faint)]">
          将重命名文件夹及其中的文件（{displayName(current)}_xxx → 新名_xxx），可撤销。
        </p>
        {err && <p className="mt-2 break-words text-xs text-[var(--danger)]">{err}</p>}
        <div className="mt-4 flex justify-end gap-2">
          <button
            onClick={onClose}
            className="rounded-md px-3 py-1.5 text-sm text-[var(--text-muted)] hover:bg-[var(--bg-hover)]"
          >
            取消
          </button>
          <button
            onClick={() => void save()}
            disabled={busy || !name.trim() || name.trim() === current}
            className="v3-accent-btn rounded-md bg-[var(--accent-solid)] px-3 py-1.5 text-sm font-medium text-[color:var(--accent-fg,#fff)] hover:bg-[var(--accent-solid-hover)] disabled:opacity-50"
          >
            {busy ? "处理中…" : "重命名"}
          </button>
        </div>
      </div>
    </div>
  );
}

function MergeDialog({
  from,
  characters,
  onClose,
  onSave,
}: {
  from: string;
  characters: CharacterDto[];
  onClose: () => void;
  onSave: (to: string) => Promise<void>;
}) {
  const targets = characters.filter((c) => c.name !== from);
  const [to, setTo] = useState(targets[0]?.name ?? "");
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  useEscape(onClose);
  const save = async () => {
    setErr(null);
    setBusy(true);
    try {
      await onSave(to);
    } catch (e) {
      setErr(String(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <div
      role="dialog"
      aria-modal="true"
      aria-label="合并人物"
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/60"
      onClick={onClose}
    >
      <div
        className="w-80 rounded-xl border border-[var(--border)] bg-[var(--bg-panel)] p-4 shadow-[var(--shadow)]"
        onClick={(e) => e.stopPropagation()}
      >
        <h3 className="mb-3 text-sm font-semibold">合并人物</h3>
        <p className="text-xs text-[var(--text-muted)]">
          把「{displayName(from)}」的所有图片并入：
        </p>
        <CharacterPicker chars={targets} value={to} onChange={setTo} allowCreate={false}
          disabled={busy} className="mt-2" ariaLabel="合并目标人物" />
        <p className="mt-2 text-xs text-[var(--text-faint)]">
          合并后「{displayName(from)}」文件夹会删除，可撤销（含人物资料）。
        </p>
        {err && <p className="mt-2 break-words text-xs text-[var(--danger)]">{err}</p>}
        <div className="mt-4 flex justify-end gap-2">
          <button
            onClick={onClose}
            className="rounded-md px-3 py-1.5 text-sm text-[var(--text-muted)] hover:bg-[var(--bg-hover)]"
          >
            取消
          </button>
          <button
            onClick={() => void save()}
            disabled={busy || !to}
            className="v3-accent-btn rounded-md bg-[var(--accent-solid)] px-3 py-1.5 text-sm font-medium text-[color:var(--accent-fg,#fff)] hover:bg-[var(--accent-solid-hover)] disabled:opacity-50"
          >
            {busy ? "处理中…" : "合并"}
          </button>
        </div>
      </div>
    </div>
  );
}

function HeroStat({ value, label }: { value: number | string; label: string }) {
  return (
    <div>
      <div className="font-[var(--font-num)] text-lg font-semibold text-white">
        {typeof value === "number" ? fmtCount(value) : value}
      </div>
      <div className="text-[9px] tracking-wide text-white/55">{label}</div>
    </div>
  );
}

function EditDialog({
  detail,
  onClose,
  onSave,
}: {
  detail: CharacterDto;
  onClose: () => void;
  onSave: (
    displayName: string,
    source: string,
    author: string,
    rating: number,
    note: string,
  ) => Promise<void>;
}) {
  const [display, setDisplay] = useState(detail.display_name ?? "");
  const [source, setSource] = useState(detail.source);
  const [author, setAuthor] = useState(detail.author);
  const [rating, setRating] = useState(detail.rating);
  const [note, setNote] = useState(detail.note);
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  useEscape(onClose);

  const save = async () => {
    setErr(null);
    setBusy(true);
    try {
      await onSave(display, source, author, rating, note);
    } catch (e) {
      setErr(String(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div
      role="dialog"
      aria-modal="true"
      aria-label="编辑资料"
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/60"
      onClick={onClose}
    >
      <div
        className="w-96 rounded-xl border border-[var(--border)] bg-[var(--bg-panel)] p-4 shadow-[var(--shadow)]"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="mb-3 flex items-center justify-between">
          <h3 className="text-sm font-semibold">
            编辑资料 · {charLabel(detail)}
          </h3>
          <button
            onClick={onClose}
            className="text-[var(--text-faint)] hover:text-[var(--text)]"
          >
            <X size={16} />
          </button>
        </div>
        <div className="flex flex-col gap-2 text-sm">
          <label className="flex flex-col gap-1">
            <span className="text-xs text-[var(--text-faint)]">
              显示名（可选，仅展示用）
            </span>
            <input
              value={display}
              onChange={(e) => setDisplay(e.target.value)}
              className="rounded-md border border-[var(--border)] bg-[var(--bg-hover)] px-2 py-1.5"
              placeholder="显示名，留空则显示文件夹名"
            />
          </label>
          <label className="flex flex-col gap-1">
            <span className="text-xs text-[var(--text-faint)]">作品</span>
            <input
              value={source}
              onChange={(e) => setSource(e.target.value)}
              className="rounded-md border border-[var(--border)] bg-[var(--bg-hover)] px-2 py-1.5"
              placeholder="作品名"
            />
          </label>
          <label className="flex flex-col gap-1">
            <span className="text-xs text-[var(--text-faint)]">作者</span>
            <input
              value={author}
              onChange={(e) => setAuthor(e.target.value)}
              className="rounded-md border border-[var(--border)] bg-[var(--bg-hover)] px-2 py-1.5"
              placeholder="作者"
            />
          </label>
          <div className="flex items-center gap-2">
            <span className="text-xs text-[var(--text-faint)]">评分</span>
            {[1, 2, 3, 4, 5].map((n) => (
              <button key={n} onClick={() => setRating(n)} title={`${n} 星`}>
                <Star
                  size={16}
                  className={
                    n <= rating
                      ? "fill-[var(--star)] text-[var(--star)]"
                      : "text-[var(--text-faint)]"
                  }
                />
              </button>
            ))}
          </div>
          <label className="flex flex-col gap-1">
            <span className="text-xs text-[var(--text-faint)]">备注</span>
            <textarea
              value={note}
              onChange={(e) => setNote(e.target.value)}
              rows={3}
              className="resize-none rounded-md border border-[var(--border)] bg-[var(--bg-hover)] px-2 py-1.5 text-xs"
              placeholder="备注"
            />
          </label>
        </div>
        {err && <p className="mt-2 break-words text-xs text-[var(--danger)]">{err}</p>}
        <div className="mt-4 flex justify-end gap-2">
          <button
            onClick={onClose}
            className="rounded-md px-3 py-1.5 text-sm text-[var(--text-muted)] hover:bg-[var(--bg-hover)]"
          >
            取消
          </button>
          <button
            onClick={() => void save()}
            disabled={busy}
            className="v3-accent-btn rounded-md bg-[var(--accent-solid)] px-3 py-1.5 text-sm font-medium text-[color:var(--accent-fg,#fff)] hover:bg-[var(--accent-solid-hover)] disabled:opacity-50"
          >
            {busy ? "保存中…" : "保存"}
          </button>
        </div>
      </div>
    </div>
  );
}

function CreateDialog({
  onClose,
  onSave,
}: {
  onClose: () => void;
  onSave: (name: string) => Promise<void>;
}) {
  const [name, setName] = useState("");
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  useEscape(onClose);
  const save = async () => {
    setErr(null);
    setBusy(true);
    try {
      await onSave(name.trim());
    } catch (e) {
      setErr(String(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <div
      role="dialog"
      aria-modal="true"
      aria-label="新建人物"
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/60"
      onClick={onClose}
    >
      <div
        className="w-80 rounded-xl border border-[var(--border)] bg-[var(--bg-panel)] p-4 shadow-[var(--shadow)]"
        onClick={(e) => e.stopPropagation()}
      >
        <h3 className="mb-3 text-sm font-semibold">新建人物</h3>
        <input
          value={name}
          onChange={(e) => setName(e.target.value)}
          placeholder="人物名称（将创建同名文件夹）"
          className="w-full rounded-md border border-[var(--border)] bg-[var(--bg-hover)] px-2 py-1.5 text-sm"
          autoFocus
        />
        <p className="mt-2 text-xs text-[var(--text-faint)]">
          名称不能为空、不能以 _ 开头，也不能包含路径分隔符或 : * ? &quot; &lt; &gt; | 等字符。
        </p>
        {err && <p className="mt-2 break-words text-xs text-[var(--danger)]">{err}</p>}
        <div className="mt-4 flex justify-end gap-2">
          <button
            onClick={onClose}
            className="rounded-md px-3 py-1.5 text-sm text-[var(--text-muted)] hover:bg-[var(--bg-hover)]"
          >
            取消
          </button>
          <button
            onClick={() => void save()}
            disabled={busy || !name.trim()}
            className="v3-accent-btn rounded-md bg-[var(--accent-solid)] px-3 py-1.5 text-sm font-medium text-[color:var(--accent-fg,#fff)] hover:bg-[var(--accent-solid-hover)] disabled:opacity-50"
          >
            {busy ? "创建中…" : "创建"}
          </button>
        </div>
      </div>
    </div>
  );
}

function CoverPickerDialog({
  characterLabel,
  assets,
  currentHash,
  onClose,
  onPick,
}: {
  characterLabel: string;
  assets: AssetDto[];
  currentHash: string | null;
  onClose: () => void;
  onPick: (assetId: number) => void;
}) {
  useEscape(onClose);
  return (
    <div
      role="dialog"
      aria-modal="true"
      aria-label={`选择「${characterLabel}」的新封面`}
      data-testid="char-cover-picker"
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/60 p-4"
      onClick={onClose}
    >
      <div
        className="flex max-h-[80vh] w-[min(560px,calc(100vw-32px))] flex-col rounded-xl border border-[var(--border)] bg-[var(--bg-panel)] p-4 shadow-[var(--shadow)]"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="mb-2 flex items-center justify-between gap-2">
          <h3 className="truncate text-sm font-semibold">
            选择「{characterLabel}」的新封面
          </h3>
          <button
            type="button"
            aria-label="关闭选择封面弹窗"
            onClick={onClose}
            className="text-[var(--text-faint)] hover:text-[var(--text)]"
          >
            <X size={16} />
          </button>
        </div>
        <p className="mb-3 text-xs text-[var(--text-muted)]">
          仅展示该人物当前活跃图片，点选任意一张即可立即替换人物封面（不移动原图）。
        </p>
        <div className="grid flex-1 grid-cols-[repeat(auto-fill,minmax(92px,1fr))] gap-2 overflow-auto pr-1">
          {assets.map((a) => {
            const isCurrent = Boolean(currentHash && a.content_hash === currentHash);
            return (
              <div key={a.id} className="flex min-w-0 flex-col gap-1">
                <button
                  type="button"
                  data-testid="char-cover-option"
                  data-asset-id={a.id}
                  onClick={() => onPick(a.id)}
                  title={a.filename}
                  className={`group relative aspect-square w-full overflow-hidden rounded-md border bg-[var(--bg-hover)] ${
                    isCurrent
                      ? "border-[var(--accent)] ring-2 ring-[var(--accent)]"
                      : "border-[var(--border)] hover:border-[var(--accent)]"
                  }`}
                >
                  {a.content_hash ? (
                    <SafeImg
                      src={thumbUrl(a.content_hash, 320)}
                      alt={a.filename}
                      loading="lazy"
                      className="h-full w-full object-contain"
                    />
                  ) : (
                    <div className="flex h-full w-full items-center justify-center text-[var(--text-faint)]">
                      <ImageIcon size={18} />
                    </div>
                  )}
                </button>
                {isCurrent && (
                  <span
                    data-testid="char-cover-current"
                    className="v3-accent-btn self-start rounded bg-[var(--accent-solid)] px-1 py-0.5 text-[9px] font-medium text-[color:var(--accent-fg,#fff)]"
                  >
                    当前封面
                  </span>
                )}
              </div>
            );
          })}
        </div>
      </div>
    </div>
  );
}

function charLabel(c: { name: string; display_name?: string | null }): string {
  const d = (c.display_name ?? "").trim();
  return d || displayName(c.name);
}
