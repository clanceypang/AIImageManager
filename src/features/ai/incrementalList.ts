/**
 * Incremental display window helpers (batch 2: same page up to 100, auto-load
 * the next 100 near the bottom). Pure functions so thresholds and boundary
 * behaviour can be unit-tested without a DOM.
 */

/** One loaded page of review items (known card, tool pool, identify results). */
export const REVIEW_PAGE_SIZE = 100;
/** Unknown-group cards shown at once in the organize home (each group <= 12). */
export const UNKNOWN_GROUP_PAGE_SIZE = 6;
/** Cluster result groups mounted at once in the identify tool (auto-load more). */
export const CLUSTER_GROUP_PAGE_SIZE = 10;

/** Initial number of items shown for a new/restarted range. */
export function initialLoadedCount(
  total: number,
  pageSize: number = REVIEW_PAGE_SIZE,
): number {
  const safeTotal = Math.max(0, Math.floor(Number.isFinite(total) ? total : 0));
  const page = Math.max(1, Math.floor(pageSize));
  return Math.min(safeTotal, page);
}

/** Resolve the effective loaded count from a stored raw count. */
export function resolveLoadedCount(
  total: number,
  rawCount: number,
  pageSize: number = REVIEW_PAGE_SIZE,
): number {
  const safeTotal = Math.max(0, Math.floor(Number.isFinite(total) ? total : 0));
  const page = Math.max(1, Math.floor(pageSize));
  const baseline = Math.min(safeTotal, page);
  const raw = Number.isFinite(rawCount) ? Math.floor(rawCount) : baseline;
  return Math.min(safeTotal, Math.max(baseline, raw));
}

/** Next loaded count after one auto/manual page load. */
export function nextLoadedCount(
  current: number,
  total: number,
  pageSize: number = REVIEW_PAGE_SIZE,
): number {
  const safeTotal = Math.max(0, Math.floor(Number.isFinite(total) ? total : 0));
  const page = Math.max(1, Math.floor(pageSize));
  const cur = Math.min(safeTotal, Math.max(0, Math.floor(current)));
  return Math.min(safeTotal, cur + page);
}

/**
 * Loaded count needed to make `index` (0-based in the full ordered range)
 * visible. Expands in whole pages so a boundary jump keeps the loaded count
 * aligned with the fixed snapshot order.
 */
export function loadedForIndex(
  index: number,
  currentRaw: number,
  total: number,
  pageSize: number = REVIEW_PAGE_SIZE,
): number {
  const safeTotal = Math.max(0, Math.floor(Number.isFinite(total) ? total : 0));
  const page = Math.max(1, Math.floor(pageSize));
  const base = resolveLoadedCount(safeTotal, currentRaw, page);
  const safeIndex = Math.max(-1, Math.floor(Number.isFinite(index) ? index : -1));
  const need = Math.min(safeTotal, safeIndex + 1);
  if (need <= base) return base;
  const paged = Math.min(safeTotal, Math.ceil(need / page) * page);
  return Math.max(base, paged);
}

export interface IncrementalWindowInfo {
  loaded: number;
  hasMore: boolean;
  remaining: number;
}

export function incrementalWindowInfo(
  total: number,
  loaded: number,
): IncrementalWindowInfo {
  const safeTotal = Math.max(0, Math.floor(Number.isFinite(total) ? total : 0));
  const safeLoaded = Math.min(safeTotal, Math.max(0, Math.floor(loaded)));
  return {
    loaded: safeLoaded,
    hasMore: safeLoaded < safeTotal,
    remaining: safeTotal - safeLoaded,
  };
}
