import { invoke as tauriInvoke } from "@tauri-apps/api/core";

/**
 * IPC bridge for the detail preview (docs/13 §3): fit-to-window overview and
 * on-demand original-pixel regions.
 *
 * Kept separate from `@/lib/ipc` so the preview component owns its own
 * contract. These calls are read-only previews and deliberately bypass the
 * task gate (they must stay usable while background tasks run).
 */

export type PreviewStatus =
  | "ok"
  | "missing"
  | "corrupt"
  | "decode_failed"
  | "too_large"
  | "cancelled";

export interface PreviewOverviewDto {
  asset_id: number;
  status: PreviewStatus | string;
  message: string | null;
  mime: string | null;
  /** Base64-encoded JPEG when `status === "ok"`. */
  data: string | null;
  /** Overview dimensions (EXIF orientation applied). */
  width: number;
  height: number;
  /** Oriented source dimensions for zoom/pan coordinate mapping. */
  source_width: number;
  source_height: number;
  full_detail_available: boolean;
  full_detail_reason: string | null;
}

export interface PreviewRegionDto {
  asset_id: number;
  status: PreviewStatus | string;
  message: string | null;
  mime: string | null;
  data: string | null;
  /** Clamped region rect in oriented source coordinates. */
  x: number;
  y: number;
  width: number;
  height: number;
  output_width: number;
  output_height: number;
  source_width: number;
  source_height: number;
  /** Output-to-source scale factor (1.0 = true original pixels). */
  scale: number;
}

export interface PreviewRect {
  x: number;
  y: number;
  width: number;
  height: number;
}

/**
 * Concurrency limiter for preview decodes (V3-13 / V3-22): caps in-flight IPC
 * decode calls across multi-image compare slots, prioritizes foreground
 * requests (priority 0) ahead of background neighbor prefetches (priority 1),
 * and drops cancelled queued items immediately before they ever hit the backend.
 */
export const MAX_CONCURRENT_PREVIEW_DECODES = 2;
export const PREVIEW_PRIORITY_FOREGROUND = 0;
export const PREVIEW_PRIORITY_PREFETCH = 1;
export const MAX_PREFETCH_NEIGHBORS = 2;
export const MAX_OVERVIEW_CACHE_ENTRIES = 12;

interface QueuedDecode<T> {
  token?: string;
  priority: number;
  task: () => Promise<T>;
  resolve: (value: T) => void;
  reject: (reason: unknown) => void;
  onCancelled: () => T;
}

export class PreviewDecodeLimiter {
  private readonly maxConcurrent: number;
  private active = 0;
  private peakActive = 0;
  private queue: QueuedDecode<unknown>[] = [];

  constructor(maxConcurrent = MAX_CONCURRENT_PREVIEW_DECODES) {
    this.maxConcurrent = Math.max(1, maxConcurrent);
  }

  schedule<T>(
    token: string | undefined,
    task: () => Promise<T>,
    onCancelled: () => T,
    priority = PREVIEW_PRIORITY_FOREGROUND,
  ): Promise<T> {
    return new Promise<T>((resolve, reject) => {
      const entry: QueuedDecode<unknown> = {
        token,
        priority,
        task,
        resolve: resolve as (v: unknown) => void,
        reject,
        onCancelled,
      };
      // Insert after existing entries with <= priority (priority-ordered FIFO).
      let insertAt = this.queue.length;
      for (let i = 0; i < this.queue.length; i += 1) {
        if (this.queue[i].priority > priority) {
          insertAt = i;
          break;
        }
      }
      this.queue.splice(insertAt, 0, entry);
      this.drain();
    });
  }

  cancel(token: string): boolean {
    let removed = false;
    const nextQueue: QueuedDecode<unknown>[] = [];
    for (const item of this.queue) {
      if (item.token === token) {
        removed = true;
        item.resolve(item.onCancelled());
      } else {
        nextQueue.push(item);
      }
    }
    this.queue = nextQueue;
    return removed;
  }

  /**
   * Drop queued background prefetch tasks (priority >= PREVIEW_PRIORITY_PREFETCH),
   * optionally preserving tokens in `keepTokens`. Foreground tasks stay untouched.
   */
  cancelPrefetches(keepTokens?: ReadonlySet<string>): number {
    let removed = 0;
    const nextQueue: QueuedDecode<unknown>[] = [];
    for (const item of this.queue) {
      const isPrefetch = item.priority >= PREVIEW_PRIORITY_PREFETCH;
      const keep = item.token ? keepTokens?.has(item.token) === true : false;
      if (isPrefetch && !keep) {
        removed += 1;
        item.resolve(item.onCancelled());
      } else {
        nextQueue.push(item);
      }
    }
    this.queue = nextQueue;
    return removed;
  }

  stats(): { active: number; queued: number; peakActive: number } {
    return {
      active: this.active,
      queued: this.queue.length,
      peakActive: this.peakActive,
    };
  }

  resetPeak(): void {
    this.peakActive = this.active;
  }

  private drain(): void {
    while (this.active < this.maxConcurrent && this.queue.length > 0) {
      const item = this.queue.shift()!;
      this.active += 1;
      if (this.active > this.peakActive) this.peakActive = this.active;
      let run: Promise<unknown>;
      try {
        run = Promise.resolve(item.task());
      } catch (err) {
        run = Promise.reject(err);
      }
      run
        .then(
          (value) => item.resolve(value),
          (err) => item.reject(err),
        )
        .finally(() => {
          this.active = Math.max(0, this.active - 1);
          this.drain();
        });
    }
  }
}

export const previewLimiter = new PreviewDecodeLimiter(
  MAX_CONCURRENT_PREVIEW_DECODES,
);

let prefetchEnabledOverride: boolean | null = null;
const overviewCache = new Map<string, PreviewOverviewDto>();
const activePrefetchTokens = new Map<string, string>();
let prefetchTokenSeq = 0;

export function makePreviewCacheKey(
  assetId: number,
  contentHash: string | null | undefined,
  path: string,
): string {
  return `${assetId}:${contentHash ?? ""}:${path}`;
}

export function setPreviewPrefetchEnabled(enabled: boolean | null): void {
  prefetchEnabledOverride = enabled;
  if (enabled === false) {
    cancelAllPreviewPrefetches();
  }
}

export function isPreviewPrefetchEnabled(): boolean {
  if (prefetchEnabledOverride !== null) return prefetchEnabledOverride;
  if (typeof window !== "undefined") {
    const w = window as unknown as Record<string, unknown>;
    if (w.__AIMP_DISABLE_PREFETCH__ === true) return false;
    try {
      if (window.sessionStorage?.getItem("aiimage.preview.prefetch") === "0") {
        return false;
      }
    } catch {
      // ignore storage restrictions
    }
  }
  return true;
}

export function getCachedPreviewOverview(
  cacheKey: string,
): PreviewOverviewDto | null {
  if (!isPreviewPrefetchEnabled()) return null;
  const hit = overviewCache.get(cacheKey);
  if (!hit) return null;
  // Refresh LRU order.
  overviewCache.delete(cacheKey);
  overviewCache.set(cacheKey, hit);
  return hit;
}

export function putCachedPreviewOverview(
  cacheKey: string,
  dto: PreviewOverviewDto,
): void {
  if (!isPreviewPrefetchEnabled() || dto.status !== "ok" || !dto.data) return;
  if (overviewCache.has(cacheKey)) {
    overviewCache.delete(cacheKey);
  }
  overviewCache.set(cacheKey, dto);
  while (overviewCache.size > MAX_OVERVIEW_CACHE_ENTRIES) {
    const oldest = overviewCache.keys().next().value;
    if (oldest === undefined) break;
    overviewCache.delete(oldest);
  }
}

export function previewOverviewCacheSize(): number {
  return overviewCache.size;
}

export function cancelAllPreviewPrefetches(): void {
  previewLimiter.cancelPrefetches();
  for (const token of activePrefetchTokens.values()) {
    previewCancel(token);
  }
  activePrefetchTokens.clear();
}

export function clearPreviewPrefetchCache(): void {
  cancelAllPreviewPrefetches();
  overviewCache.clear();
}

/**
 * Schedule bounded neighbor overview prefetches (V3-22):
 * - Capped at `MAX_PREFETCH_NEIGHBORS` (2) adjacent items.
 * - Scheduled at `PREVIEW_PRIORITY_PREFETCH` (always behind foreground decodes).
 * - Drops stale queued/in-flight prefetches no longer adjacent to the active image.
 * - Purely read-only cache warming: never marks items viewed or picked.
 */
export function prefetchNeighborOverviews(
  neighbors: ReadonlyArray<{
    id: number;
    content_hash?: string | null;
    path: string;
  }>,
  fetcher?: (assetId: number, token: string) => Promise<PreviewOverviewDto>,
): number {
  if (!isPreviewPrefetchEnabled()) {
    cancelAllPreviewPrefetches();
    return 0;
  }
  const bounded = neighbors.slice(0, MAX_PREFETCH_NEIGHBORS);
  const desiredKeys = new Set<string>();
  const targets: Array<{ key: string; id: number }> = [];
  for (const nb of bounded) {
    const key = makePreviewCacheKey(nb.id, nb.content_hash, nb.path);
    if (desiredKeys.has(key)) continue;
    desiredKeys.add(key);
    targets.push({ key, id: nb.id });
  }

  // Cancel any prior prefetch no longer in the desired neighbor window.
  const keepTokens = new Set<string>();
  for (const [key, token] of Array.from(activePrefetchTokens.entries())) {
    if (desiredKeys.has(key)) {
      keepTokens.add(token);
    } else {
      activePrefetchTokens.delete(key);
      previewCancel(token);
    }
  }
  previewLimiter.cancelPrefetches(keepTokens);

  let scheduled = 0;
  for (const target of targets) {
    if (overviewCache.has(target.key) || activePrefetchTokens.has(target.key)) {
      continue;
    }
    prefetchTokenSeq += 1;
    const token = `pf:${prefetchTokenSeq}`;
    activePrefetchTokens.set(target.key, token);
    scheduled += 1;
    const runFetch =
      fetcher ??
      ((id: number, tok: string) =>
        tauriInvoke<PreviewOverviewDto>("preview_overview", {
          assetId: id,
          requestToken: tok,
        }));
    void previewLimiter
      .schedule(
        token,
        () => runFetch(target.id, token),
        () => cancelledOverviewDto(target.id),
        PREVIEW_PRIORITY_PREFETCH,
      )
      .then((dto) => {
        if (activePrefetchTokens.get(target.key) === token) {
          activePrefetchTokens.delete(target.key);
          if (dto.status === "ok" && dto.data) {
            putCachedPreviewOverview(target.key, dto);
          }
        }
      })
      .catch(() => {
        if (activePrefetchTokens.get(target.key) === token) {
          activePrefetchTokens.delete(target.key);
        }
      });
  }
  return scheduled;
}

function cancelledOverviewDto(assetId: number): PreviewOverviewDto {
  return {
    asset_id: assetId,
    status: "cancelled",
    message: null,
    mime: null,
    data: null,
    width: 0,
    height: 0,
    source_width: 0,
    source_height: 0,
    full_detail_available: false,
    full_detail_reason: null,
  };
}

function cancelledRegionDto(
  assetId: number,
  rect: PreviewRect,
): PreviewRegionDto {
  return {
    asset_id: assetId,
    status: "cancelled",
    message: null,
    mime: null,
    data: null,
    x: Math.max(0, Math.round(rect.x)),
    y: Math.max(0, Math.round(rect.y)),
    width: Math.max(1, Math.round(rect.width)),
    height: Math.max(1, Math.round(rect.height)),
    output_width: 0,
    output_height: 0,
    source_width: 0,
    source_height: 0,
    scale: 1,
  };
}

export function previewOverview(
  assetId: number,
  requestToken?: string,
  priority = PREVIEW_PRIORITY_FOREGROUND,
): Promise<PreviewOverviewDto> {
  return previewLimiter.schedule(
    requestToken,
    () =>
      tauriInvoke<PreviewOverviewDto>("preview_overview", {
        assetId,
        requestToken: requestToken ?? null,
      }),
    () => cancelledOverviewDto(assetId),
    priority,
  );
}

export function previewRegion(
  assetId: number,
  rect: PreviewRect,
  requestToken?: string,
): Promise<PreviewRegionDto> {
  return previewLimiter.schedule(
    requestToken,
    () =>
      tauriInvoke<PreviewRegionDto>("preview_region", {
        assetId,
        x: Math.max(0, Math.round(rect.x)),
        y: Math.max(0, Math.round(rect.y)),
        width: Math.max(1, Math.round(rect.width)),
        height: Math.max(1, Math.round(rect.height)),
        requestToken: requestToken ?? null,
      }),
    () => cancelledRegionDto(assetId, rect),
    PREVIEW_PRIORITY_FOREGROUND,
  );
}

/** Cancel an in-flight or queued preview request (best effort; errors are ignored). */
export function previewCancel(token: string): void {
  const droppedFromQueue = previewLimiter.cancel(token);
  if (!droppedFromQueue) {
    void tauriInvoke("preview_cancel", { token }).catch(() => {});
  }
}

/**
 * Read-only recycle-bin previews: the backend resolves the item strictly via
 * the active library's recycle journal, verifies the real file hash and
 * returns `unavailable` (never falls back to the original path) on any
 * mismatch. Uses the same bounded decode limiter and cancellation tokens.
 */
export function trashPreviewOverview(
  opId: string,
  seq: number,
  requestToken?: string,
  priority = PREVIEW_PRIORITY_FOREGROUND,
): Promise<PreviewOverviewDto> {
  return previewLimiter.schedule(
    requestToken,
    () =>
      tauriInvoke<PreviewOverviewDto>("trash_preview_overview", {
        opId,
        seq,
        requestToken: requestToken ?? null,
      }),
    () => cancelledOverviewDto(0),
    priority,
  );
}

export function trashPreviewRegion(
  opId: string,
  seq: number,
  rect: PreviewRect,
  requestToken?: string,
): Promise<PreviewRegionDto> {
  return previewLimiter.schedule(
    requestToken,
    () =>
      tauriInvoke<PreviewRegionDto>("trash_preview_region", {
        opId,
        seq,
        x: Math.max(0, Math.round(rect.x)),
        y: Math.max(0, Math.round(rect.y)),
        width: Math.max(1, Math.round(rect.width)),
        height: Math.max(1, Math.round(rect.height)),
        requestToken: requestToken ?? null,
      }),
    () => cancelledRegionDto(0, rect),
    PREVIEW_PRIORITY_FOREGROUND,
  );
}

/** Build a data URL from a preview DTO, or null when no payload is present. */
export function previewDataUrl(dto: {
  mime?: string | null;
  data?: string | null;
}): string | null {
  if (!dto.data) return null;
  return `data:${dto.mime || "image/jpeg"};base64,${dto.data}`;
}

/** Distinct user-facing title for each preview failure status. */
export function previewStatusTitle(status: string): string {
  switch (status) {
    case "missing":
      return "图片不存在";
    case "corrupt":
      return "图片损坏";
    case "too_large":
      return "图片过大";
    case "decode_failed":
      return "解码失败";
    case "cancelled":
      return "已取消";
    case "unavailable":
      return "回收站文件不可用";
    default:
      return "加载失败";
  }
}
