import {
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type MouseEvent as ReactMouseEvent,
} from "react";
import {
  ChevronLeft,
  ChevronRight,
  Heart,
  Star,
  X,
  ZoomIn,
  ZoomOut,
} from "lucide-react";
import {
  assetTagsGet,
  assetTagsSet,
  revealInExplorer,
  thumbUrl,
  type AssetDto,
} from "@/lib/ipc";
import {
  getCachedPreviewOverview,
  makePreviewCacheKey,
  previewCancel,
  previewDataUrl,
  previewOverview,
  previewRegion,
  putCachedPreviewOverview,
  type PreviewOverviewDto,
} from "@/lib/detailPreviewIpc";
import {
  fitScale,
  REGION_MARGIN,
  REGION_ZOOM_THRESHOLD,
  rectContains,
  regionRequestKey,
  visibleSourceRect,
  type SourceRect,
} from "@/lib/detailPreviewMath";
import { displayName, formatSize, fmtDims } from "@/lib/format";
import SafeImg from "@/components/SafeImg";

const MIN_ZOOM = 1;
const MAX_ZOOM = 6;
const ZOOM_STEP = 0.25;
const REGION_DEBOUNCE_MS = 120;

// Bounded, cancellable original-pixel detail requests (shared with the
// DetailPreview pipeline). Stale responses are dropped by sequence + key.
let lightboxInstanceSeq = 0;
let lightboxTokenSeq = 0;
function makeLightboxInstanceId(): string {
  lightboxInstanceSeq += 1;
  return `lb${lightboxInstanceSeq}`;
}
function makeLightboxToken(instanceId: string, kind: "ov" | "rg"): string {
  lightboxTokenSeq += 1;
  return `${instanceId}:${kind}:${lightboxTokenSeq}`;
}

function clampZoom(z: number): number {
  return Math.min(MAX_ZOOM, Math.max(MIN_ZOOM, Math.round(z * 100) / 100));
}

// eslint-disable-next-line react-refresh/only-export-components
export function computeLightboxFittedBox(
  width: number,
  height: number,
  stageW: number,
  stageH: number,
): { width: string; height?: string; aspectRatio?: string } | null {
  if (!(width > 0 && height > 0)) return null;
  const longEdge = Math.max(width, height);
  const thumbScale = longEdge > 1280 ? 1280 / longEdge : 1;
  const targetW = width * thumbScale;
  const targetH = height * thumbScale;
  if (stageW > 0 && stageH > 0) {
    const fit = Math.min(1, stageW / targetW, stageH / targetH);
    return {
      width: `${Math.round(targetW * fit * 100) / 100}px`,
      height: `${Math.round(targetH * fit * 100) / 100}px`,
    };
  }
  return {
    width: `${Math.round(targetW)}px`,
    aspectRatio: `${width} / ${height}`,
  };
}

export default function Lightbox({
  asset,
  onClose,
  onRate,
  onToggleFavorite,
  onTagsChanged,
  onPrev,
  onNext,
  items,
  onSelect,
  readOnly = false,
  onReveal,
  reviewActions,
  onCheck,
}: {
  reviewActions?: React.ReactNode;
  onCheck?: () => void;
  readOnly?: boolean;
  onReveal?: () => Promise<void>;
  asset: AssetDto;
  onClose: () => void;
  onRate: (rating: number) => void;
  onToggleFavorite: () => void;
  onTagsChanged: () => void;
  onPrev?: () => void;
  onNext?: () => void;
  /** Optional filmstrip items for jumping between assets. */
  items?: AssetDto[];
  onSelect?: (id: number) => void;
}) {
  const [tags, setTags] = useState<string[]>([]);
  const [newTag, setNewTag] = useState("");
  const [hiReady, setHiReady] = useState(false);
  const [zoom, setZoom] = useState(1);
  const [offset, setOffset] = useState({ x: 0, y: 0 });
  const [revealError, setRevealError] = useState<string | null>(null);
  const [stageBox, setStageBox] = useState<{ w: number; h: number }>({
    w: 0,
    h: 0,
  });
  const [preview, setPreview] = useState<{
    key: string;
    dto: PreviewOverviewDto;
    src: string;
  } | null>(null);
  const [region, setRegion] = useState<{
    key: string;
    src: string;
    rect: SourceRect;
    outputWidth: number;
    outputHeight: number;
    sourceWidth: number;
    sourceHeight: number;
  } | null>(null);
  const [regionPending, setRegionPending] = useState(false);
  const [regionError, setRegionError] = useState<string | null>(null);
  const [regionRetry, setRegionRetry] = useState(0);
  const stageRef = useRef<HTMLDivElement | null>(null);
  const fsQueueRef = useRef<Promise<void>>(Promise.resolve());
  const dragRef = useRef<{
    x: number;
    y: number;
    ox: number;
    oy: number;
  } | null>(null);
  // Pointer capture retargets the trailing click to the stage itself; remember
  // that a pan happened so the backdrop click-to-close handler ignores it.
  const dragMovedRef = useRef(false);
  const previewSeqRef = useRef(0);
  const regionSeqRef = useRef(0);
  const overviewTokenRef = useRef<string | null>(null);
  const regionTokenRef = useRef<string | null>(null);
  const instanceIdRef = useRef("");
  if (!instanceIdRef.current) instanceIdRef.current = makeLightboxInstanceId();
  const previewKey = makePreviewCacheKey(
    asset.id,
    asset.content_hash,
    asset.path ?? "",
  );
  const previewKeyRef = useRef(previewKey);
  previewKeyRef.current = previewKey;
  const regionRef = useRef<typeof region>(null);
  regionRef.current = region;
  const lastRegionReqRef = useRef<{
    key: string;
    reqKey: string;
    ok: boolean;
  } | null>(null);

  const resetView = () => {
    setZoom(1);
    setOffset({ x: 0, y: 0 });
  };
  const zoomBy = (delta: number) => {
    setZoom((z) => {
      const next = clampZoom(z + delta);
      if (next === 1) setOffset({ x: 0, y: 0 });
      return next;
    });
  };

  useEffect(() => {
    let active = true;
    let exitFullscreen: (() => Promise<void>) | null = null;

    const enterFullscreen = async () => {
      try {
        const { getCurrentWindow } = await import("@tauri-apps/api/window");
        if (!active) return;
        const win = getCurrentWindow();
        const wasFullscreen = await win.isFullscreen();
        if (!active || wasFullscreen) return;
        await win.setFullscreen(true);
        if (!active) {
          await win.setFullscreen(false).catch(() => {});
          return;
        }
        exitFullscreen = () => win.setFullscreen(false);
      } catch {
        if (!active) return;
        try {
          if (document.fullscreenElement) return;
          if (typeof document.documentElement.requestFullscreen !== "function")
            return;
          await document.documentElement.requestFullscreen();
          if (!active) {
            if (document.fullscreenElement) {
              await document.exitFullscreen().catch(() => {});
            }
            return;
          }
          exitFullscreen = async () => {
            if (document.fullscreenElement) await document.exitFullscreen();
          };
        } catch {
          return;
        }
      }
    };

    fsQueueRef.current = fsQueueRef.current
      .then(async () => {
        if (active) await enterFullscreen();
      })
      .catch(() => {});

    return () => {
      active = false;
      const restore = exitFullscreen;
      exitFullscreen = null;
      if (restore) {
        fsQueueRef.current = fsQueueRef.current.then(restore).catch(() => {});
      }
    };
  }, []);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (
        e.defaultPrevented ||
        e.isComposing ||
        e.ctrlKey ||
        e.metaKey ||
        e.altKey
      )
        return;
      // Typing in the tag input (or any other control) must not trigger
      // zoom/navigation; another modal stacked above owns the keyboard.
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
        document.querySelector(
          "[role='dialog'][aria-modal='true']:not([data-lightbox-root]), [role='alertdialog'][aria-modal='true']",
        )
      )
        return;
      if (e.key === " " && onCheck) {
        e.preventDefault();
        if (!e.repeat) onCheck();
      } else if (e.key === "Escape") onClose();
      else if (e.key === "ArrowLeft" || e.key === "ArrowUp") {
        e.preventDefault();
        onPrev?.();
      } else if (e.key === "ArrowRight" || e.key === "ArrowDown") {
        e.preventDefault();
        onNext?.();
      } else if (e.key === "0" || e.key === "1") resetView();
      else if (e.key === "+" || e.key === "=") zoomBy(ZOOM_STEP);
      else if (e.key === "-") zoomBy(-ZOOM_STEP);
      else if ((e.key === "f" || e.key === "F") && !readOnly) {
        e.preventDefault();
        onToggleFavorite();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose, onPrev, onNext, onToggleFavorite, readOnly, onCheck]);

  // Reset zoom/pan/tag draft/region detail when navigating to another asset.
  useEffect(() => {
    setZoom(1);
    setOffset({ x: 0, y: 0 });
    setNewTag("");
    setTags([]);
    setRevealError(null);
    regionSeqRef.current++;
    if (regionTokenRef.current) {
      previewCancel(regionTokenRef.current);
      regionTokenRef.current = null;
    }
    regionRef.current = null;
    lastRegionReqRef.current = null;
    setRegion(null);
    setRegionPending(false);
    setRegionError(null);
    setRegionRetry(0);
  }, [asset.id]);

  // Load the fit overview (≤2048 px, DCT-scaled for huge JPEGs) and cancel
  // stale requests when flipping quickly. Local HD regions are requested on
  // demand below. If the overview is unavailable we keep the 1280 thumb.
  useEffect(() => {
    const key = previewKey;
    const previewSeq = previewSeqRef;
    const regionSeq = regionSeqRef;
    const overviewTokenRefLocal = overviewTokenRef;
    const regionTokenRefLocal = regionTokenRef;
    const seq = ++previewSeq.current;
    regionSeq.current++;
    if (overviewTokenRefLocal.current) {
      previewCancel(overviewTokenRefLocal.current);
      overviewTokenRefLocal.current = null;
    }
    if (regionTokenRefLocal.current) {
      previewCancel(regionTokenRefLocal.current);
      regionTokenRefLocal.current = null;
    }
    setPreview(null);
    regionRef.current = null;
    lastRegionReqRef.current = null;
    setRegion(null);
    setRegionPending(false);
    setRegionError(null);
    if (!asset.content_hash || asset.id <= 0) {
      return () => {
        if (previewSeq.current === seq) previewSeq.current++;
        regionSeq.current++;
      };
    }
    const cached = getCachedPreviewOverview(key);
    if (cached && cached.status === "ok") {
      const src = previewDataUrl(cached);
      if (src) {
        setPreview({ key, dto: cached, src });
        return () => {
          if (previewSeq.current === seq) previewSeq.current++;
          regionSeq.current++;
          if (regionTokenRefLocal.current) {
            previewCancel(regionTokenRefLocal.current);
            regionTokenRefLocal.current = null;
          }
        };
      }
    }
    let alive = true;
    let settled = false;
    const token = makeLightboxToken(instanceIdRef.current, "ov");
    overviewTokenRefLocal.current = token;
    previewOverview(asset.id, token)
      .then((dto) => {
        settled = true;
        if (overviewTokenRefLocal.current === token) {
          overviewTokenRefLocal.current = null;
        }
        if (!alive || seq !== previewSeq.current) return;
        if (dto.status !== "ok") return;
        const src = previewDataUrl(dto);
        if (!src) return;
        putCachedPreviewOverview(key, dto);
        setPreview({ key, dto, src });
      })
      .catch(() => {
        settled = true;
        if (overviewTokenRefLocal.current === token) {
          overviewTokenRefLocal.current = null;
        }
      });
    return () => {
      alive = false;
      if (!settled) previewCancel(token);
      if (overviewTokenRefLocal.current === token) {
        overviewTokenRefLocal.current = null;
      }
      if (regionTokenRefLocal.current) {
        previewCancel(regionTokenRefLocal.current);
        regionTokenRefLocal.current = null;
      }
      if (previewSeq.current === seq) previewSeq.current++;
      regionSeq.current++;
    };
  }, [previewKey, asset.id, asset.content_hash]);

  // Remember the current asset for async tag-save responses.
  const assetIdRef = useRef(asset.id);
  assetIdRef.current = asset.id;

  const handleContextMenu = (e: ReactMouseEvent<Element>) => {
    e.preventDefault();
    e.stopPropagation();
    const id = asset.id;
    setRevealError(null);
    void (async () => {
      try {
        if (onReveal) await onReveal();
        else await revealInExplorer(asset.path);
      } catch (err) {
        if (assetIdRef.current !== id) return;
        const detail =
          err instanceof Error
            ? err.message
            : typeof err === "string"
              ? err
              : "";
        setRevealError(detail ? `定位原图失败：${detail}` : "定位原图失败");
      }
    })();
  };

  useEffect(() => {
    if (readOnly) {
      setTags([]);
      return;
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
  }, [asset.id, readOnly]);

  // Filmstrip window: only render a bounded slice around the current asset
  // instead of every loaded item (which could be thousands).
  const currentIndex = items ? items.findIndex((a) => a.id === asset.id) : -1;
  const stripStart = currentIndex > 24 ? currentIndex - 24 : 0;
  const stripItems = items ? items.slice(stripStart, stripStart + 49) : [];
  // Latest filmstrip info for the async preview loader, kept in a ref so the
  // loader effect only re-runs when the asset itself changes (rating/favorite
  // updates replace the items array and must not reset the preview).
  const stripRef = useRef<{ items?: AssetDto[]; index: number }>({ index: -1 });
  stripRef.current = { items, index: currentIndex };

  // Show the already-cached 320 px thumbnail immediately, then swap to the
  // 1280 px preview once it has loaded. When the preview is ready, warm the
  // neighbours so ←/→ switching is instant too.
  useEffect(() => {
    setHiReady(false);
    const hash = asset.content_hash;
    if (!hash) return;
    let alive = true;
    const hi = new Image();
    hi.decoding = "async";
    hi.onload = () => {
      if (!alive) return;
      setHiReady(true);
      const { items: strip, index } = stripRef.current;
      if (strip && index >= 0) {
        for (const d of [-1, 1]) {
          const nb = strip[index + d];
          if (nb?.content_hash) {
            const pre = new Image();
            pre.src = thumbUrl(nb.content_hash, 1280);
          }
        }
      }
    };
    hi.src = thumbUrl(hash, 1280);
    return () => {
      alive = false;
      hi.onload = null;
    };
  }, [asset.id, asset.content_hash]);

  const activePreview = preview && preview.key === previewKey ? preview : null;
  const sourceW = activePreview?.dto.source_width || asset.width || 0;
  const sourceH = activePreview?.dto.source_height || asset.height || 0;

  // On-demand original-pixel detail for the visible region while zoomed in.
  // The 2048 px overview stays visible; a failed region request never blanks
  // it and can be retried explicitly.
  useEffect(() => {
    if (!activePreview) return;
    if (zoom <= REGION_ZOOM_THRESHOLD) {
      if (regionRef.current || regionPending || regionError) {
        regionSeqRef.current++;
        if (regionTokenRef.current) {
          previewCancel(regionTokenRef.current);
          regionTokenRef.current = null;
        }
        regionRef.current = null;
        lastRegionReqRef.current = null;
        setRegion(null);
        setRegionPending(false);
        setRegionError(null);
      }
      return;
    }
    if (!activePreview.dto.full_detail_available) return;
    const visible = visibleSourceRect(
      { zoom, panX: offset.x, panY: offset.y },
      activePreview.dto.source_width,
      activePreview.dto.source_height,
      stageBox.w,
      stageBox.h,
      REGION_MARGIN,
    );
    if (!visible) return;
    const cur = regionRef.current;
    if (cur && cur.key === previewKey && rectContains(cur.rect, visible)) {
      const eff =
        fitScale(
          activePreview.dto.source_width,
          activePreview.dto.source_height,
          stageBox.w,
          stageBox.h,
        ) * zoom;
      const density =
        eff > 0 && cur.rect.width > 0 && cur.rect.height > 0
          ? Math.min(
              cur.outputWidth / (cur.rect.width * eff),
              cur.outputHeight / (cur.rect.height * eff),
            )
          : 0;
      if (density >= 0.6) return;
    }
    const reqKey = regionRequestKey(previewKey, visible);
    const last = lastRegionReqRef.current;
    if (last && last.key === previewKey && last.reqKey === reqKey) {
      return;
    }
    const seqKey = previewKey;
    const timer = window.setTimeout(() => {
      if (previewKeyRef.current !== seqKey) return;
      lastRegionReqRef.current = { key: seqKey, reqKey, ok: false };
      const seq = ++regionSeqRef.current;
      if (regionTokenRef.current) previewCancel(regionTokenRef.current);
      const token = makeLightboxToken(instanceIdRef.current, "rg");
      regionTokenRef.current = token;
      setRegionError(null);
      setRegionPending(true);
      previewRegion(asset.id, visible, token)
        .then((dto) => {
          if (regionTokenRef.current === token) regionTokenRef.current = null;
          if (seq !== regionSeqRef.current || previewKeyRef.current !== seqKey)
            return;
          setRegionPending(false);
          if (dto.status !== "ok") {
            setRegionError(dto.message ?? "无法加载原图像素细节");
            return;
          }
          const src = previewDataUrl(dto);
          if (!src || dto.width <= 0 || dto.height <= 0) {
            setRegionError("原图细节数据为空");
            return;
          }
          const loaded = {
            key: seqKey,
            src,
            rect: {
              x: dto.x,
              y: dto.y,
              width: dto.width,
              height: dto.height,
            },
            outputWidth: dto.output_width,
            outputHeight: dto.output_height,
            sourceWidth: dto.source_width,
            sourceHeight: dto.source_height,
          };
          lastRegionReqRef.current = { key: seqKey, reqKey, ok: true };
          regionRef.current = loaded;
          setRegion(loaded);
          setRegionError(null);
        })
        .catch((err: unknown) => {
          if (regionTokenRef.current === token) regionTokenRef.current = null;
          if (seq !== regionSeqRef.current || previewKeyRef.current !== seqKey)
            return;
          setRegionPending(false);
          const message = err instanceof Error ? err.message : String(err);
          setRegionError(message || "无法加载原图像素细节");
        });
    }, REGION_DEBOUNCE_MS);
    return () => window.clearTimeout(timer);
  }, [
    activePreview,
    zoom,
    offset.x,
    offset.y,
    stageBox.w,
    stageBox.h,
    previewKey,
    asset.id,
    regionPending,
    regionError,
    regionRetry,
  ]);

  const saveTags = async (id: number, next: string[]) => {
    if (readOnly) return;
    setTags(next);
    try {
      await assetTagsSet(id, next);
      onTagsChanged();
    } catch {
      // Re-sync from the server; a failed replace must not keep stale state.
      // Ignore the response if the user already navigated to another image.
      try {
        const fresh = await assetTagsGet(id);
        if (assetIdRef.current === id) setTags(fresh);
      } catch {
        // ignore
      }
    }
  };

  // Hide empty / whitespace-only tags inherited from old data.
  const validTags = tags.filter((t) => t && t.trim());

  const addTag = () => {
    const t = newTag.trim();
    if (!t) return;
    setNewTag("");
    if (validTags.includes(t)) return;
    void saveTags(asset.id, [...validTags, t]);
  };

  // Measure available stage inner box so both the initial 320px preview and
  // the 1280px preview render at the exact same fitted display size.
  useLayoutEffect(() => {
    const el = stageRef.current;
    if (!el) return;
    const measure = () => {
      const cs = window.getComputedStyle(el);
      const padX =
        (parseFloat(cs.paddingLeft) || 0) + (parseFloat(cs.paddingRight) || 0);
      const padY =
        (parseFloat(cs.paddingTop) || 0) + (parseFloat(cs.paddingBottom) || 0);
      const w = Math.max(0, el.clientWidth - padX);
      const h = Math.max(0, el.clientHeight - padY);
      setStageBox((prev) => (prev.w === w && prev.h === h ? prev : { w, h }));
    };
    measure();
    if (typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver(measure);
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  // Native non-passive wheel listener (React's wheel listener is passive, so
  // preventDefault there logs a console error and the page could scroll).
  useEffect(() => {
    const el = stageRef.current;
    if (!el) return;
    const onWheel = (e: WheelEvent) => {
      e.preventDefault();
      zoomBy(e.deltaY < 0 ? ZOOM_STEP : -ZOOM_STEP);
    };
    el.addEventListener("wheel", onWheel, { passive: false });
    return () => el.removeEventListener("wheel", onWheel);
  }, []);

  const zoomed = zoom > 1;
  const fittedBox = computeLightboxFittedBox(
    sourceW,
    sourceH,
    stageBox.w,
    stageBox.h,
  );
  const baseSrc = asset.content_hash
    ? activePreview
      ? activePreview.src
      : thumbUrl(asset.content_hash, hiReady ? 1280 : 320)
    : null;
  const activeRegion =
    activePreview &&
    region &&
    region.key === previewKey &&
    sourceW > 0 &&
    sourceH > 0
      ? region
      : null;

  return (
    <div
      role="dialog"
      aria-modal="true"
      aria-label={`查看大图：${asset.filename}`}
      data-lightbox-root="true"
      data-testid="lightbox"
      data-asset-id={asset.id}
      data-readonly={readOnly ? "true" : "false"}
      data-preview-ready={activePreview ? "true" : "false"}
      data-region={activeRegion ? "true" : "false"}
      data-zoom={zoom.toFixed(2)}
      className={`fixed inset-0 z-50 flex flex-col ${readOnly ? "bg-[#101113]" : "bg-black/85"}`}
      onClick={onClose}
    >
      <div
        className="flex items-center justify-between px-5 py-3 text-white"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="min-w-0">
          <div className="truncate text-sm font-medium" title={asset.filename}>
            {asset.filename}
          </div>
          <div className="text-xs text-white/60">
            {readOnly ? (
              asset.folder ? (
                displayName(asset.folder)
              ) : (
                "图片预览"
              )
            ) : (
              <>
                {displayName(asset.folder)} ·{" "}
                {fmtDims(asset.width, asset.height)} · {formatSize(asset.size)}
              </>
            )}
            {items && items.length > 1 && currentIndex >= 0 && (
              <>
                {" · "}
                {currentIndex + 1} / {items.length}
              </>
            )}
          </div>
          <div className="mt-0.5 text-[11px] text-white/50">
            {readOnly
              ? "Esc 退出 · ↑/← 上一张 · ↓/→ 下一张 · +/- 缩放 · 0 重置"
              : "Esc 退出 · ↑/← 上一张 · ↓/→ 下一张 · F 收藏 · +/- 缩放 · 0 重置"}
          </div>
        </div>

        <div className="flex items-center gap-3">
          {!readOnly && (
            <>
              <div className="flex items-center gap-0.5">
                {[1, 2, 3, 4, 5].map((n) => (
                  <button
                    key={n}
                    onClick={() => onRate(asset.rating === n ? 0 : n)}
                    title={`${n} 星`}
                    className="p-0.5"
                  >
                    <Star
                      size={17}
                      className={
                        n <= asset.rating
                          ? "fill-[var(--warning)] text-[var(--warning)]"
                          : "text-white/40 hover:text-white/70"
                      }
                    />
                  </button>
                ))}
              </div>

              <button
                onClick={onToggleFavorite}
                aria-pressed={asset.favorite === 1}
                title={asset.favorite === 1 ? "取消收藏 (F)" : "收藏 (F)"}
                className="flex h-8 items-center gap-1.5 rounded-md px-2 text-xs text-white/85 hover:bg-white/15"
              >
                <Heart
                  size={18}
                  className={
                    asset.favorite === 1
                      ? "fill-[var(--danger)] text-[var(--danger)]"
                      : "text-white/70"
                  }
                />
                <span>{asset.favorite === 1 ? "已收藏" : "收藏"}</span>
              </button>
            </>
          )}

          <div className="flex items-center gap-0.5 rounded-md border border-white/20 px-1">
            <button
              onClick={() => zoomBy(-ZOOM_STEP)}
              title="缩小 (-)"
              className="p-1 text-white/80 hover:text-white disabled:opacity-30"
              disabled={!zoomed}
            >
              <ZoomOut size={15} />
            </button>
            <button
              onClick={resetView}
              title="重置缩放 (0)"
              className="min-w-[44px] px-1 text-center text-[11px] text-white/80 hover:text-white"
            >
              {Math.round(zoom * 100)}%
            </button>
            <button
              onClick={() => zoomBy(ZOOM_STEP)}
              title="放大 (+)"
              className="p-1 text-white/80 hover:text-white"
            >
              <ZoomIn size={15} />
            </button>
          </div>

          <button
            onClick={onPrev}
            disabled={!onPrev}
            title="上一张 (↑ / ←)"
            className="flex h-8 w-8 items-center justify-center rounded-md text-white/80 hover:bg-white/15 disabled:opacity-30"
          >
            <ChevronLeft size={20} />
          </button>
          <button
            onClick={onNext}
            disabled={!onNext}
            title="下一张 (↓ / →)"
            className="flex h-8 w-8 items-center justify-center rounded-md text-white/80 hover:bg-white/15 disabled:opacity-30"
          >
            <ChevronRight size={20} />
          </button>
          <button
            onClick={onClose}
            title="关闭 (Esc)"
            className="flex h-8 w-8 items-center justify-center rounded-md hover:bg-white/15"
          >
            <X size={20} />
          </button>
        </div>
      </div>

      <div
        ref={stageRef}
        data-testid="lightbox-viewport"
        className={`relative flex flex-1 items-center justify-center overflow-hidden px-6 pb-2 ${
          zoomed ? "cursor-grab active:cursor-grabbing" : ""
        }`}
        onClick={(e) => {
          e.stopPropagation();
          if (dragMovedRef.current) {
            dragMovedRef.current = false;
            return;
          }
          // Clicking the dark backdrop around the image closes the viewer.
          if (e.target === e.currentTarget) onClose();
        }}
        onDoubleClick={() => {
          if (zoomed) resetView();
          else {
            setZoom(2);
            setOffset({ x: 0, y: 0 });
          }
        }}
        onPointerDown={(e) => {
          if (!zoomed) return;
          dragMovedRef.current = false;
          dragRef.current = {
            x: e.clientX,
            y: e.clientY,
            ox: offset.x,
            oy: offset.y,
          };
          (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
        }}
        onPointerMove={(e) => {
          const d = dragRef.current;
          if (!d) return;
          const dx = e.clientX - d.x;
          const dy = e.clientY - d.y;
          if (Math.abs(dx) > 2 || Math.abs(dy) > 2) dragMovedRef.current = true;
          setOffset({ x: d.ox + dx, y: d.oy + dy });
        }}
        onPointerUp={() => {
          dragRef.current = null;
        }}
      >
        {asset.content_hash && baseSrc ? (
          fittedBox ? (
            <div
              data-testid="lightbox-stage"
              className={`relative select-none ${reviewActions ? "h-full w-full" : ""}`}
              style={{
                ...fittedBox,
                transform: `translate(${offset.x}px, ${offset.y}px) scale(${zoom})`,
              }}
              onContextMenu={handleContextMenu}
            >
              <SafeImg
                data-testid="lightbox-base-img"
                src={baseSrc}
                alt={asset.filename}
                draggable={false}
                decoding="async"
                className="h-full w-full select-none object-contain"
              />
              {activeRegion && (
                <img
                  data-testid="lightbox-region"
                  className="pointer-events-none absolute select-none"
                  src={activeRegion.src}
                  alt=""
                  draggable={false}
                  style={{
                    left: `${(activeRegion.rect.x / sourceW) * 100}%`,
                    top: `${(activeRegion.rect.y / sourceH) * 100}%`,
                    width: `${(activeRegion.rect.width / sourceW) * 100}%`,
                    height: `${(activeRegion.rect.height / sourceH) * 100}%`,
                    objectFit: "fill",
                  }}
                />
              )}
            </div>
          ) : (
            <SafeImg
              data-testid="lightbox-base-img"
              src={baseSrc}
              alt={asset.filename}
              draggable={false}
              decoding="async"
              onContextMenu={handleContextMenu}
              style={{
                transform: `translate(${offset.x}px, ${offset.y}px) scale(${zoom})`,
              }}
              className={`max-h-full max-w-full select-none object-contain ${reviewActions ? "h-full w-full" : ""}`}
            />
          )
        ) : (
          <p className="text-white/60">该图片没有可用的缩略图。</p>
        )}
        {activePreview &&
          (regionPending || regionError) &&
          zoom > REGION_ZOOM_THRESHOLD && (
            <div
              className="absolute bottom-3 left-1/2 z-10 max-w-[90%] -translate-x-1/2 rounded-md bg-black/80 px-3 py-1.5 text-center text-xs text-white shadow-lg"
              role="status"
              onClick={(e) => e.stopPropagation()}
            >
              {regionError ? (
                <button
                  type="button"
                  className="text-amber-200 hover:underline"
                  onClick={() => {
                    lastRegionReqRef.current = null;
                    setRegionError(null);
                    setRegionPending(false);
                    setRegionRetry((n) => n + 1);
                  }}
                  title={regionError}
                >
                  原图细节加载失败，点击重试
                </button>
              ) : (
                <span className="text-white/70">正在加载原图细节…</span>
              )}
            </div>
          )}
        {revealError && (
          <div
            role="alert"
            className="pointer-events-none absolute bottom-3 left-1/2 max-w-[90%] -translate-x-1/2 rounded-md bg-black/85 px-3 py-1.5 text-center text-xs text-red-200 shadow-lg"
          >
            {revealError}
          </div>
        )}
      </div>

      {reviewActions && (
        <div className="flex shrink-0 flex-wrap items-center justify-center gap-3 bg-black/60 px-4 py-2 text-sm text-white"
          onClick={(e) => e.stopPropagation()}>{reviewActions}</div>
      )}

      {/* Filmstrip (bounded window around the current asset) */}
      {items && items.length > 1 && onSelect && (
        <div
          className="flex shrink-0 gap-1.5 overflow-x-auto px-5 pb-2"
          onClick={(e) => e.stopPropagation()}
        >
          {stripItems.map((it) => (
            <button
              key={it.id}
              onClick={() => onSelect(it.id)}
              title={it.filename}
              className={`h-11 w-11 shrink-0 overflow-hidden rounded border-2 ${
                it.id === asset.id
                  ? "border-white"
                  : "border-transparent opacity-60 hover:opacity-100"
              }`}
            >
              {it.content_hash ? (
                <SafeImg
                  src={thumbUrl(it.content_hash, 320)}
                  alt={it.filename}
                  loading="lazy"
                  decoding="async"
                  className="h-full w-full object-cover"
                />
              ) : (
                <div className="h-full w-full bg-white/10" />
              )}
            </button>
          ))}
        </div>
      )}

      {/* Tags */}
      {!readOnly && (
        <div
          className="flex flex-wrap items-center gap-2 px-5 pb-4 pt-2"
          onClick={(e) => e.stopPropagation()}
        >
          {validTags.map((t) => (
            <span
              key={t}
              className="flex max-w-full min-w-0 items-center gap-1 rounded-full bg-white/15 px-2.5 py-1 text-xs text-white"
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
                className="shrink-0 text-white/70 hover:text-white"
                title={`移除标签 ${t}`}
              >
                <X size={12} />
              </button>
            </span>
          ))}
          <input
            value={newTag}
            onChange={(e) => setNewTag(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && !e.nativeEvent.isComposing) addTag();
            }}
            placeholder="添加标签，回车确认"
            className="w-44 rounded-full border border-white/25 bg-transparent px-3 py-1 text-xs text-white placeholder:text-white/40 focus:border-white/50 focus:outline-none"
          />
        </div>
      )}
    </div>
  );
}
