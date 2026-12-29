/**
 * Pure justified (original-aspect-ratio) row layout and gallery density helpers
 * for V3-14 & V3-15. Zero runtime dependencies; pairs directly with the
 * existing `@tanstack/react-virtual` row virtualizer in `Gallery.tsx`.
 */

export const GALLERY_DENSITY_MIN = 120;
export const GALLERY_DENSITY_MAX = 340;
export const GALLERY_DENSITY_DEFAULT = 180;
export const GALLERY_DENSITY_STEP = 10;
export const GALLERY_WHEEL_STEP = 20;
export const GALLERY_LAYOUT_STORAGE_KEY = "aiimage.gallery.layout.v1";

export const MIN_ASPECT_RATIO = 0.45;
export const MAX_ASPECT_RATIO = 2.6;
export const FALLBACK_ASPECT_RATIO = 1;

export type GalleryLayoutMode = "grid" | "justified";

export interface GalleryLayoutPrefs {
  density: number;
  layoutMode: GalleryLayoutMode;
}

export const DEFAULT_GALLERY_PREFS: GalleryLayoutPrefs = {
  density: GALLERY_DENSITY_DEFAULT,
  layoutMode: "grid",
};

export interface SizeLikeAsset {
  id: number;
  width?: number | null;
  height?: number | null;
}

export interface JustifiedBox<T extends SizeLikeAsset> {
  item: T;
  index: number;
  left: number;
  width: number;
  height: number;
  aspect: number;
}

export interface JustifiedRow<T extends SizeLikeAsset> {
  index: number;
  top: number;
  height: number;
  boxes: JustifiedBox<T>[];
  isLastRow: boolean;
}

export interface JustifiedLayoutResult<T extends SizeLikeAsset> {
  rows: JustifiedRow<T>[];
  totalHeight: number;
  rowIndexByAssetId: Map<number, number>;
  rowIndexByItemIndex: number[];
}

export function clampGalleryDensity(value: number): number {
  if (!Number.isFinite(value)) return GALLERY_DENSITY_DEFAULT;
  const snapped =
    Math.round(value / GALLERY_DENSITY_STEP) * GALLERY_DENSITY_STEP;
  return Math.min(GALLERY_DENSITY_MAX, Math.max(GALLERY_DENSITY_MIN, snapped));
}

export function stepGalleryDensity(
  current: number,
  wheelDeltaY: number,
): number {
  if (!Number.isFinite(wheelDeltaY) || wheelDeltaY === 0) {
    return clampGalleryDensity(current);
  }
  const delta = wheelDeltaY < 0 ? GALLERY_WHEEL_STEP : -GALLERY_WHEEL_STEP;
  return clampGalleryDensity(current + delta);
}

export function safeAspectRatio(
  width?: number | null,
  height?: number | null,
): number {
  if (
    typeof width !== "number" ||
    typeof height !== "number" ||
    !Number.isFinite(width) ||
    !Number.isFinite(height) ||
    width <= 0 ||
    height <= 0
  ) {
    return FALLBACK_ASPECT_RATIO;
  }
  return Math.min(MAX_ASPECT_RATIO, Math.max(MIN_ASPECT_RATIO, width / height));
}

export function computeUniformGridMetrics(
  itemCount: number,
  containerWidth: number,
  density: number,
  gap = 8,
): {
  cols: number;
  cardSize: number;
  rowHeight: number;
  rowCount: number;
} {
  const minCard = clampGalleryDensity(density);
  const w = Math.max(0, containerWidth);
  const cols = Math.max(1, Math.floor((w + gap) / (minCard + gap)));
  const cardSize = w > 0 ? Math.floor((w - gap * (cols - 1)) / cols) : 0;
  const rowHeight = cardSize > 0 ? cardSize + gap : 0;
  const rowCount = itemCount > 0 ? Math.ceil(itemCount / cols) : 0;
  return { cols, cardSize, rowHeight, rowCount };
}

/**
 * Partition `items` into justified equal-height rows preserving original aspect
 * ratios without cropping or overlapping boxes. The last incomplete row keeps
 * natural height (`<= targetRowHeight`) instead of distorting cards horizontally.
 */
export function computeJustifiedRows<T extends SizeLikeAsset>(
  items: readonly T[],
  containerWidth: number,
  targetRowHeight: number,
  gap = 8,
): JustifiedLayoutResult<T> {
  const rows: JustifiedRow<T>[] = [];
  const rowIndexByAssetId = new Map<number, number>();
  const rowIndexByItemIndex = new Array<number>(items.length).fill(0);

  const width = Math.max(0, Math.floor(containerWidth));
  const targetH = clampGalleryDensity(targetRowHeight);
  if (items.length === 0 || width <= 0) {
    return { rows, totalHeight: 0, rowIndexByAssetId, rowIndexByItemIndex };
  }

  let curItems: Array<{ item: T; index: number; aspect: number }> = [];
  let sumAspect = 0;
  let top = 0;

  const commitRow = (
    entries: Array<{ item: T; index: number; aspect: number }>,
    isLastRow: boolean,
  ) => {
    if (entries.length === 0) return;
    const totalGap = gap * (entries.length - 1);
    const availW = Math.max(1, width - totalGap);
    const rowSumAspect = entries.reduce((acc, e) => acc + e.aspect, 0);
    const naturalFillH = availW / rowSumAspect;

    let rowH: number;
    if (isLastRow) {
      // Never stretch an incomplete trailing row past natural target height.
      rowH = Math.min(targetH, naturalFillH);
    } else if (entries.length === 1) {
      rowH = Math.min(targetH * 1.35, Math.max(80, naturalFillH));
    } else {
      rowH = Math.max(72, Math.min(targetH * 1.55, naturalFillH));
    }
    rowH = Math.max(64, Math.round(rowH));

    const boxes: JustifiedBox<T>[] = [];
    let left = 0;
    const rowIndex = rows.length;

    for (let i = 0; i < entries.length; i++) {
      const entry = entries[i];
      const isFinalInFullRow = !isLastRow && i === entries.length - 1;
      let boxW: number;
      if (isFinalInFullRow && entries.length > 1) {
        // Absorb <= 2px integer rounding residual so full rows flush-align cleanly
        // without ever overflowing `width`.
        const exactFit = width - left;
        const idealW = Math.round(rowH * entry.aspect);
        boxW = Math.abs(exactFit - idealW) <= 4 ? exactFit : Math.min(exactFit, idealW);
      } else {
        boxW = Math.max(24, Math.round(rowH * entry.aspect));
        if (left + boxW > width) {
          boxW = Math.max(24, width - left);
        }
      }
      boxes.push({
        item: entry.item,
        index: entry.index,
        left,
        width: boxW,
        height: rowH,
        aspect: entry.aspect,
      });
      rowIndexByAssetId.set(entry.item.id, rowIndex);
      rowIndexByItemIndex[entry.index] = rowIndex;
      left += boxW + gap;
    }

    rows.push({
      index: rowIndex,
      top,
      height: rowH,
      boxes,
      isLastRow,
    });
    top += rowH + gap;
  };

  for (let i = 0; i < items.length; i++) {
    const item = items[i];
    const aspect = safeAspectRatio(item.width, item.height);
    const nextItems = [...curItems, { item, index: i, aspect }];
    const nextSum = sumAspect + aspect;
    const estWidth = nextSum * targetH + gap * (nextItems.length - 1);

    if (estWidth >= width) {
      if (curItems.length === 0) {
        commitRow(nextItems, i === items.length - 1);
        curItems = [];
        sumAspect = 0;
      } else {
        const hWith =
          (width - gap * (nextItems.length - 1)) / Math.max(0.01, nextSum);
        const hWithout =
          (width - gap * (curItems.length - 1)) / Math.max(0.01, sumAspect);
        const diffWith = Math.abs(hWith - targetH);
        const diffWithout = Math.abs(hWithout - targetH);
        if (diffWith <= diffWithout && hWith >= targetH * 0.65) {
          commitRow(nextItems, false);
          curItems = [];
          sumAspect = 0;
        } else {
          commitRow(curItems, false);
          curItems = [{ item, index: i, aspect }];
          sumAspect = aspect;
        }
      }
    } else {
      curItems = nextItems;
      sumAspect = nextSum;
    }
  }

  if (curItems.length > 0) {
    commitRow(curItems, true);
  }

  return {
    rows,
    totalHeight: rows.length > 0 ? top - gap : 0,
    rowIndexByAssetId,
    rowIndexByItemIndex,
  };
}

export function readGalleryPrefs(
  storage?: Pick<Storage, "getItem"> | null,
): GalleryLayoutPrefs {
  try {
    const store =
      storage !== undefined
        ? storage
        : typeof window !== "undefined"
          ? window.localStorage
          : null;
    const raw = store?.getItem(GALLERY_LAYOUT_STORAGE_KEY);
    if (!raw) return { ...DEFAULT_GALLERY_PREFS };
    const parsed = JSON.parse(raw) as Partial<GalleryLayoutPrefs>;
    return {
      density:
        typeof parsed.density === "number"
          ? clampGalleryDensity(parsed.density)
          : GALLERY_DENSITY_DEFAULT,
      layoutMode:
        parsed.layoutMode === "justified" || parsed.layoutMode === "grid"
          ? parsed.layoutMode
          : "grid",
    };
  } catch {
    return { ...DEFAULT_GALLERY_PREFS };
  }
}

export function writeGalleryPrefs(
  prefs: GalleryLayoutPrefs,
  storage?: Pick<Storage, "setItem"> | null,
): void {
  try {
    const store =
      storage !== undefined
        ? storage
        : typeof window !== "undefined"
          ? window.localStorage
          : null;
    store?.setItem(
      GALLERY_LAYOUT_STORAGE_KEY,
      JSON.stringify({
        density: clampGalleryDensity(prefs.density),
        layoutMode: prefs.layoutMode === "justified" ? "justified" : "grid",
      }),
    );
  } catch {
    /* localStorage unavailable */
  }
}
