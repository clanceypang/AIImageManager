import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type PointerEvent as ReactPointerEvent,
} from "react";
import {
  ChevronLeft,
  ChevronRight,
  Minus,
  Plus,
  RotateCcw,
  ShieldOff,
  X,
} from "lucide-react";
import {
  previewCancel,
  previewDataUrl,
  previewStatusTitle,
  trashPreviewOverview,
  trashPreviewRegion,
  type PreviewOverviewDto,
} from "@/lib/detailPreviewIpc";
import {
  clampPan,
  fitScale,
  MIN_ZOOM,
  REGION_MARGIN,
  REGION_ZOOM_THRESHOLD,
  regionRequestKey,
  rectContains,
  visibleSourceRect,
  zoomAtPoint,
  type Size,
  type SourceRect,
  type ViewState,
} from "@/lib/detailPreviewMath";
import { thumbUrl } from "@/lib/ipc";
import { displayName } from "@/lib/format";
import SafeImg from "@/components/SafeImg";
import { useUiStore } from "@/stores/ui";
import "./trash.css";

export interface TrashViewerItem {
  key: string;
  opId: string;
  seq: number;
  assetId: number | null;
  filename: string;
  folder: string;
  contentHash: string | null;
}

const MAX_TRASH_ZOOM = 6;
const ZOOM_BUTTON_STEP = 0.5;
const REGION_DEBOUNCE_MS = 120;

let viewerInstanceSeq = 0;
let viewerTokenSeq = 0;
function makeViewerInstanceId(): string {
  viewerInstanceSeq += 1;
  return `trv${viewerInstanceSeq}`;
}
function makeViewerToken(instanceId: string, kind: "ov" | "rg"): string {
  viewerTokenSeq += 1;
  return `${instanceId}:${kind}:${viewerTokenSeq}`;
}

function clampTrashZoom(z: number): number {
  if (!Number.isFinite(z)) return MIN_ZOOM;
  return Math.min(MAX_TRASH_ZOOM, Math.max(MIN_ZOOM, Math.round(z * 1000) / 1000));
}

type OverviewState =
  | { key: string; phase: "loading" }
  | { key: string; phase: "ready"; dto: PreviewOverviewDto; src: string }
  | { key: string; phase: "error"; status: string; message: string };

interface RegionLoaded {
  key: string;
  src: string;
  rect: SourceRect;
  outputWidth: number;
  outputHeight: number;
}

/**
 * Read-only large-image viewer for the recycle bin. Purely presentational
 * around the hardened `trash_preview_overview` / `trash_preview_region`
 * commands: no reveal, rating, favorite, tag, restore or delete actions exist
 * here, and nothing in this component writes to the database or library.
 */
export default function TrashViewer({
  items,
  currentKey,
  onSelect,
  onClose,
}: {
  items: TrashViewerItem[];
  currentKey: string;
  onSelect: (key: string) => void;
  onClose: () => void;
}) {
  const privacy = useUiStore((s) => s.privacy);
  const index = items.findIndex((it) => it.key === currentKey);
  const item = index >= 0 ? items[index] : null;
  const itemKey = item?.key ?? "";
  const itemKeyRef = useRef(itemKey);
  itemKeyRef.current = itemKey;

  const rootRef = useRef<HTMLDivElement | null>(null);
  const viewportRef = useRef<HTMLDivElement | null>(null);
  const instanceRef = useRef("");
  if (!instanceRef.current) instanceRef.current = makeViewerInstanceId();

  const [box, setBox] = useState<Size>({ width: 0, height: 0 });
  const [view, setView] = useState<ViewState>({ zoom: 1, panX: 0, panY: 0 });
  const viewRef = useRef(view);
  viewRef.current = view;
  const [dragging, setDragging] = useState(false);
  const dragRef = useRef<{
    pointerId: number;
    startX: number;
    startY: number;
    panX: number;
    panY: number;
    boxW: number;
    boxH: number;
  } | null>(null);

  const [overview, setOverview] = useState<OverviewState>({
    key: "",
    phase: "loading",
  });
  const [retryNonce, setRetryNonce] = useState(0);
  const [region, setRegion] = useState<RegionLoaded | null>(null);
  const [regionPending, setRegionPending] = useState(false);
  const [regionError, setRegionError] = useState<string | null>(null);
  const [regionRetry, setRegionRetry] = useState(0);

  const overviewSeqRef = useRef(0);
  const regionSeqRef = useRef(0);
  const overviewTokenRef = useRef<string | null>(null);
  const regionTokenRef = useRef<string | null>(null);
  const regionRef = useRef<RegionLoaded | null>(null);
  regionRef.current = region;
  const lastRegionReqRef = useRef<{
    key: string;
    reqKey: string;
    ok: boolean;
  } | null>(null);

  const activeOverview: OverviewState = useMemo(
    () =>
      overview.key === itemKey && itemKey
        ? overview
        : { key: itemKey, phase: "loading" },
    [overview, itemKey],
  );
  const overviewRef = useRef<OverviewState>(activeOverview);
  overviewRef.current = activeOverview;
  const ready = activeOverview.phase === "ready";

  const applyView = useCallback((next: ViewState) => {
    viewRef.current = next;
    setView(next);
  }, []);

  const resetView = useCallback(() => {
    applyView({ zoom: MIN_ZOOM, panX: 0, panY: 0 });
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
  }, [applyView]);

  // Focus the overlay so keyboard navigation/zoom is scoped to the viewer.
  useEffect(() => {
    rootRef.current?.focus({ preventScroll: true });
  }, []);

  // Load the verified overview whenever the selected item changes. Stale or
  // cancelled responses can never overwrite the current item.
  useEffect(() => {
    const key = itemKey;
    const overviewSeq = overviewSeqRef;
    const regionSeq = regionSeqRef;
    const overviewTokenRefLocal = overviewTokenRef;
    const regionTokenRefLocal = regionTokenRef;
    const seq = ++overviewSeq.current;
    regionSeq.current++;
    if (overviewTokenRefLocal.current) {
      previewCancel(overviewTokenRefLocal.current);
      overviewTokenRefLocal.current = null;
    }
    if (regionTokenRefLocal.current) {
      previewCancel(regionTokenRefLocal.current);
      regionTokenRefLocal.current = null;
    }
    dragRef.current = null;
    setDragging(false);
    viewRef.current = { zoom: MIN_ZOOM, panX: 0, panY: 0 };
    setView({ zoom: MIN_ZOOM, panX: 0, panY: 0 });
    regionRef.current = null;
    lastRegionReqRef.current = null;
    setRegion(null);
    setRegionPending(false);
    setRegionError(null);
    setRegionRetry(0);
    if (!item) {
      return () => {
        if (overviewSeq.current === seq) overviewSeq.current++;
        regionSeq.current++;
      };
    }
    const opId = item.opId;
    const itemSeq = item.seq;
    setOverview({ key, phase: "loading" });
    let alive = true;
    let settled = false;
    const token = makeViewerToken(instanceRef.current, "ov");
    overviewTokenRefLocal.current = token;
    trashPreviewOverview(opId, itemSeq, token)
      .then((dto) => {
        settled = true;
        if (overviewTokenRefLocal.current === token) {
          overviewTokenRefLocal.current = null;
        }
        if (!alive || seq !== overviewSeq.current || itemKeyRef.current !== key)
          return;
        if (dto.status !== "ok") {
          setOverview({
            key,
            phase: "error",
            status: dto.status || "unavailable",
            message: dto.message ?? "无法加载回收站图片预览",
          });
          return;
        }
        const src = previewDataUrl(dto);
        if (!src) {
          setOverview({
            key,
            phase: "error",
            status: "decode_failed",
            message: "预览数据为空",
          });
          return;
        }
        setOverview({ key, phase: "ready", dto, src });
      })
      .catch((err: unknown) => {
        settled = true;
        if (overviewTokenRefLocal.current === token) {
          overviewTokenRefLocal.current = null;
        }
        if (!alive || seq !== overviewSeq.current || itemKeyRef.current !== key)
          return;
        const message = err instanceof Error ? err.message : String(err);
        setOverview({
          key,
          phase: "error",
          status: "decode_failed",
          message: message || "无法加载回收站图片预览",
        });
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
      if (overviewSeq.current === seq) overviewSeq.current++;
      regionSeq.current++;
    };
  }, [item, itemKey, retryNonce]);

  // Keep the viewport size tracked for fit/pan/region math.
  useEffect(() => {
    const el = viewportRef.current;
    if (!el) return;
    const measure = () => {
      const rect = el.getBoundingClientRect();
      const width = Math.max(0, Math.round(rect.width));
      const height = Math.max(0, Math.round(rect.height));
      setBox((prev) =>
        prev.width === width && prev.height === height
          ? prev
          : { width, height },
      );
    };
    measure();
    if (typeof ResizeObserver !== "undefined") {
      const ro = new ResizeObserver(measure);
      ro.observe(el);
      return () => ro.disconnect();
    }
    window.addEventListener("resize", measure);
    return () => window.removeEventListener("resize", measure);
  }, [itemKey]);

  // Wheel zoom (1x..6x) around the pointer. Native non-passive listener so the
  // page behind the viewer never scrolls while zooming.
  useEffect(() => {
    const el = viewportRef.current;
    if (!el) return;
    const onWheel = (e: WheelEvent) => {
      const ov = overviewRef.current;
      if (ov.phase !== "ready" || ov.key !== itemKeyRef.current) return;
      e.preventDefault();
      const rect = el.getBoundingClientRect();
      if (rect.width <= 0 || rect.height <= 0) return;
      const delta = e.deltaMode === 1 ? e.deltaY * 16 : e.deltaY;
      const factor = Math.exp(-delta * 0.0015);
      const cur = viewRef.current;
      applyView(
        zoomAtPoint(
          cur,
          cur.zoom * factor,
          e.clientX - rect.left,
          e.clientY - rect.top,
          ov.dto.source_width,
          ov.dto.source_height,
          rect.width,
          rect.height,
          MAX_TRASH_ZOOM,
        ),
      );
    };
    el.addEventListener("wheel", onWheel, { passive: false });
    return () => el.removeEventListener("wheel", onWheel);
  }, [applyView]);

  const zoomStep = useCallback(
    (delta: number) => {
      const ov = overviewRef.current;
      if (ov.phase !== "ready") return;
      const el = viewportRef.current;
      const rect = el?.getBoundingClientRect();
      if (!rect || rect.width <= 0 || rect.height <= 0) return;
      const cur = viewRef.current;
      const next = clampTrashZoom(cur.zoom + delta);
      if (next <= MIN_ZOOM) {
        resetView();
        return;
      }
      applyView(
        zoomAtPoint(
          cur,
          next,
          rect.width / 2,
          rect.height / 2,
          ov.dto.source_width,
          ov.dto.source_height,
          rect.width,
          rect.height,
          MAX_TRASH_ZOOM,
        ),
      );
    },
    [applyView, resetView],
  );

  // On-demand original-pixel detail while zoomed; failures keep the overview.
  useEffect(() => {
    if (activeOverview.phase !== "ready") return;
    if (view.zoom <= REGION_ZOOM_THRESHOLD) {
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
    if (!activeOverview.dto.full_detail_available || !item) return;
    const visible = visibleSourceRect(
      view,
      activeOverview.dto.source_width,
      activeOverview.dto.source_height,
      box.width,
      box.height,
      REGION_MARGIN,
    );
    if (!visible) return;
    const cur = regionRef.current;
    if (
      cur &&
      cur.key === itemKey &&
      rectContains(cur.rect, visible)
    ) {
      const eff =
        fitScale(
          activeOverview.dto.source_width,
          activeOverview.dto.source_height,
          box.width,
          box.height,
        ) * view.zoom;
      const density =
        eff > 0 && cur.rect.width > 0 && cur.rect.height > 0
          ? Math.min(
              cur.outputWidth / (cur.rect.width * eff),
              cur.outputHeight / (cur.rect.height * eff),
            )
          : 0;
      if (density >= 0.6) return;
    }
    const reqKey = regionRequestKey(itemKey, visible);
    const last = lastRegionReqRef.current;
    if (last && last.key === itemKey && last.reqKey === reqKey) {
      return;
    }
    const seqKey = itemKey;
    const opId = item.opId;
    const itemSeq = item.seq;
    const timer = window.setTimeout(() => {
      if (itemKeyRef.current !== seqKey) return;
      lastRegionReqRef.current = { key: seqKey, reqKey, ok: false };
      const seq = ++regionSeqRef.current;
      if (regionTokenRef.current) previewCancel(regionTokenRef.current);
      const token = makeViewerToken(instanceRef.current, "rg");
      regionTokenRef.current = token;
      setRegionError(null);
      setRegionPending(true);
      trashPreviewRegion(opId, itemSeq, visible, token)
        .then((dto) => {
          if (regionTokenRef.current === token) regionTokenRef.current = null;
          if (seq !== regionSeqRef.current || itemKeyRef.current !== seqKey)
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
          const loaded: RegionLoaded = {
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
          };
          lastRegionReqRef.current = { key: seqKey, reqKey, ok: true };
          regionRef.current = loaded;
          setRegion(loaded);
          setRegionError(null);
        })
        .catch((err: unknown) => {
          if (regionTokenRef.current === token) regionTokenRef.current = null;
          if (seq !== regionSeqRef.current || itemKeyRef.current !== seqKey)
            return;
          setRegionPending(false);
          const message = err instanceof Error ? err.message : String(err);
          setRegionError(message || "无法加载原图像素细节");
        });
    }, REGION_DEBOUNCE_MS);
    return () => window.clearTimeout(timer);
  }, [
    activeOverview,
    view,
    box.width,
    box.height,
    item,
    itemKey,
    regionPending,
    regionError,
    regionRetry,
  ]);

  // Read-only keyboard contract: Esc closes, ←/→ switch within the flat list,
  // +/-/0 zoom. Never toggles checkboxes or writes anything.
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
          "[role='dialog'][aria-modal='true']:not([data-trash-viewer]), [role='alertdialog'][aria-modal='true']",
        )
      )
        return;
      if (e.key === "Escape") {
        e.preventDefault();
        onClose();
      } else if (e.key === "ArrowLeft") {
        e.preventDefault();
        if (index > 0) onSelect(items[index - 1].key);
      } else if (e.key === "ArrowRight") {
        e.preventDefault();
        if (index >= 0 && index < items.length - 1) {
          onSelect(items[index + 1].key);
        }
      } else if (e.key === "0" || e.key === "1") {
        e.preventDefault();
        resetView();
      } else if (e.key === "+" || e.key === "=") {
        e.preventDefault();
        zoomStep(ZOOM_BUTTON_STEP);
      } else if (e.key === "-") {
        e.preventDefault();
        zoomStep(-ZOOM_BUTTON_STEP);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [items, index, onClose, onSelect, resetView, zoomStep]);

  // Wheel/drag zoomed pointer handlers.
  const onPointerDown = (e: ReactPointerEvent<HTMLDivElement>) => {
    if (e.button !== 0 || !ready) return;
    const cur = viewRef.current;
    if (cur.zoom <= MIN_ZOOM) return;
    dragRef.current = {
      pointerId: e.pointerId,
      startX: e.clientX,
      startY: e.clientY,
      panX: cur.panX,
      panY: cur.panY,
      boxW: box.width,
      boxH: box.height,
    };
    try {
      e.currentTarget.setPointerCapture(e.pointerId);
    } catch {
      // Pointer capture is best-effort.
    }
    setDragging(true);
  };

  const onPointerMove = (e: ReactPointerEvent<HTMLDivElement>) => {
    const d = dragRef.current;
    if (!d || d.pointerId !== e.pointerId) return;
    if (activeOverview.phase !== "ready") return;
    const p = clampPan(
      viewRef.current.zoom,
      d.panX + (e.clientX - d.startX),
      d.panY + (e.clientY - d.startY),
      activeOverview.dto.source_width,
      activeOverview.dto.source_height,
      d.boxW,
      d.boxH,
    );
    applyView({ ...viewRef.current, panX: p.x, panY: p.y });
  };

  const endDrag = (e: ReactPointerEvent<HTMLDivElement>) => {
    const d = dragRef.current;
    if (!d || d.pointerId !== e.pointerId) return;
    dragRef.current = null;
    setDragging(false);
    try {
      if (e.currentTarget.hasPointerCapture(e.pointerId)) {
        e.currentTarget.releasePointerCapture(e.pointerId);
      }
    } catch {
      // ignore
    }
  };

  if (!item) return null;

  const srcW = ready ? activeOverview.dto.source_width : 0;
  const srcH = ready ? activeOverview.dto.source_height : 0;
  const fit = ready ? fitScale(srcW, srcH, box.width, box.height) : 0;
  const maxZoom = MAX_TRASH_ZOOM;
  const rawView =
    activeOverview.key === itemKey
      ? view
      : { zoom: MIN_ZOOM, panX: 0, panY: 0 };
  const activeView =
    ready && rawView.zoom > MIN_ZOOM && box.width > 0 && box.height > 0
      ? (() => {
          const p = clampPan(
            rawView.zoom,
            rawView.panX,
            rawView.panY,
            srcW,
            srcH,
            box.width,
            box.height,
          );
          return p.x === rawView.panX && p.y === rawView.panY
            ? rawView
            : { zoom: rawView.zoom, panX: p.x, panY: p.y };
        })()
      : rawView;
  const dispW = srcW * fit * activeView.zoom;
  const dispH = srcH * fit * activeView.zoom;
  const originX = (box.width - dispW) / 2 + activeView.panX;
  const originY = (box.height - dispH) / 2 + activeView.panY;
  const zoomed = activeView.zoom > MIN_ZOOM;
  const showStage = ready && box.width > 0 && box.height > 0 && dispW > 0;
  const activeRegion =
    ready && region && region.key === itemKey && srcW > 0 && srcH > 0
      ? region
      : null;
  const thumbSrc = item.contentHash ? thumbUrl(item.contentHash, 1280) : null;
  const prevItem = index > 0 ? items[index - 1] : null;
  const nextItem = index >= 0 && index < items.length - 1 ? items[index + 1] : null;

  return (
    <div
      ref={rootRef}
      role="dialog"
      aria-modal="true"
      aria-label={
        privacy ? "回收站只读预览" : `回收站只读预览：${item.filename}`
      }
      data-testid="trash-viewer"
      data-trash-viewer="true"
      data-key={itemKey}
      data-op-id={item.opId}
      data-seq={item.seq}
      data-privacy={privacy ? "true" : "false"}
      data-status={
        activeOverview.phase === "ready"
          ? "ready"
          : activeOverview.phase === "error"
            ? activeOverview.status
            : "loading"
      }
      data-zoom={activeView.zoom.toFixed(2)}
      tabIndex={-1}
      className="trash-viewer fixed inset-0 z-50 flex flex-col bg-[#0d0f12] text-white outline-none select-none"
    >
      <div
        className="flex shrink-0 items-center gap-3 border-b border-white/10 px-4 py-2.5"
        onClick={(e) => e.stopPropagation()}
      >
        <span
          data-testid="trash-viewer-readonly-badge"
          className="flex shrink-0 items-center gap-1 rounded-full border border-amber-300/40 bg-amber-300/10 px-2 py-0.5 text-[11px] font-medium text-amber-200"
        >
          <ShieldOff size={12} />
          回收站 / 只读预览
        </span>
        <div className="min-w-0 flex-1">
          <div
            className="truncate text-sm font-medium"
            title={privacy ? undefined : item.filename}
          >
            {privacy ? "隐私模式已开启" : item.filename}
          </div>
          <div className="truncate text-[11px] text-white/55">
            {privacy ? "回收站 / 只读预览" : displayName(item.folder)}
            {" · "}
            {index + 1} / {items.length}
            {" · Esc 退出 · ←/→ 切换 · 滚轮缩放 1×–6× · 拖动查看"}
          </div>
        </div>

        <div className="flex shrink-0 items-center gap-0.5 rounded-md border border-white/20 px-1">
          <button
            type="button"
            onClick={() => zoomStep(-ZOOM_BUTTON_STEP)}
            disabled={!ready || !zoomed}
            title="缩小 (-)"
            aria-label="缩小"
            className="p-1 text-white/80 hover:text-white disabled:opacity-30"
          >
            <Minus size={15} />
          </button>
          <span
            data-testid="trash-viewer-zoom"
            className="min-w-[46px] text-center text-[11px] tabular-nums text-white/85"
          >
            {Math.round(activeView.zoom * 100)}%
          </span>
          <button
            type="button"
            onClick={() => zoomStep(ZOOM_BUTTON_STEP)}
            disabled={!ready || activeView.zoom >= maxZoom - 1e-6}
            title="放大 (+)"
            aria-label="放大"
            className="p-1 text-white/80 hover:text-white disabled:opacity-30"
          >
            <Plus size={15} />
          </button>
          <button
            type="button"
            onClick={resetView}
            disabled={!ready}
            title="适应窗口 (0)"
            aria-label="适应窗口"
            className="flex items-center gap-1 px-1.5 py-1 text-[11px] text-white/80 hover:text-white disabled:opacity-30"
          >
            <RotateCcw size={12} />
            复位
          </button>
        </div>

        <button
          type="button"
          onClick={() => prevItem && onSelect(prevItem.key)}
          disabled={!prevItem}
          title="上一张 (←)"
          aria-label="上一张"
          data-testid="trash-viewer-prev"
          className="flex h-8 w-8 items-center justify-center rounded-md text-white/80 hover:bg-white/15 disabled:opacity-30"
        >
          <ChevronLeft size={20} />
        </button>
        <button
          type="button"
          onClick={() => nextItem && onSelect(nextItem.key)}
          disabled={!nextItem}
          title="下一张 (→)"
          aria-label="下一张"
          data-testid="trash-viewer-next"
          className="flex h-8 w-8 items-center justify-center rounded-md text-white/80 hover:bg-white/15 disabled:opacity-30"
        >
          <ChevronRight size={20} />
        </button>
        <button
          type="button"
          onClick={onClose}
          title="关闭 (Esc)"
          aria-label="关闭预览"
          data-testid="trash-viewer-close"
          className="flex h-8 w-8 items-center justify-center rounded-md text-white/85 hover:bg-white/15"
        >
          <X size={20} />
        </button>
      </div>

      <div
        ref={viewportRef}
        data-testid="trash-viewer-viewport"
        className={`relative flex-1 overflow-hidden ${
          dragging
            ? "cursor-grabbing"
            : zoomed
              ? "cursor-grab"
              : ""
        }`}
        onPointerDown={onPointerDown}
        onPointerMove={onPointerMove}
        onPointerUp={endDrag}
        onPointerCancel={endDrag}
        onLostPointerCapture={endDrag}
        onDoubleClick={(e) => {
          if (!ready) return;
          if (zoomed) {
            resetView();
          } else {
            const rect = e.currentTarget.getBoundingClientRect();
            applyView(
              zoomAtPoint(
                { zoom: MIN_ZOOM, panX: 0, panY: 0 },
                2,
                e.clientX - rect.left,
                e.clientY - rect.top,
                srcW,
                srcH,
                rect.width,
                rect.height,
                MAX_TRASH_ZOOM,
              ),
            );
          }
        }}
      >
        {activeOverview.phase === "loading" && thumbSrc && (
          <SafeImg
            src={thumbSrc}
            alt=""
            draggable={false}
            className="trash-viewer-img pointer-events-none absolute inset-0 h-full w-full object-contain opacity-45"
          />
        )}
        {showStage && (
          <div
            data-testid="trash-viewer-stage"
            className="trash-viewer-stage absolute"
            style={{
              left: originX,
              top: originY,
              width: dispW,
              height: dispH,
            }}
          >
            <SafeImg
              data-testid="trash-viewer-base-img"
              src={activeOverview.src}
              alt={privacy ? "" : item.filename}
              draggable={false}
              className="trash-viewer-img pointer-events-none absolute inset-0 h-full w-full object-fill"
              onError={() =>
                setOverview({
                  key: itemKey,
                  phase: "error",
                  status: "decode_failed",
                  message: "浏览器无法显示回收站预览图",
                })
              }
            />
            {activeRegion && (
              <img
                data-testid="trash-viewer-region"
                className="trash-viewer-img pointer-events-none absolute select-none"
                src={activeRegion.src}
                alt=""
                draggable={false}
                style={{
                  left: `${(activeRegion.rect.x / srcW) * 100}%`,
                  top: `${(activeRegion.rect.y / srcH) * 100}%`,
                  width: `${(activeRegion.rect.width / srcW) * 100}%`,
                  height: `${(activeRegion.rect.height / srcH) * 100}%`,
                  objectFit: "fill",
                }}
              />
            )}
          </div>
        )}
        {activeOverview.phase === "loading" && (
          <div
            className="pointer-events-none absolute inset-0 flex flex-col items-center justify-center gap-2 text-xs text-white/60"
            role="status"
            aria-live="polite"
          >
            <span className="h-5 w-5 animate-spin rounded-full border-2 border-white/20 border-t-[var(--accent)]" />
            <span>正在读取回收站文件…</span>
          </div>
        )}
        {activeOverview.phase === "error" && (
          <div
            data-testid="trash-viewer-error"
            className="absolute inset-0 flex items-center justify-center p-6"
            role="alert"
          >
            <div className="max-w-sm rounded-xl border border-white/15 bg-[#161a1f] px-5 py-4 text-center shadow-2xl">
              <div className="text-sm font-semibold text-amber-200">
                回收站文件不可用
              </div>
              <div className="mt-2 break-words text-xs leading-relaxed text-white/65">
                {previewStatusTitle(activeOverview.status)}：{activeOverview.message}
              </div>
              <div className="mt-3 flex items-center justify-center gap-2">
                <button
                  type="button"
                  data-testid="trash-viewer-retry"
                  onClick={() => setRetryNonce((n) => n + 1)}
                  className="rounded-md border border-white/20 px-2.5 py-1 text-xs text-white/80 hover:bg-white/10"
                >
                  重试
                </button>
                <button
                  type="button"
                  onClick={onClose}
                  className="rounded-md border border-white/20 px-2.5 py-1 text-xs text-white/80 hover:bg-white/10"
                >
                  关闭
                </button>
              </div>
            </div>
          </div>
        )}
        {ready && (regionPending || regionError) && zoomed && (
          <div
            className="absolute bottom-3 left-1/2 z-10 max-w-[90%] -translate-x-1/2 rounded-md bg-black/80 px-3 py-1.5 text-center text-xs text-white shadow-lg"
            role="status"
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
      </div>
    </div>
  );
}
