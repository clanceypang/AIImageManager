import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type PointerEvent as ReactPointerEvent,
} from "react";
import { Maximize2, Minus, Plus } from "lucide-react";
import { thumbUrl, type AssetDto } from "@/lib/ipc";
import {
  getCachedPreviewOverview,
  makePreviewCacheKey,
  previewCancel,
  previewDataUrl,
  previewOverview,
  previewRegion,
  previewStatusTitle,
  putCachedPreviewOverview,
  type PreviewOverviewDto,
  type PreviewRegionDto,
} from "@/lib/detailPreviewIpc";
import {
  clampPan,
  clampZoom,
  fitScale,
  holdInspectView,
  MIN_ZOOM,
  oneToOneZoom,
  REGION_ZOOM_THRESHOLD,
  rectContains,
  regionRequestKey,
  visibleSourceRect,
  zoomAtPoint,
  zoomLimit,
  type Size,
  type SourceRect,
  type ViewState,
} from "@/lib/detailPreviewMath";
import "./DetailPreview.css";

/** Debounce before requesting a new region (ms). */
const REGION_DEBOUNCE_MS = 120;
const ZOOM_BUTTON_FACTOR = 1.5;

// Request tokens let the backend cancel abandoned decodes (e.g. flipping
// away from a huge image while it is still streaming).
let previewInstanceSeq = 0;
let previewTokenSeq = 0;
function makeInstanceId(): string {
  previewInstanceSeq += 1;
  return `dp${previewInstanceSeq}`;
}
function makeToken(instanceId: string, kind: "ov" | "rg"): string {
  previewTokenSeq += 1;
  return `${instanceId}:${kind}:${previewTokenSeq}`;
}

function errorHint(status: string): string {
  switch (status) {
    case "missing":
      return "文件可能已被移动或删除，重新扫描图库后再试。";
    case "corrupt":
      return "文件内容损坏，或不是受支持的图片格式。";
    case "too_large":
      return "图片尺寸超过安全解码上限，已停止解码以保护内存。";
    case "decode_failed":
      return "图片读取或解码失败，未能生成预览。";
    default:
      return "";
  }
}

type OverviewState =
  | { phase: "loading"; key: string }
  | { phase: "ready"; key: string; dto: PreviewOverviewDto; src: string }
  | { phase: "error"; key: string; status: string; message: string };

interface RegionLoaded {
  key: string;
  src: string;
  rect: SourceRect;
  outputWidth: number;
  outputHeight: number;
  sourceWidth: number;
  sourceHeight: number;
}

interface RegionFailure {
  status: string;
  message: string;
}

export default function DetailPreview({
  asset,
  onDoubleClick,
  onZoomChange,
  controlledView,
  onViewChange,
  compact = false,
}: {
  asset: AssetDto;
  onDoubleClick?: () => void;
  onZoomChange?: (zoomed: boolean) => void;
  /** Optional controlled view hook (for V3-12 synchronized dual-image zoom). */
  controlledView?: ViewState | null;
  onViewChange?: (view: ViewState) => void;
  /** Compact mode for multi-image compare slots (hides bottom hint pill). */
  compact?: boolean;
}) {
  const assetKey = useMemo(
    () => makePreviewCacheKey(asset.id, asset.content_hash, asset.path),
    [asset.id, asset.content_hash, asset.path],
  );

  const viewportRef = useRef<HTMLDivElement | null>(null);
  const [box, setBox] = useState<Size>({ width: 0, height: 0 });
  const [view, setView] = useState<ViewState>({
    zoom: MIN_ZOOM,
    panX: 0,
    panY: 0,
  });
  const [overview, setOverview] = useState<OverviewState>({
    phase: "loading",
    key: assetKey,
  });
  const [region, setRegion] = useState<RegionLoaded | null>(null);
  const [regionPending, setRegionPending] = useState(false);
  const [regionError, setRegionError] = useState<RegionFailure | null>(null);
  const [regionRetry, setRegionRetry] = useState(0);
  const [thumbFailed, setThumbFailed] = useState(false);
  const [dragging, setDragging] = useState(false);
  const [holding, setHolding] = useState(false);

  const overviewSeqRef = useRef(0);
  const regionSeqRef = useRef(0);
  const assetKeyRef = useRef(assetKey);
  assetKeyRef.current = assetKey;
  const overviewRef = useRef<OverviewState>(overview);
  overviewRef.current = overview;
  const effectiveView = controlledView ?? view;
  const viewRef = useRef<ViewState>(effectiveView);
  viewRef.current = effectiveView;

  // Keep local view synced with controlledView so turning off sync zoom
  // preserves the current magnification for independent inspection (V3-12).
  useEffect(() => {
    if (controlledView) {
      setView(controlledView);
    }
  }, [controlledView]);
  const updateView = useCallback(
    (updater: ViewState | ((prev: ViewState) => ViewState)) => {
      const base = viewRef.current;
      const next = typeof updater === "function" ? updater(base) : updater;
      if (
        next.zoom === base.zoom &&
        next.panX === base.panX &&
        next.panY === base.panY
      ) {
        return;
      }
      viewRef.current = next;
      setView(next);
      onViewChange?.(next);
    },
    [onViewChange],
  );
  const isZoomed = effectiveView.zoom > 1.02;
  useEffect(() => {
    onZoomChange?.(isZoomed);
  }, [isZoomed, onZoomChange]);
  const regionRef = useRef<RegionLoaded | null>(null);
  regionRef.current = region;
  const lastRegionReqRef = useRef<{
    key: string;
    reqKey: string;
    ok: boolean;
  } | null>(null);
  const dragRef = useRef<{
    pointerId: number;
    startX: number;
    startY: number;
    panX: number;
    panY: number;
    boxW: number;
    boxH: number;
  } | null>(null);
  const holdRef = useRef<{
    pointerId: number;
    prevView: ViewState;
    boxW: number;
    boxH: number;
  } | null>(null);
  const instanceRef = useRef<string>("");
  if (!instanceRef.current) instanceRef.current = makeInstanceId();
  const overviewTokenRef = useRef<string | null>(null);
  const regionTokenRef = useRef<string | null>(null);

  const cancelRegionRequest = useCallback(() => {
    if (regionTokenRef.current) {
      previewCancel(regionTokenRef.current);
      regionTokenRef.current = null;
    }
  }, []);

  const clearRegion = useCallback(() => {
    regionSeqRef.current++;
    cancelRegionRequest();
    regionRef.current = null;
    lastRegionReqRef.current = null;
    setRegion(null);
    setRegionPending(false);
    setRegionError(null);
  }, [cancelRegionRequest]);

  // Load the overview whenever the asset changes. Stale responses are
  // discarded via the monotonic sequence + asset key, so flipping quickly
  // while a big image is still decoding can never overwrite the new image.
  useEffect(() => {
    const key = assetKey;
    const overviewSeq = overviewSeqRef;
    const regionSeq = regionSeqRef;
    const overviewTokenRefLocal = overviewTokenRef;
    const regionTokenRefLocal = regionTokenRef;
    const seq = ++overviewSeq.current;
    regionSeq.current++;
    cancelRegionRequest();
    if (overviewTokenRefLocal.current) {
      previewCancel(overviewTokenRefLocal.current);
      overviewTokenRefLocal.current = null;
    }
    dragRef.current = null;
    const prevHold = holdRef.current;
    holdRef.current = null;
    if (prevHold && viewportRef.current) {
      try {
        if (viewportRef.current.hasPointerCapture(prevHold.pointerId)) {
          viewportRef.current.releasePointerCapture(prevHold.pointerId);
        }
      } catch {
        // ignore
      }
    }
    setDragging(false);
    setHolding(false);
    setView({ zoom: MIN_ZOOM, panX: 0, panY: 0 });
    regionRef.current = null;
    lastRegionReqRef.current = null;
    setRegion(null);
    setRegionPending(false);
    setRegionError(null);
    setRegionRetry(0);
    setThumbFailed(false);

    // V3-22: Instant HD ready on exact identity+version cache hit (never stale).
    const cached = getCachedPreviewOverview(key);
    if (cached) {
      const cachedSrc = previewDataUrl(cached);
      if (cachedSrc) {
        setOverview({ phase: "ready", key, dto: cached, src: cachedSrc });
        return () => {
          if (regionTokenRefLocal.current) {
            previewCancel(regionTokenRefLocal.current);
            regionTokenRefLocal.current = null;
          }
          if (overviewSeq.current === seq) overviewSeq.current++;
          regionSeq.current++;
        };
      }
    }

    setOverview({ phase: "loading", key });

    let alive = true;
    let settled = false;
    const token = makeToken(instanceRef.current, "ov");
    overviewTokenRefLocal.current = token;
    previewOverview(asset.id, token)
      .then((dto) => {
        settled = true;
        if (overviewTokenRefLocal.current === token) {
          overviewTokenRefLocal.current = null;
        }
        if (!alive || seq !== overviewSeqRef.current || key !== assetKeyRef.current)
          return;
        if (dto.status !== "ok") {
          setOverview({
            phase: "error",
            key,
            status: dto.status || "decode_failed",
            message: dto.message ?? "无法加载图片预览",
          });
          return;
        }
        const src = previewDataUrl(dto);
        if (!src) {
          setOverview({
            phase: "error",
            key,
            status: "decode_failed",
            message: "预览数据为空",
          });
          return;
        }
        putCachedPreviewOverview(key, dto);
        setOverview({ phase: "ready", key, dto, src });
      })
      .catch((err: unknown) => {
        settled = true;
        if (overviewTokenRefLocal.current === token) {
          overviewTokenRefLocal.current = null;
        }
        if (!alive || seq !== overviewSeqRef.current || key !== assetKeyRef.current)
          return;
        const message = err instanceof Error ? err.message : String(err);
        setOverview({
          phase: "error",
          key,
          status: "decode_failed",
          message: message || "无法加载图片预览",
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
  }, [assetKey, asset.id, cancelRegionRequest]);

  // Track the viewport size (fit-to-window math depends on it).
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
  }, []);

  // Ignore any overview state belonging to the previous asset until the new
  // load starts (prevents a one-frame flash of the old image on fast flips).
  const activeOverview = useMemo<OverviewState>(
    () =>
      overview.key === assetKey
        ? overview
        : { phase: "loading", key: assetKey },
    [overview, assetKey],
  );
  overviewRef.current = activeOverview;

  // Keep pan valid when the viewport is resized while zoomed.
  useEffect(() => {
    if (activeOverview.phase !== "ready") return;
    const sw = activeOverview.dto.source_width;
    const sh = activeOverview.dto.source_height;
    setView((prev) => {
      if (prev.zoom <= MIN_ZOOM) return prev;
      const p = clampPan(
        prev.zoom,
        prev.panX,
        prev.panY,
        sw,
        sh,
        box.width,
        box.height,
      );
      return p.x === prev.panX && p.y === prev.panY
        ? prev
        : { ...prev, panX: p.x, panY: p.y };
    });
  }, [box.width, box.height, activeOverview]);

  // Wheel zoom around the cursor. Native non-passive listener so the page /
  // parent scroller never scrolls while zooming.
  // Restore temporary hold-to-inspect view cleanly on pointer release, cancel,
  // window blur, tab hide, Escape, or unmount (V3-11).
  const endHold = useCallback(
    (pointerId?: number) => {
      const h = holdRef.current;
      if (!h) return;
      if (pointerId !== undefined && h.pointerId !== pointerId) return;
      holdRef.current = null;
      setHolding(false);
      const el = viewportRef.current;
      if (el) {
        try {
          if (el.hasPointerCapture(h.pointerId)) {
            el.releasePointerCapture(h.pointerId);
          }
        } catch {
          // ignore
        }
      }
      updateView(h.prevView);
      if (h.prevView.zoom <= REGION_ZOOM_THRESHOLD) {
        clearRegion();
      }
    },
    [clearRegion, updateView],
  );

  useEffect(() => {
    if (!holding) return;
    const onBlur = () => endHold();
    const onVisibility = () => {
      if (document.hidden) endHold();
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") endHold();
    };
    window.addEventListener("blur", onBlur);
    document.addEventListener("visibilitychange", onVisibility);
    window.addEventListener("keydown", onKeyDown, true);
    return () => {
      window.removeEventListener("blur", onBlur);
      document.removeEventListener("visibilitychange", onVisibility);
      window.removeEventListener("keydown", onKeyDown, true);
    };
  }, [holding, endHold]);

  useEffect(() => {
    const el = viewportRef.current;
    if (!el) return;
    const onWheel = (e: WheelEvent) => {
      const ov = overviewRef.current;
      if (ov.phase !== "ready" || ov.key !== assetKeyRef.current) return;
      if (holdRef.current) endHold();
      e.preventDefault();
      const rect = el.getBoundingClientRect();
      const cursorX = e.clientX - rect.left;
      const cursorY = e.clientY - rect.top;
      const delta = e.deltaMode === 1 ? e.deltaY * 16 : e.deltaY;
      const factor = Math.exp(-delta * 0.0015);
      const limit = zoomLimit(
        fitScale(
          ov.dto.source_width,
          ov.dto.source_height,
          rect.width,
          rect.height,
        ),
      );
      updateView((prev) =>
        zoomAtPoint(
          prev,
          prev.zoom * factor,
          cursorX,
          cursorY,
          ov.dto.source_width,
          ov.dto.source_height,
          rect.width,
          rect.height,
          limit,
        ),
      );
    };
    el.addEventListener("wheel", onWheel, { passive: false });
    return () => el.removeEventListener("wheel", onWheel);
  }, [endHold, updateView]);

  // On-demand original-pixel detail for the visible region while zoomed.
  useEffect(() => {
    if (activeOverview.phase !== "ready") return;
    if (effectiveView.zoom <= REGION_ZOOM_THRESHOLD) {
      if (regionRef.current || regionPending || regionError) clearRegion();
      return;
    }
    if (!activeOverview.dto.full_detail_available) return;
    const visible = visibleSourceRect(
      effectiveView,
      activeOverview.dto.source_width,
      activeOverview.dto.source_height,
      box.width,
      box.height,
    );
    if (!visible) return;
    const cur = regionRef.current;
    if (cur && cur.key === assetKey && rectContains(cur.rect, visible)) {
      // Reuse only while the loaded tile still has enough output pixels for
      // the current display scale; zooming deeper requests a sharper tile.
      const eff =
        fitScale(
          activeOverview.dto.source_width,
          activeOverview.dto.source_height,
          box.width,
          box.height,
        ) * effectiveView.zoom;
      const density =
        eff > 0 && cur.rect.width > 0 && cur.rect.height > 0
          ? Math.min(
              cur.outputWidth / (cur.rect.width * eff),
              cur.outputHeight / (cur.rect.height * eff),
            )
          : 0;
      if (density >= 0.6) return;
    }
    const reqKey = regionRequestKey(assetKey, visible);
    const last = lastRegionReqRef.current;
    if (last && last.key === assetKey && last.reqKey === reqKey) {
      return;
    }
    const seqKey = assetKey;
    const timer = window.setTimeout(() => {
      if (assetKeyRef.current !== seqKey) return;
      lastRegionReqRef.current = { key: seqKey, reqKey, ok: false };
      const seq = ++regionSeqRef.current;
      if (regionTokenRef.current) previewCancel(regionTokenRef.current);
      const token = makeToken(instanceRef.current, "rg");
      regionTokenRef.current = token;
      setRegionError(null);
      setRegionPending(true);
      previewRegion(asset.id, visible, token)
        .then((dto: PreviewRegionDto) => {
          if (regionTokenRef.current === token) regionTokenRef.current = null;
          if (seq !== regionSeqRef.current || assetKeyRef.current !== seqKey)
            return;
          setRegionPending(false);
          if (dto.status !== "ok") {
            setRegionError({
              status: dto.status || "decode_failed",
              message: dto.message ?? "无法加载原图像素细节",
            });
            return;
          }
          const src = previewDataUrl(dto);
          if (!src || dto.width <= 0 || dto.height <= 0) {
            setRegionError({
              status: "decode_failed",
              message: "原图细节数据为空",
            });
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
          if (seq !== regionSeqRef.current || assetKeyRef.current !== seqKey)
            return;
          setRegionPending(false);
          const message = err instanceof Error ? err.message : String(err);
          setRegionError({
            status: "decode_failed",
            message: message || "无法加载原图像素细节",
          });
        });
    }, REGION_DEBOUNCE_MS);
    return () => window.clearTimeout(timer);
  }, [
    activeOverview,
    effectiveView,
    box.width,
    box.height,
    assetKey,
    asset.id,
    clearRegion,
    regionPending,
    regionError,
    regionRetry,
  ]);

  const resetView = useCallback(() => {
    holdRef.current = null;
    setHolding(false);
    updateView({ zoom: MIN_ZOOM, panX: 0, panY: 0 });
    clearRegion();
  }, [clearRegion, updateView]);

  const zoomTo = useCallback(
    (nextZoom: number) => {
      const ov = overviewRef.current;
      if (ov.phase !== "ready" || ov.key !== assetKeyRef.current) return;
      if (holdRef.current) endHold();
      const el = viewportRef.current;
      const rect = el?.getBoundingClientRect();
      const boxW = rect?.width ?? box.width;
      const boxH = rect?.height ?? box.height;
      const limit = zoomLimit(
        fitScale(ov.dto.source_width, ov.dto.source_height, boxW, boxH),
      );
      const z = clampZoom(nextZoom, limit);
      if (z <= MIN_ZOOM) {
        resetView();
        return;
      }
      updateView((prev) => {
        const p = clampPan(
          z,
          prev.panX,
          prev.panY,
          ov.dto.source_width,
          ov.dto.source_height,
          boxW,
          boxH,
        );
        return { zoom: z, panX: p.x, panY: p.y };
      });
    },
    [box.width, box.height, endHold, resetView, updateView],
  );

  const onPointerDown = (e: ReactPointerEvent<HTMLDivElement>) => {
    if (e.button !== 0) return;
    if (activeOverview.phase !== "ready") return;
    const target = e.target as HTMLElement | null;
    if (target?.closest?.("button, .dp-controls")) return;
    const curView = viewRef.current;
    // Fit state: left press-and-hold temporarily zooms to inspect detail (V3-11).
    // Skip on double-click second tap (`e.detail >= 2`) so double-click fullscreen stays crisp.
    if (curView.zoom <= MIN_ZOOM) {
      if (e.detail >= 2) return;
      const rect = e.currentTarget.getBoundingClientRect();
      const boxW = rect.width || box.width;
      const boxH = rect.height || box.height;
      if (boxW <= 0 || boxH <= 0) return;
      const cursorX = e.clientX - rect.left;
      const cursorY = e.clientY - rect.top;
      const next = holdInspectView(
        cursorX,
        cursorY,
        activeOverview.dto.source_width,
        activeOverview.dto.source_height,
        boxW,
        boxH,
      );
      if (next.zoom <= MIN_ZOOM) return;
      holdRef.current = {
        pointerId: e.pointerId,
        prevView: curView,
        boxW,
        boxH,
      };
      try {
        e.currentTarget.setPointerCapture(e.pointerId);
      } catch {
        // Pointer capture is best-effort.
      }
      setHolding(true);
      updateView(next);
      return;
    }
    dragRef.current = {
      pointerId: e.pointerId,
      startX: e.clientX,
      startY: e.clientY,
      panX: curView.panX,
      panY: curView.panY,
      boxW: box.width,
      boxH: box.height,
    };
    try {
      e.currentTarget.setPointerCapture(e.pointerId);
    } catch {
      // Pointer capture is best-effort (not available in every environment).
    }
    setDragging(true);
  };

  const onPointerMove = (e: ReactPointerEvent<HTMLDivElement>) => {
    const h = holdRef.current;
    if (h && h.pointerId === e.pointerId) {
      if (activeOverview.phase !== "ready") return;
      const rect = e.currentTarget.getBoundingClientRect();
      const boxW = rect.width || h.boxW;
      const boxH = rect.height || h.boxH;
      const next = holdInspectView(
        e.clientX - rect.left,
        e.clientY - rect.top,
        activeOverview.dto.source_width,
        activeOverview.dto.source_height,
        boxW,
        boxH,
      );
      updateView(next);
      return;
    }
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
    updateView((prev) =>
      prev.panX === p.x && prev.panY === p.y
        ? prev
        : { ...prev, panX: p.x, panY: p.y },
    );
  };

  const endDrag = (e: ReactPointerEvent<HTMLDivElement>) => {
    if (holdRef.current && holdRef.current.pointerId === e.pointerId) {
      endHold(e.pointerId);
      return;
    }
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

  const handleDoubleClick = () => {
    if (holdRef.current) endHold();
    onDoubleClick?.();
  };

  const ready = activeOverview.phase === "ready";
  const srcW = ready ? activeOverview.dto.source_width : 0;
  const srcH = ready ? activeOverview.dto.source_height : 0;
  const rawActiveView: ViewState =
    activeOverview.key === assetKey
      ? effectiveView
      : { zoom: MIN_ZOOM, panX: 0, panY: 0 };
  const activeView: ViewState =
    ready && rawActiveView.zoom > MIN_ZOOM && box.width > 0 && box.height > 0
      ? (() => {
          const p = clampPan(
            rawActiveView.zoom,
            rawActiveView.panX,
            rawActiveView.panY,
            srcW,
            srcH,
            box.width,
            box.height,
          );
          return p.x === rawActiveView.panX && p.y === rawActiveView.panY
            ? rawActiveView
            : { zoom: rawActiveView.zoom, panX: p.x, panY: p.y };
        })()
      : rawActiveView;
  const scale = fitScale(srcW, srcH, box.width, box.height);
  const maxZoom = zoomLimit(scale);
  const dispW = srcW * scale * activeView.zoom;
  const dispH = srcH * scale * activeView.zoom;
  const originX = (box.width - dispW) / 2 + activeView.panX;
  const originY = (box.height - dispH) / 2 + activeView.panY;
  const zoomed = activeView.zoom > MIN_ZOOM;
  const detailAvailable = ready && activeOverview.dto.full_detail_available;
  const detailReason = ready ? activeOverview.dto.full_detail_reason : null;
  const showStage = ready && box.width > 0 && box.height > 0 && dispW > 0;
  const thumbSrc = asset.content_hash
    ? thumbUrl(asset.content_hash, 1280)
    : null;
  const statusAttr =
    activeOverview.phase === "ready"
      ? "ready"
      : activeOverview.phase === "error"
        ? activeOverview.status
        : "loading";
  const hint = holding
    ? "按住查看细节中 · 移动查看别处 · 松手恢复"
    : zoomed
      ? onDoubleClick
        ? "拖动查看 · 滚轮缩放 · 双击全屏"
        : "拖动查看 · 滚轮缩放"
      : onDoubleClick
        ? "按住看细节 · 滚轮缩放 · 双击全屏"
        : "按住看细节 · 滚轮缩放";
  const badgeText = regionError
    ? `原图细节不可用：${regionError.message}`
    : regionPending
      ? "正在加载原图细节…"
      : zoomed && !detailAvailable
        ? `原图细节不可用：${detailReason ?? "图片超出安全解码上限"}`
        : null;
  const showBadge = ready && badgeText !== null;

  return (
    <div
      className="dp-root"
      data-testid="detail-preview"
      data-asset-id={asset.id}
      data-status={statusAttr}
      data-holding={holding ? "true" : "false"}
      data-zoom={activeView.zoom.toFixed(2)}
    >
      <div
        ref={viewportRef}
        className={`dp-viewport${ready && !zoomed ? " dp-fit-ready" : ""}${
          zoomed ? " dp-zoomed" : ""
        }${dragging ? " dp-dragging" : ""}${holding ? " dp-holding" : ""}`}
        role="region"
        aria-label={`图片预览：${asset.filename}`}
        onPointerDown={onPointerDown}
        onPointerMove={onPointerMove}
        onPointerUp={endDrag}
        onPointerCancel={endDrag}
        onLostPointerCapture={endDrag}
        onDoubleClick={onDoubleClick ? handleDoubleClick : undefined}
      >
        {activeOverview.phase === "loading" && thumbSrc && !thumbFailed && (
          <img
            className="dp-placeholder"
            src={thumbSrc}
            alt=""
            draggable={false}
            onError={() => setThumbFailed(true)}
          />
        )}
        {showStage && (
          <div
            className="dp-stage"
            style={{
              left: originX,
              top: originY,
              width: dispW,
              height: dispH,
            }}
          >
            <img
              className="dp-overview"
              src={activeOverview.src}
              alt={asset.filename}
              draggable={false}
              onError={() =>
                setOverview({
                  phase: "error",
                  key: assetKey,
                  status: "decode_failed",
                  message: "浏览器无法显示预览图",
                })
              }
            />
            {region && region.key === assetKey && srcW > 0 && srcH > 0 && (
              <img
                className="dp-region"
                src={region.src}
                alt=""
                draggable={false}
                style={{
                  left: `${(region.rect.x / srcW) * 100}%`,
                  top: `${(region.rect.y / srcH) * 100}%`,
                  width: `${(region.rect.width / srcW) * 100}%`,
                  height: `${(region.rect.height / srcH) * 100}%`,
                }}
              />
            )}
          </div>
        )}
        {activeOverview.phase === "loading" && (
          <div className="dp-overlay dp-loading" role="status" aria-live="polite">
            <span className="dp-spinner" aria-hidden="true" />
            <span>加载中…</span>
          </div>
        )}
        {activeOverview.phase === "error" && (
          <div className="dp-overlay dp-error" role="alert">
            <div className="dp-error-card">
              <div className="dp-error-title">
                {previewStatusTitle(activeOverview.status)}
              </div>
              <div className="dp-error-detail">
                {activeOverview.message || "无法加载图片预览"}
              </div>
              {errorHint(activeOverview.status) && (
                <div className="dp-error-hint">
                  {errorHint(activeOverview.status)}
                </div>
              )}
            </div>
          </div>
        )}
      </div>

      {ready && (
        <div className="dp-controls" role="toolbar" aria-label="预览缩放">
          <button
            type="button"
            className="dp-btn"
            onClick={() => zoomTo(activeView.zoom / ZOOM_BUTTON_FACTOR)}
            disabled={!zoomed}
            title="缩小"
            aria-label="缩小"
          >
            <Minus size={14} />
          </button>
          <span
            className="dp-zoom"
            aria-live="polite"
            title="相对原图尺寸的显示比例"
          >
            {Math.max(1, Math.round(scale * activeView.zoom * 100))}%
          </span>
          <button
            type="button"
            className="dp-btn"
            onClick={() => zoomTo(activeView.zoom * ZOOM_BUTTON_FACTOR)}
            disabled={activeView.zoom >= maxZoom - 1e-6}
            title="放大"
            aria-label="放大"
          >
            <Plus size={14} />
          </button>
          <button
            type="button"
            className="dp-btn"
            onClick={() => zoomTo(oneToOneZoom(scale, maxZoom))}
            title="原始大小（1:1）"
            aria-label="原始大小（1:1）"
          >
            <span>1:1</span>
          </button>
          <button
            type="button"
            className="dp-btn dp-fit"
            onClick={resetView}
            title="适应窗口"
            aria-label="适应窗口"
          >
            <Maximize2 size={13} />
            <span>适应窗口</span>
          </button>
        </div>
      )}

      {ready && !compact && <div className="dp-hint">{hint}</div>}

      {showBadge && regionError ? (
        <button
          type="button"
          className="dp-badge dp-badge-error"
          role="status"
          title={regionError.message || badgeText || undefined}
          onClick={() => {
            lastRegionReqRef.current = null;
            setRegionError(null);
            setRegionPending(false);
            setRegionRetry((n) => n + 1);
          }}
        >
          {badgeText} · 点击重试
        </button>
      ) : showBadge ? (
        <div
          className="dp-badge"
          role="status"
          title={badgeText ?? undefined}
        >
          {badgeText}
        </div>
      ) : null}
    </div>
  );
}
