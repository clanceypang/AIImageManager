import { useEffect, useState } from "react";
import {
  ChevronDown,
  ChevronRight,
  FolderOpen,
  History,
  RefreshCw,
  RotateCcw,
  Undo2,
  X,
} from "lucide-react";
import {
  opsList,
  opsOpItems,
  revealInExplorer,
  type OpItemDto,
  type OpLogDto,
} from "@/lib/ipc";
import { redoLatestOp, undoLatestOp } from "@/lib/historyOps";
import { useUiStore } from "@/stores/ui";
import { fmtCount } from "@/lib/format";

const STATUS_LABEL: Record<string, string> = {
  done: "已完成",
  partial: "部分完成",
  failed: "失败",
  cancelled: "已取消",
  undone: "已撤销",
  running: "进行中",
  planned: "计划中",
  undoing: "撤销中",
  redoing: "重做中",
};

const ITEM_STATUS_LABEL: Record<string, string> = {
  pending: "未开始",
  running: "待恢复",
  done: "成功",
  conflict: "冲突",
  failed: "失败",
  skipped: "跳过",
  cancelled: "已取消未执行",
  undone: "已撤销",
  reverted: "已回退",
  missing: "文件缺失",
  undo_conflict: "撤销冲突",
  undoing: "撤销中",
  redoing: "重做中",
  purged: "已清除",
};

function kindLabel(kind: string): string {
  switch (kind) {
    case "assign":
      return "指派";
    case "recycle":
      return "回收";
    case "import":
      return "导入";
    case "rename_char":
      return "重命名";
    case "merge_char":
      return "合并";
    default:
      return kind;
  }
}

function fmtTime(secs: number): string {
  if (!secs) return "";
  return new Date(secs * 1000).toLocaleString("zh-CN", {
    month: "2-digit",
    day: "2-digit",
    hour: "2-digit",
    minute: "2-digit",
  });
}

const CONFLICT_RESULTS = new Set(["conflict", "failed", "missing", "undo_conflict"]);

export default function HistoryPanel({ onClose }: { onClose: () => void }) {
  const setNotice = useUiStore((s) => s.setNotice);
  const dataVersion = useUiStore((s) => s.dataVersion);
  const [ops, setOps] = useState<OpLogDto[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [expanded, setExpanded] = useState<string | null>(null);
  const [items, setItems] = useState<Record<string, OpItemDto[]>>({});

  const load = async () => {
    setLoading(true);
    setError(null);
    try {
      setOps(await opsList(200));
    } catch (e) {
      setError(String(e));
    }
    setLoading(false);
  };

  useEffect(() => {
    void load();
  }, [dataVersion]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        onClose();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  const toggleItems = async (op: OpLogDto) => {
    if (expanded === op.id) {
      setExpanded(null);
      return;
    }
    setExpanded(op.id);
    if (!items[op.id]) {
      try {
        const list = await opsOpItems(op.id);
        setItems((prev) => ({ ...prev, [op.id]: list }));
      } catch (e) {
        setError(String(e));
      }
    }
  };

  const act = async (fn: () => Promise<string>) => {
    setError(null);
    setLoading(true);
    try {
      const msg = await fn();
      setNotice(msg);
      setItems({});
      setOps(await opsList(200));
    } catch (e) {
      // Partial undo errors still changed state; reload history/items.
      setError(String(e));
      setItems({});
      try {
        setOps(await opsList(200));
      } catch {
        // keep previous list
      }
    }
    setLoading(false);
  };

  return (
    <div
      role="dialog"
      aria-modal="true"
      aria-label="操作历史"
      data-history-panel="true"
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/60"
      onClick={onClose}
    >
      <div
        className="flex max-h-[80vh] w-[720px] flex-col overflow-hidden rounded-xl border border-[var(--border)] bg-[var(--bg-panel)] shadow-[var(--shadow)]"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="flex items-center gap-2 border-b border-[var(--border)] px-4 py-3">
          <History size={16} className="text-[var(--text-muted)]" />
          <h3 className="text-sm font-semibold">操作历史（当前图库，最新 200 条）</h3>
          <div className="ml-auto flex items-center gap-1">
            <button
              onClick={() => void act(undoLatestOp)}
              disabled={loading}
              title="按顺序撤销最近一步（Ctrl+Z）"
              className="flex items-center gap-1 rounded-md bg-[var(--accent-soft)] px-2 py-1 text-xs font-medium text-[var(--accent)] hover:bg-[var(--bg-hover)] disabled:opacity-50"
            >
              <Undo2 size={12} />
              撤销最近一步
            </button>
            <button
              onClick={() => void act(redoLatestOp)}
              disabled={loading}
              title="按撤销逆序重做（Ctrl+Shift+Z / Ctrl+Y）"
              className="flex items-center gap-1 rounded-md border border-[var(--border)] px-2 py-1 text-xs text-[var(--text-muted)] hover:bg-[var(--bg-hover)] hover:text-[var(--text)] disabled:opacity-50"
            >
              <RotateCcw size={12} />
              重做
            </button>
            <button
              onClick={() => void load()}
              disabled={loading}
              title="刷新"
              className="flex items-center gap-1 rounded-md border border-[var(--border)] px-2 py-1 text-xs text-[var(--text-muted)] hover:bg-[var(--bg-hover)] disabled:opacity-50"
            >
              <RefreshCw size={12} className={loading ? "animate-spin" : ""} />
            </button>
            <button
              onClick={onClose}
              className="text-[var(--text-faint)] hover:text-[var(--text)]"
              title="关闭"
            >
              <X size={16} />
            </button>
          </div>
        </div>

        {error && (
          <div className="max-h-28 overflow-auto border-b border-[var(--danger)] bg-[var(--bg-panel)] px-4 py-2 text-xs break-words text-[var(--danger)]">
            {error}
          </div>
        )}

        <div className="flex-1 overflow-auto">
          {ops.length === 0 && !loading ? (
            <p className="px-4 py-10 text-center text-sm text-[var(--text-faint)]">
              当前图库还没有操作记录。
            </p>
          ) : (
            ops.map((o) => {
              const open = expanded === o.id;
              const opItems = items[o.id];
              const hasConflicts =
                opItems?.some((it) => CONFLICT_RESULTS.has(it.result)) ?? false;
              return (
                <div key={o.id} className="border-b border-[var(--border)]">
                  <div className="flex items-center gap-2 px-4 py-2 text-xs">
                    <button
                      onClick={() => void toggleItems(o)}
                      title="查看明细 / 冲突"
                      className="shrink-0 text-[var(--text-faint)] hover:text-[var(--text)]"
                    >
                      {open ? <ChevronDown size={14} /> : <ChevronRight size={14} />}
                    </button>
                    <span className="w-14 shrink-0 rounded bg-[var(--bg-hover)] px-1.5 py-0.5 text-center text-[10px] text-[var(--text-muted)]">
                      {kindLabel(o.kind)}
                    </span>
                    <div className="min-w-0 flex-1">
                      <div className="truncate text-sm text-[var(--text)]" title={o.summary}>
                        {o.summary}
                      </div>
                      <div className="mt-0.5 truncate text-[11px] text-[var(--text-faint)]">
                        {STATUS_LABEL[o.status] ?? o.status} ·{" "}
                        {fmtCount(o.done_count)}/{fmtCount(o.item_count)} 项 ·{" "}
                        {fmtTime(o.created_at)}
                        {o.status === "undone" && o.redo_invalidated
                          ? " · 重做已失效（已有新修改）"
                          : ""}
                        {o.root_unconfirmed ? " · 所属图库未确认（只读）" : ""}
                        {!open && o.error ? ` · ${o.error}` : ""}
                      </div>
                    </div>
                    <span className="w-16 shrink-0 text-right text-[10px] text-[var(--text-faint)]">
                      {o.root_unconfirmed
                        ? "只读"
                        : o.status === "undone" && o.kind === "import"
                          ? "导入不可重做"
                          : hasConflicts
                            ? "有冲突"
                            : ""}
                    </span>
                  </div>
                  {open && (
                    <div className="border-t border-[var(--border)] bg-[var(--bg-hover)]/40 px-4 py-2 text-[11px]">
                      {o.error && (
                        <div className="mb-2 break-words text-[var(--danger)]">{o.error}</div>
                      )}
                      {!opItems ? (
                        <div className="text-[var(--text-faint)]">加载明细…</div>
                      ) : opItems.length === 0 ? (
                        <div className="text-[var(--text-faint)]">该操作没有文件明细。</div>
                      ) : (
                        <div className="max-h-56 overflow-auto">
                          <table className="w-full text-left">
                            <thead className="text-[var(--text-faint)]">
                              <tr>
                                <th className="py-1 pr-2">文件</th>
                                <th className="py-1 pr-2">状态</th>
                                <th className="py-1">原因 / 位置</th>
                              </tr>
                            </thead>
                            <tbody>
                              {opItems.map((it) => (
                                <tr key={it.seq} className="border-t border-[var(--border)] align-top">
                                  <td className="max-w-[180px] truncate py-1 pr-2" title={it.after_path}>
                                    {it.before_filename}
                                    {it.before_filename !== it.after_filename
                                      ? ` → ${it.after_filename}`
                                      : ""}
                                  </td>
                                  <td
                                    className={`whitespace-nowrap py-1 pr-2 ${
                                      CONFLICT_RESULTS.has(it.result)
                                        ? "text-[var(--danger)]"
                                        : "text-[var(--text-muted)]"
                                    }`}
                                  >
                                    {ITEM_STATUS_LABEL[it.result] ?? it.result}
                                  </td>
                                  <td className="py-1 break-words">
                                    {it.error ?? ""}
                                    {it.actual_path && CONFLICT_RESULTS.has(it.result) && (
                                      <button
                                        onClick={() => void revealInExplorer(it.actual_path as string)}
                                        className="ml-1 inline-flex items-center gap-0.5 text-[var(--accent)] hover:underline"
                                        title={it.actual_path}
                                      >
                                        <FolderOpen size={11} />
                                        打开所在位置
                                      </button>
                                    )}
                                  </td>
                                </tr>
                              ))}
                            </tbody>
                          </table>
                        </div>
                      )}
                      {!o.root_unconfirmed && (
                        <div className="mt-2 text-[var(--text-faint)]">
                          旧记录只读；只能按顺序撤销/重做当前图库的最近一步，冲突项修复后可重试同一操作。
                        </div>
                      )}
                    </div>
                  )}
                </div>
              );
            })
          )}
        </div>
        <div className="border-t border-[var(--border)] px-4 py-2 text-[11px] text-[var(--text-faint)]">
          快捷键：Ctrl+Z 撤销最近一步，Ctrl+Shift+Z / Ctrl+Y 重做。每个图库的历史独立；导入操作不支持重做。
        </div>
      </div>
    </div>
  );
}
