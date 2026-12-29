/**
 * Pure geometry helpers for DetailPreview (zoom / pan / visible-region math).
 * Kept free of React/DOM so they are easy to unit test.
 */

export const MIN_ZOOM = 1;
/** Minimum zoom ceiling relative to fit-to-window. */
export const MAX_ZOOM = 8;
/** Zoom above which original-pixel region detail is requested. */
export const REGION_ZOOM_THRESHOLD = 1.05;
/** Extra source margin around the visible rect so small pans reuse the tile. */
export const REGION_MARGIN = 0.12;

export interface ViewState {
  zoom: number;
  panX: number;
  panY: number;
}

export interface Size {
  width: number;
  height: number;
}

export interface SourceRect {
  x: number;
  y: number;
  width: number;
  height: number;
}

/** Scale that makes the source fit entirely inside the box (contain). */
export function fitScale(
  srcW: number,
  srcH: number,
  boxW: number,
  boxH: number,
): number {
  if (srcW <= 0 || srcH <= 0 || boxW <= 0 || boxH <= 0) return 0;
  return Math.min(boxW / srcW, boxH / srcH);
}

/**
 * Zoom ceiling relative to fit-to-window. Always at least the base 8x and
 * always enough to reach 1 source pixel = 1 CSS pixel (`1 / fitScale`), so a
 * 10240x17664 image in a ~600 px tall window (~30x) can reach original pixel
 * detail. Device-pixel 1:1 on high-DPI screens needs a smaller zoom, so this
 * ceiling covers every DPI.
 */
export function zoomLimit(fit: number, base = MAX_ZOOM): number {
  if (!Number.isFinite(fit) || fit <= 0) return base;
  return Math.max(base, 1 / fit);
}

export function clampZoom(zoom: number, maxZoom = MAX_ZOOM): number {
  if (!Number.isFinite(zoom)) return MIN_ZOOM;
  const limit = Number.isFinite(maxZoom) && maxZoom > MIN_ZOOM ? maxZoom : MAX_ZOOM;
  return Math.min(limit, Math.max(MIN_ZOOM, zoom));
}

/** Zoom (relative to fit) that displays the source at 1:1 CSS pixels. */
export function oneToOneZoom(fit: number, maxZoom = MAX_ZOOM): number {
  if (!Number.isFinite(fit) || fit <= 0) return MIN_ZOOM;
  return clampZoom(1 / fit, maxZoom);
}

/** Keep the zoomed image covering the viewport on both axes. */
export function clampPan(
  zoom: number,
  panX: number,
  panY: number,
  srcW: number,
  srcH: number,
  boxW: number,
  boxH: number,
): { x: number; y: number } {
  const scale = fitScale(srcW, srcH, boxW, boxH);
  if (scale <= 0) return { x: 0, y: 0 };
  const dispW = srcW * scale * zoom;
  const dispH = srcH * scale * zoom;
  const maxX = Math.max(0, (dispW - boxW) / 2);
  const maxY = Math.max(0, (dispH - boxH) / 2);
  return {
    x: Math.min(maxX, Math.max(-maxX, panX)),
    y: Math.min(maxY, Math.max(-maxY, panY)),
  };
}

/**
 * Zoom to `nextZoom` while keeping the source point under the cursor fixed.
 * Coordinates are relative to the viewport's top-left corner.
 */
export function zoomAtPoint(
  view: ViewState,
  nextZoom: number,
  cursorX: number,
  cursorY: number,
  srcW: number,
  srcH: number,
  boxW: number,
  boxH: number,
  maxZoom?: number,
): ViewState {
  const scale = fitScale(srcW, srcH, boxW, boxH);
  const limit = maxZoom ?? zoomLimit(scale);
  const zoom = clampZoom(nextZoom, limit);
  if (zoom <= MIN_ZOOM) return { zoom: MIN_ZOOM, panX: 0, panY: 0 };
  if (scale <= 0) return { zoom, panX: 0, panY: 0 };
  const ratio = zoom / (view.zoom > 0 ? view.zoom : MIN_ZOOM);
  const cx = cursorX - boxW / 2;
  const cy = cursorY - boxH / 2;
  const panX = view.panX + (cx - view.panX) * (1 - ratio);
  const panY = view.panY + (cy - view.panY) * (1 - ratio);
  const clamped = clampPan(zoom, panX, panY, srcW, srcH, boxW, boxH);
  return { zoom, panX: clamped.x, panY: clamped.y };
}

/** Source-pixel rect currently visible in the viewport (plus a small margin). */
export function visibleSourceRect(
  view: ViewState,
  srcW: number,
  srcH: number,
  boxW: number,
  boxH: number,
  margin = REGION_MARGIN,
): SourceRect | null {
  if (srcW <= 0 || srcH <= 0 || boxW <= 0 || boxH <= 0) return null;
  const scale = fitScale(srcW, srcH, boxW, boxH);
  if (scale <= 0 || view.zoom <= 0) return null;
  const eff = scale * view.zoom;
  const dispW = srcW * eff;
  const dispH = srcH * eff;
  const left = (boxW - dispW) / 2 + view.panX;
  const top = (boxH - dispH) / 2 + view.panY;
  const sx0 = -left / eff;
  const sx1 = (boxW - left) / eff;
  const sy0 = -top / eff;
  const sy1 = (boxH - top) / eff;
  const mw = Math.max(0, sx1 - sx0) * margin;
  const mh = Math.max(0, sy1 - sy0) * margin;
  const x0 = Math.max(0, Math.min(srcW - 1, Math.floor(sx0 - mw)));
  const y0 = Math.max(0, Math.min(srcH - 1, Math.floor(sy0 - mh)));
  const x1 = Math.max(x0 + 1, Math.min(srcW, Math.ceil(sx1 + mw)));
  const y1 = Math.max(y0 + 1, Math.min(srcH, Math.ceil(sy1 + mh)));
  return { x: x0, y: y0, width: x1 - x0, height: y1 - y0 };
}

/** True when `outer` fully covers `inner` (with a small pixel tolerance). */
export function rectContains(
  outer: SourceRect,
  inner: SourceRect,
  tolerance = 2,
): boolean {
  return (
    outer.x <= inner.x + tolerance &&
    outer.y <= inner.y + tolerance &&
    outer.x + outer.width >= inner.x + inner.width - tolerance &&
    outer.y + outer.height >= inner.y + inner.height - tolerance
  );
}

/** Minimum temporary hold-to-inspect zoom relative to fit-to-window (V3-11). */
export const HOLD_INSPECT_MIN_ZOOM = 2.5;
/** Upper cap for automatic hold-to-inspect zoom so huge images remain oriented. */
export const HOLD_INSPECT_MAX_AUTO_ZOOM = 4;

/**
 * Target zoom level when holding left mouse button in fit-to-window state.
 * Prefers 1:1 original pixels when moderate, clamped to [2.5x, 4x] (within
 * `maxZoom`) so both normal photos and smaller images show clear detail.
 */
export function holdInspectZoom(fit: number, maxZoom?: number): number {
  const limit = maxZoom ?? zoomLimit(fit);
  const oneToOne = oneToOneZoom(fit, limit);
  const desired = Math.max(
    HOLD_INSPECT_MIN_ZOOM,
    Math.min(oneToOne, HOLD_INSPECT_MAX_AUTO_ZOOM),
  );
  return clampZoom(desired, limit);
}

/**
 * Compute the temporary zoomed ViewState centered on the pointer during
 * press-and-hold detail inspection (V3-11). Reuses `zoomAtPoint` so moving
 * the pointer smoothly shifts the inspected region inside clamped bounds.
 */
export function holdInspectView(
  cursorX: number,
  cursorY: number,
  srcW: number,
  srcH: number,
  boxW: number,
  boxH: number,
  maxZoom?: number,
): ViewState {
  const scale = fitScale(srcW, srcH, boxW, boxH);
  if (scale <= 0) return { zoom: MIN_ZOOM, panX: 0, panY: 0 };
  const limit = maxZoom ?? zoomLimit(scale);
  const targetZoom = holdInspectZoom(scale, limit);
  return zoomAtPoint(
    { zoom: MIN_ZOOM, panX: 0, panY: 0 },
    targetZoom,
    cursorX,
    cursorY,
    srcW,
    srcH,
    boxW,
    boxH,
    limit,
  );
}

export function regionRequestKey(assetKey: string, rect: SourceRect): string {
  return `${assetKey}|${rect.x},${rect.y},${rect.width},${rect.height}`;
}
