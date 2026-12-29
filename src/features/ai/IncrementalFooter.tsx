import type { Ref } from "react";
import { fmtCount } from "@/lib/format";

/**
 * Quiet tail indicator for incremental lists: shows loaded/total and, when
 * more remains, an invisible sentinel (IntersectionObserver auto-load) plus a
 * manual fallback button. Never rendered as batch pagination.
 */
export default function IncrementalFooter({
  loaded,
  total,
  hasMore,
  sentinelRef,
  onLoadMore,
  unit = "张",
  className = "",
}: {
  loaded: number;
  total: number;
  hasMore: boolean;
  sentinelRef: Ref<HTMLDivElement>;
  onLoadMore: () => void;
  unit?: string;
  className?: string;
}) {
  return (
    <div
      className={`flex w-full flex-wrap items-center justify-center gap-2 py-2 text-[11px] text-[var(--text-faint)] ${className}`}
      data-incremental-footer
      data-loaded={loaded}
      data-total={total}
      data-has-more={hasMore ? "true" : "false"}
    >
      <span role="status">
        已加载 {fmtCount(loaded)} / 共 {fmtCount(total)} {unit}
        {hasMore ? " · 继续向下滚动自动续载" : " · 已全部显示"}
      </span>
      {hasMore && (
        <>
          <button
            type="button"
            onClick={onLoadMore}
            className="rounded border border-[var(--border)] px-2 py-0.5 text-[var(--text-muted)] hover:bg-[var(--bg-hover)]"
            data-load-more
          >
            加载更多（剩余 {fmtCount(total - loaded)} {unit}）
          </button>
          <div
            ref={sentinelRef}
            aria-hidden="true"
            className="h-px w-full"
            data-incremental-sentinel
          />
        </>
      )}
    </div>
  );
}
