import { useEffect, useState } from "react";
import {
  Check,
  Copy,
  FolderOpen,
  Image as ImageIcon,
  ScanSearch,
  Trash2,
  X,
} from "lucide-react";
import { getSetting, revealAsset, thumbUrl, type DupAsset } from "@/lib/ipc";
import { displayName, formatSize, fmtCount, fmtDims } from "@/lib/format";
import SafeImg from "@/components/SafeImg";
import AssetContextMenu, {
  type ContextMenuEntry,
} from "@/components/AssetContextMenu";
import TrashConfirmDialog from "@/components/TrashConfirmDialog";
import { requestConfirm } from "@/components/ConfirmDialog";
import TaskBlockedBanner from "@/components/TaskBlockedBanner";
import { useDuplicatesStore } from "./duplicatesStore";
import { useTaskGate, blockedReason } from "@/lib/taskGate";

async function confirmBatch(count: number): Promise<boolean> {
  try {
    const [on, th] = await Promise.all([
      getSetting("batch_confirm_on"),
      getSetting("batch_confirm_threshold"),
    ]);
    const enabled = on !== "0";
    const threshold = th ? Math.max(2, Number(th) || 3) : 3;
    if (enabled && count >= threshold) {
      return await requestConfirm({
        title: "移入回收站",
        message: `将 ${fmtCount(count)} 张重复图片移入回收站？可在提示条中撤销。`,
        confirmLabel: "移入回收站",
        danger: true,
      });
    }
  } catch {
    // settings unavailable -> proceed without confirmation
  }
  return true;
}

export default function Duplicates() {
  const active = useTaskGate((s) => s.active);
  const detectBlocked = blockedReason("dups_detect", active);
  const processBlocked = blockedReason("dups_process", active);
  const {
    groups,
    run,
    kind,
    threshold,
    selectedGroupIds,
    loading,
    error,
    lastRun,
    toast,
    notice,
    setKind,
    setThreshold,
    detect,
    load,
    setKeeper,
    setIgnored,
    toggleGroup,
    selectAllGroups,
    invertGroupSelection,
    clearGroupSelection,
    trashAsset,
    processSelected,
    processAll,
    undoLast,
    dismissToast,
    clearError,
  } = useDuplicatesStore();

  const [ctxMenu, setCtxMenu] = useState<{
    groupId: number;
    stale: boolean;
    asset: DupAsset;
    x: number;
    y: number;
  } | null>(null);
  const [pendingTrash, setPendingTrash] = useState<DupAsset | null>(null);

  useEffect(() => {
    void load();
  }, [load]);

  const selIds = selectedGroupIds ?? [];
  const totalAssets = groups.reduce((n, g) => n + g.assets.length, 0);
  const recyclable = groups.reduce(
    (n, g) => n + g.assets.filter((a) => !a.is_keeper).length,
    0,
  );
  const selectedGroups = groups.filter((g) => selIds.includes(g.id));
  const recyclableSelected = selectedGroups.reduce(
    (n, g) => n + g.assets.filter((a) => !a.is_keeper).length,
    0,
  );
  const stale =
    run !== null &&
    run !== undefined &&
    (run.kind !== kind || (kind === "near" && run.threshold !== threshold));

  const nearMode = kind === "near" || run?.kind === "near";
  const hasStaleGroup = groups.some((g) => g.stale);
  const canAutoClean = !nearMode;
  const onProcess = async (which: "selected" | "all") => {
    if (!canAutoClean) return;
    const count = which === "selected" ? recyclableSelected : recyclable;
    if (count === 0) return;
    if (!(await confirmBatch(count))) return;
    if (which === "selected") await processSelected();
    else await processAll();
  };

  return (
    <div className="relative flex h-full flex-col">
      {/* Toolbar */}
      <div className="flex items-center gap-2 border-b border-[var(--border)] bg-[var(--bg-panel)] px-4 py-2">
        <div className="flex overflow-hidden rounded-md border border-[var(--border)]">
          <TabButton active={kind === "exact"} disabled={loading} onClick={() => setKind("exact")}>
            完全重复
          </TabButton>
          <TabButton active={kind === "near"} disabled={loading} onClick={() => setKind("near")}>
            相似重复
          </TabButton>
        </div>

        {kind === "near" && (
          <label className="flex items-center gap-2 text-xs text-[var(--text-muted)]">
            阈值
            <input
              type="range"
              min={0}
              max={16}
              value={threshold}
              onChange={(e) => setThreshold(Number(e.target.value))}
              disabled={loading}
              title={loading ? "检测中，暂不可调整阈值" : undefined}
              className="w-28 accent-[var(--accent)] disabled:cursor-not-allowed disabled:opacity-50"
            />
            <span className="w-6 text-[var(--text)]">{threshold}</span>
          </label>
        )}

        <button
          onClick={() => void detect()}
          disabled={loading || detectBlocked !== null}
          title={detectBlocked ?? undefined}
          className="flex items-center gap-1 rounded-md bg-[var(--accent-solid)] px-3 py-1.5 text-sm font-medium text-white hover:bg-[var(--accent-solid-hover)] disabled:cursor-not-allowed disabled:opacity-50"
        >
          <ScanSearch size={15} className={loading ? "animate-pulse" : ""} />
          {loading ? "检测中…" : "开始检测"}
        </button>

        <span className="ml-auto text-xs text-[var(--text-faint)]">
          {lastRun
            ? `上次：${fmtCount(lastRun.groups)} 组 / ${fmtCount(lastRun.assets)} 张`
            : groups.length
              ? `${fmtCount(groups.length)} 组 / ${fmtCount(totalAssets)} 张`
              : "尚未检测"}
        </span>
      </div>

      <TaskBlockedBanner
        activeTask={active}
        blocked={detectBlocked ?? processBlocked}
        actionHint="重复检测与清理按钮"
        currentView="duplicates"
      />

      {stale && (
        <div className="border-b border-[var(--border)] bg-[var(--bg-panel)] px-4 py-1.5 text-xs text-[var(--warning)]">
          当前显示的是上次检测结果（
          {run!.kind === "near"
            ? `相似重复 · 阈值 ${run!.threshold}`
            : "完全重复"}
          ）；更改类型或阈值后请点击“开始检测”重新计算。
        </div>
      )}

      {nearMode && (
        <div className="border-b border-[var(--border)] bg-[var(--bg-panel)] px-4 py-1.5 text-xs text-[var(--warning)]">
          相似图仅供复核：禁止按相似度自动清理；请逐张人工处理（移入回收站请在图片查看/图库中操作）。
        </div>
      )}
      {hasStaleGroup && (
        <div className="border-b border-[var(--border)] bg-[var(--bg-panel)] px-4 py-1.5 text-xs text-[var(--warning)]">
          部分重复组的成员内容或位置已变化（已标记“结果过期”），不能处理；请点击“开始检测”重新检测。
        </div>
      )}
      {notice && groups.length === 0 && (
        <div className="border-b border-[var(--border)] bg-[var(--bg-panel)] px-4 py-1.5 text-xs text-[var(--success)]">
          {notice}
        </div>
      )}

      {error && (
        <div className="flex items-center justify-between border-b border-[var(--danger)] bg-[var(--bg-panel)] px-4 py-2 text-sm text-[var(--danger)]">
          <span className="min-w-0 break-words">{error}</span>
          <button
            onClick={clearError}
            className="ml-2 shrink-0 text-xs text-[var(--text-muted)] hover:text-[var(--text)]"
          >
            关闭
          </button>
        </div>
      )}

      {/* Group stream */}
      <div className="flex-1 overflow-auto p-4">
        {groups.length === 0 ? (
          <EmptyState loading={loading} onDetect={() => void detect()} />
        ) : (
          <div className="flex flex-col gap-5">
            {groups.map((g, gi) => {
              const checked = selIds.includes(g.id);
              return (
                <section
                  key={g.id}
                  className="rounded-xl border border-[var(--border)] bg-[var(--bg-panel)]"
                >
                  <header className="flex items-center gap-2 border-b border-[var(--border)] px-3 py-2">
                    <input
                      type="checkbox"
                      checked={checked && !g.stale}
                      disabled={!!g.stale}
                      onChange={() => toggleGroup(g.id)}
                      title={g.stale ? "结果已过期，请重新检测" : "选择此组"}
                    />
                    <Copy size={14} className="text-[var(--text-faint)]" />
                    <span className="text-sm font-medium">组 {gi + 1}</span>
                    <span className="text-xs text-[var(--text-faint)]">
                      {fmtCount(g.assets.length)} 张 · 点击图片切换保留
                    </span>
                    {g.stale && (
                      <span
                        className="rounded bg-[var(--warning)]/15 px-1.5 py-0.5 text-[10px] text-[var(--warning)]"
                        title={g.stale_reason ?? "成员内容或位置已变化，请重新检测"}
                      >
                        结果过期 · 请重新检测
                      </span>
                    )}
                    <button
                      onClick={() => void setIgnored(g.id, true)}
                      className="ml-auto rounded-md border border-[var(--border)] px-2 py-0.5 text-[11px] text-[var(--text-faint)] hover:bg-[var(--bg-hover)] hover:text-[var(--text)]"
                      title="忽略此组（不再显示）"
                    >
                      忽略
                    </button>
                  </header>
                  {g.stale && (
                    <div className="border-b border-[var(--border)] px-3 py-1.5 text-[11px] text-[var(--warning)]">
                      此组已过期，不再可处理：{g.stale_reason ?? "成员内容或位置已变化，请重新检测"}
                    </div>
                  )}
                  <div className="flex flex-wrap gap-3 p-3">
                    {g.assets.map((a) => (
                      <button
                        key={a.asset_id}
                        onClick={() => {
                          if (!g.stale) void setKeeper(g.id, a.asset_id);
                        }}
                        onContextMenu={(e) => {
                          e.preventDefault();
                          e.stopPropagation();
                          setCtxMenu({
                            groupId: g.id,
                            stale: !!g.stale,
                            asset: a,
                            x: e.clientX,
                            y: e.clientY,
                          });
                        }}
                        disabled={!!g.stale}
                        title={`${displayName(a.folder)}/${a.filename}（右键可定位目录或移入回收站）`}
                        className={`flex w-40 flex-col overflow-hidden rounded-lg border bg-[var(--bg-elevated)] text-left transition-colors ${
                          a.is_keeper
                            ? "border-[var(--success)] ring-1 ring-[var(--success)]"
                            : "border-[var(--border)] hover:border-[var(--accent)]"
                        }`}
                      >
                        <div className="relative aspect-square bg-[var(--bg-hover)]">
                          {a.content_hash ? (
                            <SafeImg
                              src={thumbUrl(a.content_hash, 320)}
                              alt={a.filename}
                              loading="lazy"
                              className="h-full w-full object-cover"
                            />
                          ) : (
                            <div className="flex h-full w-full items-center justify-center text-[var(--text-faint)]">
                              <ImageIcon size={24} />
                            </div>
                          )}
                          <span
                            className={`absolute right-1.5 top-1.5 rounded px-1.5 py-0.5 text-[11px] font-medium ${
                              a.is_keeper
                                ? "bg-[var(--success)] text-white"
                                : "bg-black/60 text-white/80"
                            }`}
                          >
                            {a.is_keeper ? "保留" : "将回收"}
                          </span>
                          {!canAutoClean && a.is_keeper && (
                            <span className="absolute bottom-1.5 left-1.5 rounded bg-black/60 px-1 py-0.5 text-[10px] text-white/80">
                              仅供复核
                            </span>
                          )}
                          {a.distance_bits !== null && a.distance_bits > 0 && (
                            <span className="absolute bottom-1.5 left-1.5 rounded bg-black/60 px-1 py-0.5 text-[10px] text-white/80">
                              差 {a.distance_bits} bit
                            </span>
                          )}
                        </div>
                        <div className="px-2 py-1.5">
                          <div
                            className="truncate text-xs text-[var(--text)]"
                            title={a.filename}
                          >
                            {a.filename}
                          </div>
                          <div className="truncate text-[11px] text-[var(--text-faint)]">
                            {displayName(a.folder)} ·{" "}
                            {fmtDims(a.width, a.height)} ·{" "}
                            {formatSize(a.size)}
                          </div>
                        </div>
                      </button>
                    ))}
                  </div>
                </section>
              );
            })}
          </div>
        )}
      </div>

      {/* Bottom bar */}
      {groups.length > 0 && (
        <div className="flex flex-wrap items-center gap-2 border-t border-[var(--border)] bg-[var(--bg-panel)] px-4 py-2">
          <span className="text-sm text-[var(--text-muted)]">
            共 {fmtCount(groups.length)} 组 · 已选 {fmtCount(selectedGroups.length)} 组 ·
            {canAutoClean ? `将回收 ${fmtCount(recyclable)} 张` : "相似图仅供人工复核"}
          </span>
          <button
            onClick={selectAllGroups}
            className="rounded-md border border-[var(--border)] px-2 py-1 text-xs text-[var(--text-muted)] hover:bg-[var(--bg-hover)]"
          >
            全选组
          </button>
          <button
            onClick={() => invertGroupSelection?.()}
            className="rounded-md border border-[var(--border)] px-2 py-1 text-xs text-[var(--text-muted)] hover:bg-[var(--bg-hover)]"
          >
            反选组
          </button>
          <button
            onClick={clearGroupSelection}
            className="rounded-md border border-[var(--border)] px-2 py-1 text-xs text-[var(--text-muted)] hover:bg-[var(--bg-hover)]"
          >
            清除多选
          </button>
          <div className="ml-auto flex items-center gap-2">
            <button
              onClick={() => void onProcess("selected")}
              disabled={loading || !canAutoClean || recyclableSelected === 0 || processBlocked !== null}
              title={processBlocked ?? (canAutoClean ? undefined : "相似图仅供复核，禁止自动清理")}
              className="flex items-center gap-1 rounded-md border border-[var(--danger)] px-3 py-1.5 text-sm font-medium text-[var(--danger)] hover:bg-[var(--danger)] hover:text-white disabled:cursor-not-allowed disabled:opacity-50"
            >
              <Trash2 size={15} />
              处理选中组（{fmtCount(recyclableSelected)} 张）
            </button>
            <button
              onClick={() => void onProcess("all")}
              disabled={loading || !canAutoClean || recyclable === 0 || processBlocked !== null}
              title={processBlocked ?? (canAutoClean ? undefined : "相似图仅供复核，禁止自动清理")}
              className="flex items-center gap-1 rounded-md bg-[var(--danger)] px-3 py-1.5 text-sm font-medium text-white hover:opacity-90 disabled:cursor-not-allowed disabled:opacity-50"
            >
              <Trash2 size={15} />
              处理全部非保留项
            </button>
          </div>
        </div>
      )}

      {/* Toast */}
      {toast && (
        <div className="absolute bottom-16 left-1/2 z-40 -translate-x-1/2 rounded-lg border border-[var(--border)] bg-[var(--bg-elevated)] px-4 py-2 shadow-[var(--shadow)]">
          <div className="flex items-center gap-3">
            <span className="text-sm">{toast.message}</span>
            {toast.opId && (
              <button
                onClick={() => void undoLast()}
                className="rounded-md bg-[var(--accent-soft)] px-2 py-1 text-sm font-medium text-[var(--accent)] hover:bg-[var(--accent-solid)] hover:text-white"
              >
                撤销
              </button>
            )}
            <button
              onClick={dismissToast}
              className="text-[var(--text-faint)] hover:text-[var(--text)]"
            >
              <X size={15} />
            </button>
          </div>
        </div>
      )}

      {ctxMenu &&
        (() => {
          const target = ctxMenu.asset;
          const items: ContextMenuEntry[] = [
            ...(!ctxMenu.stale && !target.is_keeper
              ? [
                  {
                    key: "keeper",
                    label: "设为保留项",
                    icon: <Check size={13} />,
                    onClick: () => void setKeeper(ctxMenu.groupId, target.asset_id),
                  } satisfies ContextMenuEntry,
                ]
              : []),
            {
              key: "reveal",
              label: "在资源管理器中显示",
              icon: <FolderOpen size={13} />,
              disabled: !target.content_hash,
              onClick: () => {
                if (!target.content_hash) return;
                void revealAsset(target.asset_id, target.content_hash).catch(
                  (err) => useDuplicatesStore.setState({ error: String(err) }),
                );
              },
            },
            { type: "separator", key: "sep-trash" },
            {
              key: "trash",
              label: "移入回收站（当前这 1 张）",
              icon: <Trash2 size={13} />,
              danger: true,
              disabled: loading || processBlocked !== null,
              title: processBlocked ?? undefined,
              onClick: () => setPendingTrash(target),
            },
          ];
          return (
            <AssetContextMenu
              x={ctxMenu.x}
              y={ctxMenu.y}
              items={items}
              onClose={() => setCtxMenu(null)}
            />
          );
        })()}

      {pendingTrash && (
        <TrashConfirmDialog
          items={[
            {
              id: pendingTrash.asset_id,
              filename: pendingTrash.filename,
              content_hash: pendingTrash.content_hash,
            },
          ]}
          scope="single"
          busy={loading}
          onCancel={() => {
            if (!loading) setPendingTrash(null);
          }}
          onConfirm={() => {
            const id = pendingTrash.asset_id;
            setPendingTrash(null);
            void trashAsset?.(id);
          }}
        />
      )}
    </div>
  );
}

function TabButton({
  active,
  disabled,
  onClick,
  children,
}: {
  active: boolean;
  disabled?: boolean;
  onClick: () => void;
  children: React.ReactNode;
}) {
  return (
    <button
      onClick={onClick}
      disabled={disabled}
      title={disabled ? "检测中，暂不可切换查重类型" : undefined}
      className={`px-3 py-1.5 text-sm ${
        active
          ? "bg-[var(--accent-solid)] text-white"
          : "text-[var(--text-muted)] hover:bg-[var(--bg-hover)]"
      } disabled:cursor-not-allowed disabled:opacity-50`}
    >
      {children}
    </button>
  );
}

function EmptyState({
  loading,
  onDetect,
}: {
  loading: boolean;
  onDetect: () => void;
}) {
  const active = useTaskGate((s) => s.active);
  const detectBlocked = blockedReason("dups_detect", active);
  return (
    <div className="flex h-full flex-col items-center justify-center gap-3 text-center">
      <div className="flex h-14 w-14 items-center justify-center rounded-xl bg-[var(--accent-soft)] text-[var(--accent)]">
        <Copy size={26} />
      </div>
      <div>
        <p className="font-medium">还没有查重结果</p>
        <p className="mt-1 text-sm text-[var(--text-muted)]">
          选择「完全重复」或「相似重复」，点击“开始检测”。
        </p>
      </div>
      <button
        onClick={onDetect}
        disabled={loading || detectBlocked !== null}
        title={detectBlocked ?? (loading ? "检测中，请稍候" : undefined)}
        className="mt-1 flex items-center gap-1 rounded-md bg-[var(--accent-solid)] px-3 py-1.5 text-sm font-medium text-white hover:bg-[var(--accent-solid-hover)] disabled:cursor-not-allowed disabled:opacity-50"
      >
        <ScanSearch size={15} />
        开始检测
      </button>
    </div>
  );
}
