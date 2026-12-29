import { useEffect } from "react";
import { AlertTriangle, Image as ImageIcon, Trash2 } from "lucide-react";
import { thumbUrl } from "@/lib/ipc";
import { fmtCount } from "@/lib/format";
import SafeImg from "@/components/SafeImg";

export interface TrashConfirmItem {
  id: number;
  filename: string;
  content_hash?: string | null;
}

/**
 * Shared recycle-bin confirmation dialog showing exact frozen targets and
 * thumbnails before moving any file.
 */
export default function TrashConfirmDialog({
  items,
  scope,
  busy = false,
  onCancel,
  onConfirm,
}: {
  items: TrashConfirmItem[];
  scope: "selected" | "single";
  busy?: boolean;
  onCancel: () => void;
  onConfirm: () => void;
}) {
  useEffect(() => {
    if (busy) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !e.isComposing) {
        e.preventDefault();
        e.stopPropagation();
        onCancel();
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [busy, onCancel]);

  const count = items.length;
  const summary =
    scope === "selected"
      ? `将已选的 ${fmtCount(count)} 张移入回收站`
      : "将当前这 1 张移入回收站";

  return (
    <div
      className="fixed inset-0 z-[90] flex items-center justify-center bg-black/55 p-4 backdrop-blur-[2px]"
      onClick={() => {
        if (!busy) onCancel();
      }}
    >
      <div
        role="dialog"
        aria-modal="true"
        aria-label="确认移入回收站"
        onClick={(e) => e.stopPropagation()}
        className="flex max-h-[82vh] w-full max-w-[540px] flex-col overflow-hidden rounded-xl border border-[var(--border)] bg-[var(--bg-elevated)] shadow-[var(--shadow)]"
      >
        <div className="flex items-center gap-2 border-b border-[var(--border)] px-4 py-3">
          <AlertTriangle size={16} className="shrink-0 text-[var(--warning)]" />
          <h3 className="text-sm font-semibold">{summary}</h3>
        </div>
        <div className="flex-1 overflow-auto p-4">
          <p className="text-xs text-[var(--text-muted)]">
            以下 {fmtCount(count)} 张图片将被移入回收站：
          </p>
          <div
            data-testid="trash-confirm-thumbs"
            className="mt-2.5 grid max-h-[280px] grid-cols-[repeat(auto-fill,minmax(78px,1fr))] gap-2 overflow-auto"
          >
            {items.slice(0, 60).map((item) => (
              <div
                key={item.id}
                title={item.filename}
                className="flex flex-col overflow-hidden rounded-md border border-[var(--border)] bg-[var(--bg-panel)]"
              >
                <div className="aspect-square w-full bg-[var(--bg-hover)]">
                  {item.content_hash ? (
                    <SafeImg
                      src={thumbUrl(item.content_hash, 320)}
                      alt={item.filename}
                      loading="lazy"
                      className="h-full w-full object-cover"
                    />
                  ) : (
                    <div className="flex h-full items-center justify-center text-[var(--text-faint)]">
                      <ImageIcon size={18} />
                    </div>
                  )}
                </div>
                <span className="truncate px-1 py-0.5 text-[10px] text-[var(--text-muted)]">
                  {item.filename}
                </span>
              </div>
            ))}
          </div>
          {count > 60 && (
            <p className="mt-2 text-[11px] text-[var(--text-faint)]">
              仅预览前 60 张缩略图，共 {fmtCount(count)} 张将被移入回收站。
            </p>
          )}
          <p className="mt-3 text-[11px] text-[var(--text-faint)]">
            取消不会移动任何文件。确认后可在回收站或提示条中撤销恢复。
          </p>
        </div>
        <div className="flex items-center justify-end gap-2 border-t border-[var(--border)] px-4 py-2.5">
          <button
            type="button"
            onClick={onCancel}
            disabled={busy}
            className="rounded-md px-3 py-1.5 text-sm text-[var(--text-muted)] hover:bg-[var(--bg-hover)] disabled:opacity-50"
          >
            取消
          </button>
          <button
            type="button"
            onClick={onConfirm}
            disabled={busy || count === 0}
            className="flex items-center gap-1.5 rounded-md bg-[var(--danger)] px-3 py-1.5 text-sm font-medium text-white hover:opacity-90 disabled:opacity-50"
          >
            <Trash2 size={14} />
            {busy ? "处理中…" : `移入回收站（${fmtCount(count)} 张）`}
          </button>
        </div>
      </div>
    </div>
  );
}
