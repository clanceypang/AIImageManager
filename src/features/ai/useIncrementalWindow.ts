import { useCallback, useEffect, useState } from "react";
import {
  incrementalWindowInfo,
  initialLoadedCount,
  loadedForIndex,
  nextLoadedCount,
  resolveLoadedCount,
  REVIEW_PAGE_SIZE,
} from "./incrementalList";

export { incrementalWindowInfo };

/**
 * View-only loaded range for a fixed ordered list. ≤ pageSize shows everything
 * on one page; > pageSize starts with one page and grows page-by-page when the
 * sentinel near the bottom scrolls into view (or via the manual fallback
 * button). `resetKey` identifies the data range (card snapshot, scope, run);
 * changing it (or a library switch via the caller's key) resets the window.
 */
export function useIncrementalWindow(
  total: number,
  resetKey: string,
  pageSize: number = REVIEW_PAGE_SIZE,
) {
  const [win, setWin] = useState(() => ({
    key: resetKey,
    raw: initialLoadedCount(total, pageSize),
  }));
  const sameKey = win.key === resetKey;
  const loaded = sameKey
    ? resolveLoadedCount(total, win.raw, pageSize)
    : initialLoadedCount(total, pageSize);
  const info = incrementalWindowInfo(total, loaded);

  // Sync stored raw count when the source range changes.
  useEffect(() => {
    if (sameKey) return;
    setWin({ key: resetKey, raw: initialLoadedCount(total, pageSize) });
  }, [sameKey, resetKey, total, pageSize]);

  const loadMore = useCallback(() => {
    setWin((w) => {
      const cur =
        w.key === resetKey
          ? resolveLoadedCount(total, w.raw, pageSize)
          : initialLoadedCount(total, pageSize);
      const next = nextLoadedCount(cur, total, pageSize);
      if (w.key === resetKey && next === cur) return w;
      return { key: resetKey, raw: next };
    });
  }, [resetKey, total, pageSize]);

  const ensureIndex = useCallback(
    (index: number) => {
      setWin((w) => {
        const curRaw =
          w.key === resetKey ? w.raw : initialLoadedCount(total, pageSize);
        const next = loadedForIndex(index, curRaw, total, pageSize);
        if (w.key === resetKey && next === curRaw) return w;
        return { key: resetKey, raw: next };
      });
    },
    [resetKey, total, pageSize],
  );

  const ensureCount = useCallback(
    (count: number) => ensureIndex(count - 1),
    [ensureIndex],
  );

  const [sentinelEl, setSentinelEl] = useState<HTMLDivElement | null>(null);
  const sentinelRef = useCallback((el: HTMLDivElement | null) => {
    setSentinelEl(el);
  }, []);
  useEffect(() => {
    if (!info.hasMore || !sentinelEl) return;
    if (typeof IntersectionObserver === "undefined") return;
    // Observe against the nearest scrolling ancestor so nested scrollers
    // (known card body, result list, pool box, cluster list) each load near
    // their own bottom edge reliably.
    let root: Element | null = null;
    let parent = sentinelEl.parentElement;
    while (parent && parent !== document.documentElement) {
      const overflowY = getComputedStyle(parent).overflowY;
      if (overflowY === "auto" || overflowY === "scroll" || overflowY === "overlay") {
        root = parent;
        break;
      }
      parent = parent.parentElement;
    }
    const observer = new IntersectionObserver(
      (entries) => {
        if (entries.some((entry) => entry.isIntersecting)) loadMore();
      },
      { root, rootMargin: "240px 0px", threshold: 0.01 },
    );
    observer.observe(sentinelEl);
    return () => observer.disconnect();
  }, [info.hasMore, loaded, loadMore, sentinelEl]);

  return {
    loaded,
    hasMore: info.hasMore,
    remaining: info.remaining,
    loadMore,
    ensureIndex,
    ensureCount,
    sentinelRef,
  };
}
