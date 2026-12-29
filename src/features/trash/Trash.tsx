import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { RotateCcw, Trash2, X } from "lucide-react";
import { thumbUrl } from "@/lib/ipc";
import { displayName, formatSize, fmtCount } from "@/lib/format";
import SafeImg from "@/components/SafeImg";
import { requestConfirm } from "@/components/ConfirmDialog";
import { useTrashStore } from "./trashStore";
import { useUiStore } from "@/stores/ui";
import TrashViewer, { type TrashViewerItem } from "./TrashViewer";

function formatDate(secs: number): string {
  if (!secs) return "";
  return new Date(secs * 1000).toLocaleString("zh-CN", {
    month: "2-digit",
    day: "2-digit",
    hour: "2-digit",
    minute: "2-digit",
  });
}

export default function Trash() {
  const { batches, loading, error, epoch, load, restore, purge, empty } =
    useTrashStore();
  const dataVersion = useUiStore((s) => s.dataVersion);
  const [selectedKeys, setSelectedKeys] = useState<Set<string>>(
    () => new Set(),
  );
  const [previewKey, setPreviewKey] = useState<string | null>(null);
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const itemRefs = useRef<Map<string, HTMLButtonElement>>(new Map());
  const previewOriginRef = useRef<{
    scrollTop: number;
    focusKey: string;
  } | null>(null);
  const epochRef = useRef(epoch);
  const dataVersionRef = useRef(dataVersion);

  // Flatten all batches in the same backend list order for ←/→ preview nav.
  const viewerItems = useMemo<TrashViewerItem[]>(
    () =>
      batches.flatMap((b) =>
        b.items.map((it) => ({
          key: `${b.op_id}:${it.seq}`,
          opId: b.op_id,
          seq: it.seq,
          assetId: it.asset_id,
          filename: it.filename,
          folder: it.original_folder,
          contentHash: it.content_hash ?? null,
        })),
      ),
    [batches],
  );
  const itemKeys = useMemo(
    () => new Set(viewerItems.map((it) => it.key)),
    [viewerItems],
  );

  useEffect(() => {
    void load();
  }, [load]);

  // Library switch: drop selection and close any open preview immediately,
  // then reload the new root's recycle batches.
  useEffect(() => {
    if (epochRef.current === epoch) return;
    epochRef.current = epoch;
    previewOriginRef.current = null;
    setSelectedKeys(new Set());
    setPreviewKey(null);
    void load();
  }, [epoch, load]);

  // External refresh/undo bumps dataVersion: re-read the recycle list so the
  // list and any open preview stay consistent with the journal/DB.
  useEffect(() => {
    if (dataVersionRef.current === dataVersion) return;
    dataVersionRef.current = dataVersion;
    void load();
  }, [dataVersion, load]);

  // Prune selection and close a preview whose item disappeared after restore,
  // purge, empty or an external refresh.
  useEffect(() => {
    setSelectedKeys((prev) => {
      if (prev.size === 0) return prev;
      let changed = false;
      const next = new Set<string>();
      for (const key of prev) {
        if (itemKeys.has(key)) next.add(key);
        else changed = true;
      }
      return changed ? next : prev;
    });
    if (previewKey && !itemKeys.has(previewKey)) {
      previewOriginRef.current = null;
      setPreviewKey(null);
    }
  }, [itemKeys, previewKey]);

  const toggleSelected = useCallback((key: string) => {
    setSelectedKeys((prev) => {
      const next = new Set(prev);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      return next;
    });
  }, []);

  const openViewer = useCallback((key: string) => {
    previewOriginRef.current = {
      scrollTop: scrollRef.current?.scrollTop ?? 0,
      focusKey: key,
    };
    setPreviewKey(key);
  }, []);

  const closeViewer = useCallback((restoreFocus: boolean) => {
    const origin = previewOriginRef.current;
    previewOriginRef.current = null;
    setPreviewKey(null);
    if (!restoreFocus || !origin) return;
    window.requestAnimationFrame(() => {
      const sc = scrollRef.current;
      if (sc) sc.scrollTop = origin.scrollTop;
      const el = itemRefs.current.get(origin.focusKey);
      if (el) el.focus({ preventScroll: true });
      // Restore again after focus in case focus changed the scroll offset.
      if (sc) sc.scrollTop = origin.scrollTop;
    });
  }, []);

  const totalCount = batches.reduce((n, b) => n + b.count, 0);
  const totalSize = batches.reduce((n, b) => n + b.total_size, 0);

  return (
    <div className="flex h-full flex-col">
      <div className="flex items-center gap-3 border-b border-[var(--border)] bg-[var(--bg-panel)] px-4 py-2">
        <div>
          <div className="text-sm font-semibold">回收站</div>
          <div className="text-xs text-[var(--text-faint)]">
            {fmtCount(totalCount)} 张 · {formatSize(totalSize)}
            {selectedKeys.size > 0 && (
              <span
                data-testid="trash-selected-count"
                className="ml-2 text-[var(--accent)]"
              >
                · 已勾选 {selectedKeys.size} 项
              </span>
            )}
          </div>
        </div>
        <button
          onClick={() => {
            if (totalCount <= 0) return;
            void requestConfirm({
              title: "清空回收站",
              message: `彻底删除回收站中的全部 ${fmtCount(totalCount)} 张图片？此操作不可撤销。`,
              confirmLabel: "彻底删除",
              danger: true,
            }).then((ok) => {
              if (ok) void empty();
            });
          }}
          disabled={totalCount === 0}
          className="ml-auto flex items-center gap-1 rounded-md border border-[var(--danger)] px-3 py-1.5 text-sm text-[var(--danger)] hover:bg-[var(--danger)] hover:text-white disabled:opacity-40"
        >
          <Trash2 size={15} />
          清空回收站
        </button>
      </div>

      {error && (
        <div className="border-b border-[var(--danger)] bg-[var(--bg-panel)] px-4 py-2 text-sm text-[var(--danger)]">
          {error}
        </div>
      )}

      <div
        ref={scrollRef}
        data-testid="trash-scroll"
        className="flex-1 overflow-auto p-4"
      >
        {loading && batches.length === 0 ? (
          <p className="text-sm text-[var(--text-muted)]">加载中…</p>
        ) : batches.length === 0 ? (
          <div className="flex h-full flex-col items-center justify-center gap-2 text-center text-[var(--text-faint)]">
            <Trash2 size={28} className="opacity-60" />
            <p className="text-sm">回收站是空的。</p>
            <p className="text-xs">
              在查重处理或图库中移入的图片会出现在这里。
            </p>
          </div>
        ) : (
          <div className="flex flex-col gap-4">
            {batches.map((b) => (
              <section
                key={b.op_id}
                className="rounded-xl border border-[var(--border)] bg-[var(--bg-panel)]"
              >
                <header className="flex items-center gap-2 border-b border-[var(--border)] px-3 py-2">
                  <span className="text-sm font-medium">
                    {formatDate(b.created_at)}
                  </span>
                  <span className="text-xs text-[var(--text-faint)]">
                    {fmtCount(b.count)} 张 · {formatSize(b.total_size)}
                  </span>
                  <div className="ml-auto flex items-center gap-1">
                    <button
                      onClick={() => void restore(b.op_id)}
                      className="flex items-center gap-1 rounded-md border border-[var(--border)] px-2.5 py-1 text-xs text-[var(--text-muted)] hover:bg-[var(--bg-hover)] hover:text-[var(--text)]"
                    >
                      <RotateCcw size={13} />
                      恢复
                    </button>
                    <button
                      onClick={() => {
                        void requestConfirm({
                          title: "彻底删除批次",
                          message: `彻底删除这一批 ${fmtCount(b.count)} 张图片？此操作不可撤销。`,
                          confirmLabel: "彻底删除",
                          danger: true,
                        }).then((ok) => {
                          if (ok) void purge(b.op_id);
                        });
                      }}
                      className="flex h-7 w-7 items-center justify-center rounded-md text-[var(--text-faint)] hover:bg-[var(--danger)]/10 hover:text-[var(--danger)]"
                      title="彻底删除"
                    >
                      <X size={15} />
                    </button>
                  </div>
                </header>
                <div className="flex flex-wrap gap-2 p-3">
                  {b.items.map((it, i) => {
                    const key = `${b.op_id}:${it.seq}`;
                    const checked = selectedKeys.has(key);
                    return (
                      <div
                        key={`${it.asset_id ?? i}-${it.seq}`}
                        className={`group relative h-20 w-20 overflow-hidden rounded-md bg-[var(--bg-hover)] ${
                          checked
                            ? "ring-2 ring-[var(--accent)] ring-offset-1 ring-offset-[var(--bg-panel)]"
                            : ""
                        }`}
                        title={`${displayName(it.original_folder)}/${it.filename}`}
                      >
                        <button
                          type="button"
                          ref={(el) => {
                            if (el) itemRefs.current.set(key, el);
                            else itemRefs.current.delete(key);
                          }}
                          data-testid="trash-thumb"
                          data-trash-item-key={key}
                          onClick={() => openViewer(key)}
                          aria-label={`只读预览 ${it.filename}`}
                          className="trash-thumb-btn block h-full w-full overflow-hidden border-0 bg-transparent p-0 text-left"
                        >
                          {it.content_hash ? (
                            <SafeImg
                              src={thumbUrl(it.content_hash, 320)}
                              alt={it.filename}
                              loading="lazy"
                              className="trash-thumb-img h-full w-full object-cover opacity-80"
                            />
                          ) : (
                            <span className="flex h-full w-full items-center justify-center text-[var(--text-faint)]">
                              <Trash2 size={18} />
                            </span>
                          )}
                          <span className="pointer-events-none absolute inset-x-0 bottom-0 truncate bg-gradient-to-t from-black/80 to-transparent px-1 pb-0.5 pt-3 text-[9px] text-white/85">
                            {it.original_folder}
                          </span>
                        </button>
                        <input
                          type="checkbox"
                          data-testid="trash-checkbox"
                          data-trash-item-key={key}
                          aria-label={`勾选 ${it.filename}`}
                          checked={checked}
                          onChange={() => toggleSelected(key)}
                          onClick={(e) => e.stopPropagation()}
                          onPointerDown={(e) => e.stopPropagation()}
                          className="absolute left-1 top-1 z-10 h-4 w-4 cursor-pointer accent-[var(--accent-solid)]"
                        />
                      </div>
                    );
                  })}
                </div>
              </section>
            ))}
          </div>
        )}
      </div>

      {previewKey && itemKeys.has(previewKey) && (
        <TrashViewer
          items={viewerItems}
          currentKey={previewKey}
          onSelect={setPreviewKey}
          onClose={() => closeViewer(true)}
        />
      )}
    </div>
  );
}
