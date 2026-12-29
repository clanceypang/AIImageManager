import { useEffect, useRef, useState } from "react";
import { Copy, FolderOpen, Heart, Star, Trash2, Users, X } from "lucide-react";
import {
  assetTagsGet,
  assetTagsSet,
  revealInExplorer,
  type AssetDto,
} from "@/lib/ipc";
import { formatSize, fmtDims } from "@/lib/format";
import DetailPreview from "@/components/DetailPreview";
import { useGalleryStore } from "@/features/gallery/galleryStore";
import { blockedReason, useTaskGate } from "@/lib/taskGate";

export default function Inspector({
  asset,
  selectedCount = 0,
  onClose,
  onAssign,
  onOpen,
  onTrash,
}: {
  asset: AssetDto;
  selectedCount?: number;
  onClose: () => void;
  onAssign: (id: number) => void;
  onOpen: () => void;
  onTrash: (id: number) => void;
}) {
  const { setRating, toggleFavorite, reloadTags, tagsVersion } =
    useGalleryStore();
  const activeTask = useTaskGate((s) => s.active);
  const assignBlocked = blockedReason("ops_assign", activeTask);
  const trashBlocked = blockedReason("trash_assets", activeTask);
  const [tags, setTags] = useState<string[]>([]);
  const [newTag, setNewTag] = useState("");
  const [copied, setCopied] = useState(false);
  const [imageHeight, setImageHeightState] = useState(() => {
    try {
      if (typeof window === "undefined") return 64;
      const saved = Number(
        window.localStorage.getItem("inspector-image-height"),
      );
      return Number.isFinite(saved) && saved >= 30 && saved <= 80 ? saved : 64;
    } catch {
      return 64;
    }
  });
  const setImageHeight = (value: number) => {
    setImageHeightState(value);
    try {
      window.localStorage.setItem("inspector-image-height", String(value));
    } catch {
      /* Storage is optional. */
    }
  };
  const assetIdRef = useRef(asset.id);
  assetIdRef.current = asset.id;
  const fetchedIdRef = useRef<number | null>(null);

  // Refetch when the asset changes OR any tag editor saved (tagsVersion).
  // When the asset changes, drop the previous asset's tags + unsubmitted
  // draft immediately so they can never be shown or saved for the new image.
  useEffect(() => {
    if (fetchedIdRef.current !== asset.id) {
      fetchedIdRef.current = asset.id;
      setTags([]);
      setNewTag("");
    }
    let alive = true;
    assetTagsGet(asset.id)
      .then((t) => {
        if (alive) setTags(t);
      })
      .catch(() => {
        if (alive) setTags([]);
      });
    return () => {
      alive = false;
    };
  }, [asset.id, tagsVersion]);

  const saveTags = async (assetId: number, next: string[]) => {
    if (assetIdRef.current === assetId) setTags(next);
    try {
      await assetTagsSet(assetId, next);
      await reloadTags();
    } catch (e) {
      // Re-sync from the server so a failed save never keeps a stale local set.
      try {
        const fresh = await assetTagsGet(assetId);
        if (assetIdRef.current === assetId) setTags(fresh);
      } catch {
        // keep local state
      }
      useGalleryStore.setState({ error: String(e) });
    }
  };

  // Hide empty / whitespace-only tags inherited from old data.
  const validTags = tags.filter((t) => t && t.trim());

  const addTag = () => {
    const t = newTag.trim();
    if (!t) return;
    setNewTag("");
    if (!validTags.includes(t)) void saveTags(asset.id, [...validTags, t]);
  };

  const copyPath = async () => {
    try {
      await navigator.clipboard.writeText(asset.path);
      setCopied(true);
      setTimeout(() => setCopied(false), 1500);
    } catch {
      // clipboard may be unavailable
    }
  };

  return (
    <div className="flex h-full flex-col overflow-hidden">
      <div className="flex h-10 shrink-0 items-center gap-2 border-b border-[var(--border)] px-3">
        <span className="shrink-0 text-xs font-semibold text-[var(--text-muted)]">
          预览
        </span>
        {selectedCount > 1 && (
          <span
            className="shrink-0 rounded bg-[var(--accent-soft)] px-1.5 py-0.5 text-[10px] font-medium text-[var(--accent)]"
            title="当前处于多选状态，右侧跟随最新预览图片"
          >
            已选 {selectedCount} 张
          </span>
        )}
        <input
          type="range"
          min={30}
          max={80}
          step={1}
          value={imageHeight}
          onChange={(e) => setImageHeight(Number(e.target.value))}
          onDoubleClick={() => setImageHeight(64)}
          aria-label="图像高度"
          title={`预览高度为窗口的 ${imageHeight}%（双击复位）`}
          className="h-5 min-w-0 flex-1 cursor-pointer accent-[var(--accent-solid)]"
        />
        <button
          onClick={() => void toggleFavorite(asset.id)}
          aria-pressed={asset.favorite === 1}
          title={asset.favorite === 1 ? "取消收藏（F）" : "收藏（F）"}
          className="flex h-7 shrink-0 items-center gap-1 rounded-md px-1.5 text-xs hover:bg-[var(--bg-hover)]"
        >
          <Heart
            size={16}
            className={
              asset.favorite === 1
                ? "fill-[var(--danger)] text-[var(--danger)]"
                : "text-[var(--text-faint)]"
            }
          />
          <span>{asset.favorite === 1 ? "已收藏" : "收藏"}</span>
          <kbd className="rounded border border-[var(--border)] px-1 text-[10px] text-[var(--text-faint)]">
            F
          </kbd>
        </button>
        <button
          onClick={onClose}
          aria-label="关闭"
          className="shrink-0 text-[var(--text-faint)] hover:text-[var(--text)]"
        >
          <X size={15} />
        </button>
      </div>

      <div className="flex-1 overflow-auto">
        <div
          className="group relative mx-3 mt-3 flex w-[calc(100%-1.5rem)] items-center justify-center overflow-hidden rounded-lg bg-black/40"
          style={{ height: `${imageHeight}vh` }}
          onContextMenu={(e) => {
            e.preventDefault();
            void revealInExplorer(asset.path).catch((error: unknown) =>
              useGalleryStore.setState({ error: String(error) }),
            );
          }}
          title="滚轮缩放查看原图细节 · 双击全屏 · 右键定位原图"
        >
          {asset.content_hash ? (
            <DetailPreview asset={asset} onDoubleClick={onOpen} compact />
          ) : (
            <span className="text-xs text-[var(--text-faint)]">无预览</span>
          )}
          <button
            type="button"
            onClick={onOpen}
            className="absolute bottom-2 right-2 z-10 rounded-md border border-white/20 bg-black/55 px-2 py-1 text-[11px] text-white/85 hover:bg-black/75"
            title="全屏查看"
          >
            全屏查看
          </button>
        </div>

        <div className="px-3 pt-3">
          <div className="truncate text-sm font-medium" title={asset.filename}>
            {asset.filename}
          </div>
          <div
            className="mt-0.5 break-words text-xs text-[var(--text-faint)]"
            title={`${asset.folder} · ${fmtDims(asset.width, asset.height)} · ${formatSize(asset.size)}`}
          >
            {asset.folder} · {fmtDims(asset.width, asset.height)} ·{" "}
            {formatSize(asset.size)}
          </div>
        </div>

        <div className="flex items-center gap-1 px-3 pt-3">
          {[1, 2, 3, 4, 5].map((n) => (
            <button
              key={n}
              onClick={() =>
                void setRating(asset.id, asset.rating === n ? 0 : n)
              }
              title={`${n} 星`}
            >
              <Star
                size={16}
                className={
                  n <= asset.rating
                    ? "fill-[var(--star)] text-[var(--star)]"
                    : "text-[var(--text-faint)] hover:text-[var(--text-muted)]"
                }
              />
            </button>
          ))}
        </div>

        <div className="mt-3 border-t border-[var(--border)] px-3 pt-3">
          <div className="mb-1.5 text-[11px] font-medium text-[var(--text-faint)]">
            标签
          </div>
          <div className="flex flex-wrap gap-1">
            {validTags.map((t) => (
              <span
                key={t}
                className="flex max-w-full min-w-0 items-center gap-1 rounded-full bg-[var(--accent-soft)] px-2 py-0.5 text-[11px] text-[var(--accent)]"
              >
                <span className="min-w-0 truncate" title={`#${t}`}>
                  #{t}
                </span>
                <button
                  onClick={() =>
                    void saveTags(
                      asset.id,
                      validTags.filter((x) => x !== t),
                    )
                  }
                  className="shrink-0 hover:text-[var(--text)]"
                  title={`移除标签 ${t}`}
                >
                  <X size={10} />
                </button>
              </span>
            ))}
          </div>
          <input
            value={newTag}
            onChange={(e) => setNewTag(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && !e.nativeEvent.isComposing) addTag();
            }}
            placeholder="添加标签，回车确认"
            className="mt-2 w-full rounded-md border border-[var(--border)] bg-[var(--bg-hover)] px-2 py-1 text-xs"
          />
        </div>
      </div>

      <div className="flex shrink-0 flex-col gap-1 border-t border-[var(--border)] p-3">
        <button
          onClick={() => onAssign(asset.id)}
          disabled={assignBlocked !== null}
          title={assignBlocked ?? undefined}
          className="flex h-8 items-center justify-center gap-1.5 rounded-md bg-[var(--accent-solid)] text-sm font-medium text-white hover:bg-[var(--accent-solid-hover)] disabled:cursor-not-allowed disabled:opacity-50"
        >
          <Users size={15} />
          指派到…
        </button>
        <div className="flex gap-1">
          <button
            onClick={() => void copyPath()}
            className="flex h-7 flex-1 items-center justify-center gap-1 rounded-md border border-[var(--border)] text-xs text-[var(--text-muted)] hover:bg-[var(--bg-hover)]"
          >
            <Copy size={13} />
            {copied ? "已复制" : "复制路径"}
          </button>
          <button
            onClick={() =>
              void revealInExplorer(asset.path).catch((error: unknown) =>
                useGalleryStore.setState({ error: String(error) }),
              )
            }
            className="flex h-7 flex-1 items-center justify-center gap-1 rounded-md border border-[var(--border)] text-xs text-[var(--text-muted)] hover:bg-[var(--bg-hover)]"
          >
            <FolderOpen size={13} />
            打开位置
          </button>
        </div>
        <button
          onClick={() => onTrash(asset.id)}
          disabled={trashBlocked !== null}
          title={trashBlocked ?? undefined}
          className="flex h-7 items-center justify-center gap-1 rounded-md border border-[var(--danger)] text-xs text-[var(--danger)] hover:bg-[var(--danger)] hover:text-white disabled:cursor-not-allowed disabled:opacity-50"
        >
          <Trash2 size={13} />
          {selectedCount > 1 ? "移入回收站（当前图）" : "移入回收站"}
        </button>
      </div>
    </div>
  );
}
