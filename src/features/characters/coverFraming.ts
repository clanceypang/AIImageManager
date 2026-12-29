import type { CSSProperties } from "react";

/**
 * Cover framing for character covers (4:5 wall cards / detail cover / avatars
 * and square reference cards).
 *
 * Batch 3A defined the safe default full "contain" display (never crop a head
 * by guesswork) and the user's manual fill composition (focal point + bounded
 * uniform zoom) bound to the cover hash. Supplement S1 adds automatic head
 * framing: when the local sidecar returns a reliable single-face box, the
 * backend computes a bounded focal/zoom that keeps the head-safe box (with
 * hair/head-dress headroom) inside the 4:5 / 1:1 viewport; everything else
 * falls back to contain. Priority is matching manual fill > automatic head >
 * contain. Framing only changes presentation — never the cover asset, original
 * file or reference data.
 */

export const FRAMING_SETTINGS_PREFIX = "characters.cover_framing.v1:";
export const FRAMING_ZOOM_MIN = 1;
export const FRAMING_ZOOM_MAX = 1.6;
export const DEFAULT_FOCUS_X = 0.5;
export const DEFAULT_FOCUS_Y = 0.35;
export const DEFAULT_FILL_ZOOM = 1.15;

export type CoverFrameMode = "contain" | "auto" | "fill";
export type CoverFrameShape = "portrait" | "square";

export interface StoredFraming {
  mode: "fill";
  /** Focal point in image coordinates, normalized to 0..1. */
  x: number;
  y: number;
  /** Uniform zoom applied on top of object-fit: cover (1..1.6). */
  zoom: number;
  /** Content hash of the cover this adjustment belongs to. */
  coverHash: string;
}

export interface ResolvedFraming {
  mode: CoverFrameMode;
  x: number;
  y: number;
  zoom: number;
}

export const CONTAIN_FRAMING: ResolvedFraming = {
  mode: "contain",
  x: DEFAULT_FOCUS_X,
  y: DEFAULT_FOCUS_Y,
  zoom: 1,
};

export function clamp01(value: number): number {
  if (!Number.isFinite(value)) return 0;
  return Math.min(1, Math.max(0, value));
}

export function clampFramingZoom(value: number): number {
  if (!Number.isFinite(value)) return 1;
  return Math.min(FRAMING_ZOOM_MAX, Math.max(FRAMING_ZOOM_MIN, value));
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/**
 * Validate one stored entry. Corrupt entries (wrong mode, missing cover hash,
 * non-numeric coordinates) are dropped so display falls back to contain.
 */
export function sanitizeFraming(raw: unknown): StoredFraming | null {
  if (!isRecord(raw)) return null;
  if (raw.mode !== "fill") return null;
  if (typeof raw.coverHash !== "string" || raw.coverHash.length === 0) return null;
  if (
    typeof raw.x !== "number" ||
    typeof raw.y !== "number" ||
    typeof raw.zoom !== "number" ||
    !Number.isFinite(raw.x) ||
    !Number.isFinite(raw.y) ||
    !Number.isFinite(raw.zoom)
  ) {
    return null;
  }
  return {
    mode: "fill",
    x: clamp01(raw.x),
    y: clamp01(raw.y),
    zoom: clampFramingZoom(raw.zoom),
    coverHash: raw.coverHash,
  };
}

export function parseFramingMap(raw: string | null | undefined): Record<string, StoredFraming> {
  if (!raw) return {};
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return {};
  }
  if (!isRecord(parsed)) return {};
  const out: Record<string, StoredFraming> = {};
  for (const [name, value] of Object.entries(parsed)) {
    if (!name) continue;
    const entry = sanitizeFraming(value);
    if (entry) out[name] = entry;
  }
  return out;
}

export function serializeFramingMap(map: Record<string, StoredFraming>): string {
  const ordered: Record<string, StoredFraming> = {};
  for (const name of Object.keys(map).sort()) {
    const entry = sanitizeFraming(map[name]);
    if (entry) ordered[name] = entry;
  }
  return JSON.stringify(ordered);
}

export function framingSettingsKey(rootId: number | null | undefined): string {
  return `${FRAMING_SETTINGS_PREFIX}${rootId == null ? "none" : `root-${rootId}`}`;
}

/**
 * Resolve the framing used for a given (character, cover hash) pair. A stored
 * adjustment only applies to the exact cover hash it was made for; otherwise
 * (missing, library-switch gap, cover changed) the safe contain default wins.
 */
/** Minimal shape of a backend automatic head-framing result entry. */
export interface AutoHeadResultSource {
  reliable?: unknown;
  auto_portrait?: unknown;
  auto_square?: unknown;
}

/** Validate a backend-computed auto framing object; corrupt => null (contain). */
export function sanitizeAutoFraming(raw: unknown): ResolvedFraming | null {
  if (!isRecord(raw)) return null;
  const { x, y, zoom } = raw;
  if (
    typeof x !== "number" ||
    typeof y !== "number" ||
    typeof zoom !== "number" ||
    !Number.isFinite(x) ||
    !Number.isFinite(y) ||
    !Number.isFinite(zoom)
  ) {
    return null;
  }
  return {
    mode: "auto",
    x: clamp01(x),
    y: clamp01(y),
    zoom: clampFramingZoom(zoom),
  };
}

/** Pick the auto framing for a cover viewport shape (4:5 portrait / 1:1). */
export function pickAutoFraming(
  source: AutoHeadResultSource | null | undefined,
  shape: CoverFrameShape = "portrait",
): ResolvedFraming | null {
  if (!source || source.reliable !== true) return null;
  const raw = shape === "square" ? source.auto_square : source.auto_portrait;
  return sanitizeAutoFraming(raw);
}

/**
 * Resolve the framing used for a given (character, cover hash) pair.
 *
 * Priority: matching manual fill (cover hash bound) > automatic head framing
 * from a reliable single-face box > safe full-image contain default. A stored
 * adjustment only applies to the exact cover hash it was made for; otherwise
 * (missing, library-switch gap, cover changed) automatic framing is tried
 * next, then contain. Automatic results never overwrite the manual entry.
 */
export function resolveFraming(
  entry: StoredFraming | null | undefined,
  coverHash: string | null | undefined,
  auto?: AutoHeadResultSource | null,
  shape: CoverFrameShape = "portrait",
): ResolvedFraming {
  if (entry && coverHash && entry.coverHash === coverHash) {
    const clean = sanitizeFraming(entry);
    if (clean && clean.coverHash === coverHash) {
      return {
        mode: "fill",
        x: clean.x,
        y: clean.y,
        zoom: clean.zoom,
      };
    }
  }
  const autoResolved = coverHash ? pickAutoFraming(auto, shape) : null;
  if (autoResolved) return autoResolved;
  return CONTAIN_FRAMING;
}

/**
 * CSS that matches `computeImageRect`: object-position aligns the focal image
 * point with the same proportional container point; transform-origin keeps
 * that point fixed while scaling uniformly (no distortion).
 */
export function framingStyle(framing: ResolvedFraming): CSSProperties {
  if (framing.mode === "contain") {
    return { objectFit: "contain", objectPosition: "50% 50%" };
  }
  const x = clamp01(framing.x);
  const y = clamp01(framing.y);
  const zoom = clampFramingZoom(framing.zoom);
  const px = `${(x * 100).toFixed(2)}%`;
  const py = `${(y * 100).toFixed(2)}%`;
  return {
    objectFit: "cover",
    objectPosition: `${px} ${py}`,
    transform: `scale(${zoom})`,
    transformOrigin: `${px} ${py}`,
  };
}

export interface ImageRect {
  left: number;
  top: number;
  width: number;
  height: number;
  /** Scale applied to natural image pixels. */
  scale: number;
}

/**
 * Predict the painted image rectangle inside a container, matching the CSS
 * above. Used by unit tests and evidence assertions (no DOM needed).
 */
export function computeImageRect(
  containerWidth: number,
  containerHeight: number,
  imageWidth: number,
  imageHeight: number,
  framing: ResolvedFraming,
): ImageRect {
  if (
    containerWidth <= 0 ||
    containerHeight <= 0 ||
    imageWidth <= 0 ||
    imageHeight <= 0
  ) {
    return { left: 0, top: 0, width: 0, height: 0, scale: 0 };
  }
  if (framing.mode === "contain") {
    const scale = Math.min(containerWidth / imageWidth, containerHeight / imageHeight);
    const width = imageWidth * scale;
    const height = imageHeight * scale;
    return {
      left: (containerWidth - width) / 2,
      top: (containerHeight - height) / 2,
      width,
      height,
      scale,
    };
  }
  const x = clamp01(framing.x);
  const y = clamp01(framing.y);
  const zoom = clampFramingZoom(framing.zoom);
  const scale = Math.max(containerWidth / imageWidth, containerHeight / imageHeight) * zoom;
  const width = imageWidth * scale;
  const height = imageHeight * scale;
  return {
    left: x * containerWidth - x * width,
    top: y * containerHeight - y * height,
    width,
    height,
    scale,
  };
}

/** Map a normalized image point to container-relative pixel coordinates. */
export function imagePointToContainer(
  rect: ImageRect,
  imageX: number,
  imageY: number,
): { x: number; y: number } {
  return {
    x: rect.left + clamp01(imageX) * rect.width,
    y: rect.top + clamp01(imageY) * rect.height,
  };
}

/** Format the visible framing state for the cover framing bar. */
export function framingStatusText(resolved: ResolvedFraming, storedForOtherCover = false): string {
  if (resolved.mode === "fill") {
    return `手调填充 · 焦点 ${Math.round(resolved.x * 100)}% / ${Math.round(
      resolved.y * 100,
    )}% · 放大 ${resolved.zoom.toFixed(2)}×`;
  }
  if (resolved.mode === "auto") {
    return `自动头部构图（头顶留白） · 焦点 ${Math.round(resolved.x * 100)}% / ${Math.round(
      resolved.y * 100,
    )}% · 放大 ${resolved.zoom.toFixed(2)}×`;
  }
  return storedForOtherCover
    ? "完整显示（封面已更换，已回到安全默认）"
    : "完整显示（安全默认，不裁头）";
}
