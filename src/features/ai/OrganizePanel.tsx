import { useEffect, useState } from "react";
import {
  AlertTriangle,
  Archive,
  CheckCircle2,
  Play,
  RefreshCw,
  RotateCcw,
  ScanFace,
  Sparkles,
  Square,
  X,
} from "lucide-react";
import {
  thumbUrl,
  type OrganizeItemDto,
} from "@/lib/ipc";
import { displayName, fmtCount } from "@/lib/format";
import SafeImg from "@/components/SafeImg";
import CharacterPicker from "@/components/CharacterPicker";
import TaskBlockedBanner from "@/components/TaskBlockedBanner";
import GroupViewer from "@/features/lightbox/GroupViewer";
import { useUiStore } from "@/stores/ui";
import { useTaskGate, blockedReason } from "@/lib/taskGate";
import { useOrganizeStore } from "./organizeStore";
import {
  ORGANIZE_AI_BATCH_SIZE,
  ORGANIZE_STAGE_OPTIONS,
  primaryActionInfo,
} from "./organizeCards";
import OrganizeHome from "./OrganizeHome";

export type OrganizeTool = "identify" | "cluster" | "calibrate";

function makeZoom(items: OrganizeItemDto[], item: OrganizeItemDto) {
  const available = items.filter((it) => it.content_hash || it.thumb_hash);
  return {
    items: available.map((it) => ({
      id: it.asset_id,
      hash: it.content_hash || it.thumb_hash,
      title: it.filename,
      folder: it.folder,
    })),
    start: Math.max(
      0,
      available.findIndex((it) => it.id === item.id),
    ),
  };
}

const STATE_LABEL: Record<string, string> = {
  unprocessed: "未处理",
  archived: "已归档",
  pending_name: "待命名",
  deferred: "暂缓",
  conflict: "冲突",
};

function charsForPicker(chars: { name: string; count: number; display_name?: string; cover_hash?: string | null }[]) {
  return chars.map((c) => ({
    name: c.name,
    count: c.count,
    display_name: c.display_name,
    cover_hash: c.cover_hash,
  }));
}

function Thumb({
  item,
  size = 56,
  onZoom,
}: {
  item: OrganizeItemDto;
  size?: number;
  onZoom?: () => void;
}) {
  const style = { width: size, height: size };
  if (!item.content_hash) {
    return (
      <div
        style={style}
        className="flex shrink-0 items-center justify-center rounded bg-[var(--bg-hover)] text-[var(--text-faint)]"
      >
        <AlertTriangle size={16} />
      </div>
    );
  }
  return (
    <button
      type="button"
      onClick={onZoom}
      title={`${item.filename} · 点击放大`}
      className="relative shrink-0 overflow-hidden rounded border border-transparent hover:border-[var(--accent)]"
      style={style}
      data-organize-thumb={item.id}
    >
      <SafeImg
        src={thumbUrl(item.content_hash, 320)}
        alt={item.filename}
        loading="lazy"
        className="h-full w-full object-contain"
      />
    </button>
  );
}

function DeferredTab() {
  const { deferred, acting, undeferItems, setZoom } = useOrganizeStore();
  if (deferred.length === 0) {
    return (
      <div className="p-6 text-center text-sm text-[var(--text-muted)]">
        没有暂缓的图片。暂缓只表示稍后处理，单独列出，可随时恢复待审。
      </div>
    );
  }
  return (
    <div className="flex flex-col gap-2 p-4">
      <div className="flex items-center gap-2">
        <span className="text-sm text-[var(--text-muted)]">{fmtCount(deferred.length)} 张暂缓</span>
        <button
          type="button"
          disabled={acting}
          onClick={() => void undeferItems(deferred.map((d) => d.id))}
          className="ml-auto flex items-center gap-1 rounded border border-[var(--border)] px-2 py-1 text-xs text-[var(--text-muted)] hover:bg-[var(--bg-hover)] disabled:opacity-50"
        >
          <RotateCcw size={12} />
          全部恢复待审
        </button>
      </div>
      <div className="grid grid-cols-2 gap-2 md:grid-cols-3">
        {deferred.map((it) => (
          <div
            key={it.id}
            className="flex items-center gap-2 rounded-lg border border-[var(--border)] bg-[var(--bg-elevated)] p-2"
            data-deferred-item={it.id}
          >
            <Thumb item={it} size={88} onZoom={() => setZoom(makeZoom(deferred, it))} />
            <div className="min-w-0 flex-1">
              <div className="truncate text-xs" title={it.filename}>
                {it.filename}
              </div>
              <div className="truncate text-[10px] text-[var(--text-faint)]">{it.rel_path}</div>
            </div>
            <button
              type="button"
              onClick={() => void undeferItems([it.id])}
              disabled={acting}
              className="flex items-center gap-1 rounded border border-[var(--border)] px-2 py-1 text-[11px] text-[var(--text-muted)] hover:bg-[var(--bg-hover)] disabled:opacity-50"
            >
              <RotateCcw size={11} />
              恢复待审
            </button>
          </div>
        ))}
      </div>
    </div>
  );
}

function ConflictTab() {
  const { conflicts, chars, acting, retryConflicts, confirmOne, setZoom } = useOrganizeStore();
  const pickerChars = charsForPicker(chars);
  const [chosen, setChosen] = useState<Record<number, string>>({});
  if (conflicts.length === 0) {
    return (
      <div className="p-6 text-center text-sm text-[var(--text-muted)]">
        没有冲突项。文件变更、身份不明或移动失败时会出现在这里，可查看原因与实际位置后重试或手动归档。
      </div>
    );
  }
  return (
    <div className="flex flex-col gap-2 p-4">
      <div className="flex items-center gap-2">
        <span className="text-sm text-[var(--text-muted)]">{fmtCount(conflicts.length)} 项冲突</span>
        <button
          type="button"
          disabled={acting}
          onClick={() => void retryConflicts([])}
          className="ml-auto flex items-center gap-1 rounded border border-[var(--border)] px-2 py-1 text-xs text-[var(--text-muted)] hover:bg-[var(--bg-hover)] disabled:opacity-50"
        >
          <RefreshCw size={12} />
          全部重试
        </button>
      </div>
      {conflicts.map((it) => (
        <div
          key={it.id}
          className="flex flex-wrap items-center gap-2 rounded-lg border border-[var(--danger)]/50 bg-[var(--bg-panel)] p-2"
          data-conflict-item={it.id}
        >
          <Thumb item={it} size={88} onZoom={() => setZoom(makeZoom(conflicts, it))} />
          <div className="min-w-[180px] flex-1">
            <div className="truncate text-xs font-medium" title={it.filename}>
              {it.filename}
            </div>
            <div className="text-[11px] text-[var(--danger)]">
              {it.reason ?? "需要人工处理"}
            </div>
            <div className="text-[10px] text-[var(--text-faint)]">
              实际位置：{it.actual_rel_path ?? "未找到文件"}
              {it.actual_rel_path && it.actual_rel_path !== it.rel_path
                ? `（索引：${it.rel_path}）`
                : ""}
            </div>
          </div>
          <button
            type="button"
            onClick={() => void retryConflicts([it.id])}
            disabled={acting}
            className="flex items-center gap-1 rounded border border-[var(--border)] px-2 py-1 text-[11px] text-[var(--text-muted)] hover:bg-[var(--bg-hover)] disabled:opacity-50"
          >
            <RefreshCw size={11} />
            重试
          </button>
          <CharacterPicker
            chars={pickerChars}
            value={chosen[it.id] ?? ""}
            onChange={(v) => setChosen((c) => ({ ...c, [it.id]: v }))}
            disabled={acting}
            allowCreate
            className="w-44"
            placeholder="手动归档到人物"
            ariaLabel={`为冲突项 ${it.filename} 选择人物`}
          />
          <button
            type="button"
            disabled={acting || !(chosen[it.id] ?? "").trim()}
            onClick={() => void confirmOne(it, (chosen[it.id] ?? "").trim(), null, null)}
            className="rounded bg-[var(--accent-solid)] px-2 py-1 text-[11px] font-medium text-white disabled:opacity-50"
          >
            手动归档
          </button>
        </div>
      ))}
    </div>
  );
}

function AllListTab() {
  const {
    list,
    listTotal,
    listFilter,
    listQuery,
    listLoading,
    listLoadingMore,
    chars,
    acting,
    loadList,
    loadMoreList,
    confirmOne,
    deferItems,
    undeferItems,
    retryConflicts,
    setZoom,
  } = useOrganizeStore();
  const [q, setQ] = useState(listQuery);
  const [chosen, setChosen] = useState<Record<number, string>>({});
  const [filter, setFilter] = useState(listFilter);
  const pickerChars = charsForPicker(chars);

  useEffect(() => {
    setQ(listQuery);
    setFilter(listFilter);
  }, [listQuery, listFilter]);

  return (
    <div className="flex flex-col gap-2 p-4">
      <div className="flex flex-wrap items-center gap-2">
        <select
          value={filter}
          onChange={(e) => {
            setFilter(e.target.value);
            void loadList(e.target.value, q);
          }}
          className="rounded border border-[var(--border)] bg-[var(--bg-elevated)] px-2 py-1 text-xs"
          aria-label="按状态筛选清单"
        >
          <option value="all">全部（{fmtCount(listTotal)}）</option>
          <option value="unprocessed">未处理</option>
          <option value="archived">已归档</option>
          <option value="pending_name">待命名</option>
          <option value="deferred">暂缓</option>
          <option value="conflict">冲突</option>
        </select>
        <input
          value={q}
          onChange={(e) => setQ(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter") void loadList(filter, q);
          }}
          placeholder="搜索文件名 / 路径（Enter 查询）"
          className="w-64 rounded border border-[var(--border)] bg-[var(--bg-elevated)] px-2 py-1 text-xs"
          aria-label="搜索本轮清单"
        />
        <button
          type="button"
          onClick={() => void loadList(filter, q)}
          disabled={listLoading}
          className="rounded border border-[var(--border)] px-2 py-1 text-xs text-[var(--text-muted)] hover:bg-[var(--bg-hover)] disabled:opacity-50"
        >
          查询
        </button>
        <span className="text-xs text-[var(--text-faint)]">
          {listLoading ? "加载中…" : `显示 ${fmtCount(list.length)} / ${fmtCount(listTotal)}`}
        </span>
      </div>
      <div className="flex flex-col gap-1.5">
        {list.map((it) => (
          <div
            key={it.id}
            className="flex flex-wrap items-center gap-2 rounded-lg border border-[var(--border)] bg-[var(--bg-elevated)] p-2"
            data-list-item={it.id}
          >
            <Thumb item={it} size={88} onZoom={() => setZoom(makeZoom(list, it))} />
            <div className="min-w-[180px] flex-1">
              <div className="truncate text-xs" title={it.rel_path}>
                {it.filename}
                <span className="ml-2 text-[10px] text-[var(--text-faint)]">{it.rel_path}</span>
              </div>
              <div className="truncate text-[10px] text-[var(--text-muted)]">
                <span className="mr-1 rounded bg-[var(--bg-hover)] px-1">{STATE_LABEL[it.state] ?? it.state}</span>
                {it.archived_folder ? `→ ${displayName(it.archived_folder)}` : displayName(it.folder)}
                {it.reason ? ` · ${it.reason}` : ""}
                {it.actual_rel_path && it.state === "conflict" ? ` · 实际：${it.actual_rel_path}` : ""}
              </div>
            </div>
            {it.state !== "archived" && (
              <>
                <CharacterPicker
                  chars={pickerChars}
                  value={chosen[it.id] ?? ""}
                  onChange={(v) => setChosen((c) => ({ ...c, [it.id]: v }))}
                  disabled={acting}
                  allowCreate
                  className="w-40"
                  placeholder="手动指派/新建"
                  ariaLabel={`为 ${it.filename} 选择人物`}
                />
                <button
                  type="button"
                  disabled={acting || !(chosen[it.id] ?? "").trim()}
                  onClick={() => void confirmOne(it, (chosen[it.id] ?? "").trim(), null, null)}
                  className="rounded bg-[var(--accent-solid)] px-2 py-1 text-[11px] font-medium text-white disabled:opacity-50"
                >
                  归档
                </button>
              </>
            )}
            {it.state === "unprocessed" && (
              <button
                type="button"
                disabled={acting}
                onClick={() => void deferItems([it.id])}
                className="rounded border border-[var(--border)] px-2 py-1 text-[11px] text-[var(--text-muted)] hover:bg-[var(--bg-hover)] disabled:opacity-50"
              >
                暂缓
              </button>
            )}
            {it.state === "deferred" && (
              <button
                type="button"
                disabled={acting}
                onClick={() => void undeferItems([it.id])}
                className="rounded border border-[var(--border)] px-2 py-1 text-[11px] text-[var(--text-muted)] hover:bg-[var(--bg-hover)] disabled:opacity-50"
              >
                恢复待审
              </button>
            )}
            {it.state === "conflict" && (
              <button
                type="button"
                disabled={acting}
                onClick={() => void retryConflicts([it.id])}
                className="rounded border border-[var(--border)] px-2 py-1 text-[11px] text-[var(--text-muted)] hover:bg-[var(--bg-hover)] disabled:opacity-50"
              >
                重试
              </button>
            )}
          </div>
        ))}
        {!listLoading && list.length === 0 && (
          <div className="py-8 text-center text-sm text-[var(--text-faint)]">没有匹配的图片</div>
        )}
        {list.length > 0 && list.length < listTotal && (
          <button
            type="button"
            onClick={() => void loadMoreList()}
            disabled={listLoadingMore}
            className="mx-auto mt-1 rounded-md border border-[var(--border)] px-3 py-1 text-xs text-[var(--text-muted)] hover:bg-[var(--bg-hover)] disabled:opacity-50"
          >
            {listLoadingMore
              ? "加载中…"
              : `加载更多（已显示 ${fmtCount(list.length)} / ${fmtCount(listTotal)}）`}
          </button>
        )}
      </div>
    </div>
  );
}

function CountChip({
  label,
  value,
  tone,
}: {
  label: string;
  value: number;
  tone: "success" | "warning" | "muted" | "danger" | "accent";
}) {
  const cls: Record<string, string> = {
    success: "text-[var(--success)]",
    warning: "text-[var(--warning)]",
    muted: "text-[var(--text-muted)]",
    danger: "text-[var(--danger)]",
    accent: "text-[var(--accent)]",
  };
  return (
    <span className="flex items-center gap-1">
      <span className="text-[var(--text-faint)]">{label}</span>
      <span className={`font-[var(--font-num)] font-semibold ${cls[tone]}`}>{fmtCount(value)}</span>
    </span>
  );
}

export default function OrganizePanel({
  onOpenTool,
}: {
  onOpenTool?: (tool: OrganizeTool) => void;
} = {}) {
  const {
    state,
    acting,
    loading,
    aiRunning,
    aiStopping,
    aiRemaining,
    stageLimit = 300,
    stageProcessed = 0,
    clusterPending,
    referenceState,
    referenceMessage,
    referenceUsable,
    unnamedTotal,
    message,
    error,
    restoreReport,
    review,
    groups,
    deferred,
    conflicts,
    startOrganizeFlow,
    stopAiLoop,
    setStageLimit,
    load,
    loadChars,
    retryFeedback,
    retryDocs,
    restoreDocs,
    dismissMessage,
    dismissError,
  } = useOrganizeStore();
  const reviewed = state?.reviewed ?? 0;
  const docsError = state?.docs_error ?? null;
  const feedbackPending = state?.feedback_pending ?? 0;
  const [tab, setTab] = useState<"cards" | "deferred" | "conflict" | "all">("cards");
  const zoom = useOrganizeStore((s) => s.zoom);

  useEffect(() => {
    void load();
    void loadChars();
  }, [load, loadChars]);

  const activeTask = useTaskGate((s) => s.active);
  const job = useUiStore((s) => s.job);
  const startBlocked = blockedReason("organize_start", activeTask);
  const restoreBlocked = blockedReason("organize_restore_docs", activeTask);

  const round = state?.round;
  const counts = state?.counts;
  const roundTotal = round?.total ?? 0;
  const activeJob = job && !job.finished ? job : null;
  const effectiveRefUsable =
    referenceUsable ?? (referenceState ?? "ready") !== "missing";
  const inClusterPhase =
    !effectiveRefUsable ||
    (activeJob?.kind === "organize-ai" &&
      (activeJob.phase === "cluster" ||
        activeJob.phase === "group" ||
        (activeJob.message?.includes("分组") ?? false)));
  const baseDone =
    roundTotal > 0 ? Math.max(0, roundTotal - (aiRemaining ?? 0)) : 0;
  const liveBatchDone =
    activeJob?.kind === "organize-ai" && (!inClusterPhase || !effectiveRefUsable)
      ? activeJob.done
      : 0;
  const overallDone =
    roundTotal > 0 ? Math.min(roundTotal, baseDone + liveBatchDone) : 0;
  const overallPct =
    roundTotal > 0 ? Math.min(100, Math.round((overallDone / roundTotal) * 100)) : 0;
  const stageTarget =
    stageLimit > 0
      ? Math.min(stageLimit, stageProcessed + (aiRemaining ?? 0))
      : roundTotal;
  const stageDone =
    stageLimit > 0
      ? Math.min(stageTarget, stageProcessed + liveBatchDone)
      : overallDone;
  const stagePct =
    stageTarget > 0 ? Math.min(100, Math.round((stageDone / stageTarget) * 100)) : overallPct;
  const readyKnownCount = review?.known?.length ?? 0;
  const readyUnknownCount = review?.unknown?.length ?? 0;
  const showProgressCard = aiRunning;
  const action = primaryActionInfo({
    hasRound: !!round,
    unnamedTotal: unnamedTotal ?? 0,
    referenceState: referenceState ?? "ready",
    referenceUsable: effectiveRefUsable,
    aiRunning,
    aiStopping,
    aiRemaining: aiRemaining ?? 0,
    busy: acting || loading,
  });
  const primaryDisabled =
    action.disabled || (action.kind !== "stop" && !!startBlocked);

  if (loading && !state) {
    return (
      <div className="p-6 text-sm text-[var(--text-muted)]">
        正在核对整理进度…
      </div>
    );
  }

  const tabs: { key: typeof tab; label: string }[] = [
    { key: "cards", label: "人物卡" },
    { key: "deferred", label: `暂缓（${fmtCount(counts?.deferred ?? 0)}）` },
    { key: "conflict", label: `冲突（${fmtCount(counts?.conflict ?? 0)}）` },
    { key: "all", label: "全部清单" },
  ];

  return (
    <div className="flex h-full min-h-0 flex-col" data-organize-panel="true">
      {!aiRunning && (
        <TaskBlockedBanner
          activeTask={activeTask}
          blocked={startBlocked}
          actionHint="开始/继续整理与恢复操作"
          currentView="ai"
        />
      )}
      {/* Home header: realtime count + one primary action + on-demand tools */}
      <div className="border-b border-[var(--border)] bg-[var(--bg-panel)] px-4 py-2.5">
        <div className="flex flex-wrap items-start gap-3">
          <div className="min-w-0 flex-1">
            <div className="flex flex-wrap items-center gap-2">
              <h2 className="text-sm font-semibold">智能整理</h2>
              <span className="rounded bg-[var(--accent-soft)] px-1.5 py-0.5 text-[10px] text-[var(--accent)]">
                日常入口
              </span>
              <span className="text-xs text-[var(--text-muted)]" data-unnamed-total>
                当前未命名{" "}
                <strong className="font-[var(--font-num)] text-base text-[var(--text)]">
                  {fmtCount(unnamedTotal ?? 0)}
                </strong>{" "}
                张
              </span>
              {round && (
                <span className="text-[11px] text-[var(--text-faint)]">
                  本轮共 {fmtCount(round.total)} 张 · 已核对 {fmtCount(reviewed ?? 0)} 张
                  {state?.new_since_start
                    ? ` · 新图未计入本轮 ${fmtCount(state.new_since_start)}`
                    : ""}
                </span>
              )}
            </div>
            <p className="mt-1 text-xs leading-relaxed text-[var(--text-muted)]">
              {round
                  ? "先处理未命名图片：复核下方人物卡，只有你勾选并点确认的图片才会移动；其余留待处理。"
                  : "把未命名图片逐张确认后归入人物目录；AI 只给建议，只有你确认的图片才会移动。"}
            </p>
            <div className="mt-1.5 flex flex-wrap items-center gap-x-3 gap-y-1 text-[11px]">
              {round && (
                <>
                  <CountChip label="已归档" value={counts?.archived ?? 0} tone="success" />
                  <CountChip label="待命名" value={counts?.pending_name ?? 0} tone="warning" />
                  <CountChip label="暂缓" value={counts?.deferred ?? 0} tone="muted" />
                  <CountChip label="冲突" value={counts?.conflict ?? 0} tone="danger" />
                  <CountChip label="未处理" value={counts?.unprocessed ?? 0} tone="accent" />
                  {groups.filter((g) => g.status === "open").length > 0 && (
                    <span className="text-[var(--text-faint)]">
                      待命名组 {groups.filter((g) => g.status === "open").length} 个
                    </span>
                  )}
                </>
              )}
              <span
                className="ml-auto flex flex-wrap items-center gap-1 text-[10px] text-[var(--text-faint)]"
                title="待命名组、锁定成员与拒绝决定额外保存在图库 _aim_public_docs/organize_state.json"
              >
                {docsError ? (
                  <>
                    <AlertTriangle size={11} className="text-[var(--danger)]" />
                    <span className="text-[var(--danger)]">_aim_public_docs 保存失败：{docsError}</span>
                    <button
                      type="button"
                      onClick={() => void retryDocs()}
                      className="rounded border border-[var(--danger)] px-1.5 py-0.5 text-[var(--danger)]"
                    >
                      重试保存
                    </button>
                  </>
                ) : state?.docs_saved_at ? (
                  <>
                    <CheckCircle2 size={11} className="text-[var(--success)]" />
                    _aim_public_docs 已保存
                  </>
                ) : null}
                {feedbackPending ? (
                  <button
                    type="button"
                    onClick={() => void retryFeedback()}
                    className="rounded border border-[var(--warning)] px-1.5 py-0.5 text-[var(--warning)]"
                  >
                    重试反馈（{feedbackPending}）
                  </button>
                ) : null}
              </span>
            </div>
            {referenceState && referenceState !== "ready" && (
              <div
                className="mt-1.5 flex items-start gap-1.5 rounded border border-[var(--warning)]/45 bg-[var(--warning)]/8 px-2.5 py-1.5 text-[11px] leading-relaxed text-[var(--text-muted)]"
                role="status"
                data-reference-warning
                data-reference-state={referenceState}
              >
                <AlertTriangle size={12} className="mt-0.5 shrink-0 text-[var(--warning)]" />
                <span>
                  {referenceState === "missing" || !effectiveRefUsable ? (
                    <>
                      {referenceMessage ?? "当前尚未构建人物参照"}：本次智能整理会跳过已知人物自动认人，直接完成相似面孔分组（不影响相似面孔分组）。如需自动认人，请前往「人物参照」
                      {referenceState === "missing" ? "构建" : "重新构建"}。
                    </>
                  ) : (
                    <>
                      {referenceMessage ?? "人物参照已过期"}：可直接开始，本次将沿用现有旧参照正常执行识图与分组，新加或变更抽样的人物暂未纳入最新参照（不影响相似面孔分组）。更新参照不会移动图片。
                    </>
                  )}
                  <button
                    type="button"
                    data-goto-reference
                    className="ml-2 font-medium text-[var(--accent)] underline hover:opacity-85"
                    onClick={() => useUiStore.getState().setView("reference")}
                  >
                    前往人物参照
                  </button>
                </span>
              </div>
            )}
            {showProgressCard && (
              <div
                className="mt-2 rounded-lg border border-[var(--accent)]/40 bg-[var(--accent-soft)]/40 p-2.5"
                role="status"
                data-testid="organize-progress-card"
              >
                <div className="flex flex-wrap items-center gap-2">
                  <Sparkles
                    size={14}
                    className="shrink-0 animate-pulse text-[var(--accent)]"
                  />
                  <span className="text-xs font-semibold text-[var(--text)]">
                    {aiStopping
                      ? "正在停止当前批次…"
                      : !effectiveRefUsable
                        ? "正在执行相似面孔分组（未构建人物参照，已跳过已知人物识图）"
                        : inClusterPhase
                          ? "第 2 步 / 共 2 步：正在跨批归组相似面孔"
                          : `第 1 步 / 共 2 步：正在后台识别已知人物（每批 ${ORGANIZE_AI_BATCH_SIZE} 张）`}
                  </span>
                  <div className="flex items-center gap-1 text-[10px]">
                    {effectiveRefUsable ? (
                      <>
                        <span
                          className={`rounded px-1.5 py-0.5 ${
                            !inClusterPhase
                              ? "bg-[var(--accent-solid)] text-white"
                              : "bg-[var(--bg-panel)] text-[var(--text-faint)]"
                          }`}
                        >
                          ① 识别已知人物
                        </span>
                        <span className="text-[var(--text-faint)]">→</span>
                        <span
                          className={`rounded px-1.5 py-0.5 ${
                            inClusterPhase
                              ? "bg-[var(--accent-solid)] text-white"
                              : "bg-[var(--bg-panel)] text-[var(--text-faint)]"
                          }`}
                        >
                          ② 相似面孔分组
                        </span>
                      </>
                    ) : (
                      <span className="rounded bg-[var(--accent-solid)] px-1.5 py-0.5 text-white">
                        相似面孔分组
                      </span>
                    )}
                  </div>
                  {aiRunning && (
                    <button
                      type="button"
                      disabled={aiStopping}
                      onClick={stopAiLoop}
                      className="ml-auto flex items-center gap-1 rounded border border-[var(--warning)]/60 bg-[var(--bg-panel)] px-2 py-0.5 text-[11px] font-medium text-[var(--warning)] hover:bg-[var(--bg-hover)] disabled:opacity-50"
                    >
                      <Square size={10} />
                      {aiStopping ? "停止中…" : "暂停处理"}
                    </button>
                  )}
                </div>

                <div className="mt-2 flex items-center gap-2.5">
                  <div className="h-2 flex-1 overflow-hidden rounded-full bg-[var(--bg-panel)]">
                    <div
                      className="h-full rounded-full bg-[var(--accent-solid)] transition-all duration-300"
                      style={{
                        width: `${
                          stageLimit > 0 && stageTarget > 0
                            ? stagePct
                            : overallPct
                        }%`,
                      }}
                    />
                  </div>
                  <span className="shrink-0 font-[var(--font-num)] text-xs font-semibold text-[var(--text)]">
                    {stageLimit > 0 && stageTarget > 0 && stageTarget < roundTotal
                      ? `本阶段 ${fmtCount(stageDone)} / ${fmtCount(stageTarget)} 张（${stagePct}%） · 总 ${fmtCount(overallDone)} / ${fmtCount(roundTotal)}`
                      : roundTotal > 0
                        ? `${fmtCount(overallDone)} / ${fmtCount(roundTotal)} 张（${overallPct}%）`
                        : "处理中…"}
                  </span>
                </div>

                <div className="mt-1.5 flex flex-wrap items-center gap-x-3 gap-y-0.5 text-[11px] text-[var(--text-muted)]">
                  <span>
                    {activeJob?.message
                      ? `${activeJob.message}${
                          activeJob.total > 0
                            ? `（本步 ${fmtCount(activeJob.done)} / ${fmtCount(activeJob.total)}）`
                            : ""
                        }`
                      : `剩余待处理约 ${fmtCount(aiRemaining ?? 0)} 张${
                          clusterPending ? "（含未知人物分组）" : ""
                        }`}
                  </span>
                  {(readyKnownCount > 0 || readyUnknownCount > 0) && (
                    <span className="text-[var(--success)]">
                      已可复核：{fmtCount(readyKnownCount)} 位已知人物 ·{" "}
                      {fmtCount(readyUnknownCount)} 组未知相似图（无需等待全部完成）
                    </span>
                  )}
                  {readyKnownCount === 0 && readyUnknownCount === 0 && (
                    <span className="text-[var(--text-faint)]">
                      首批完成后人物卡会自动出现，确认前不会移动任何图片
                    </span>
                  )}
                </div>
              </div>
            )}
            {!aiRunning && round && clusterPending && (
              <div className="mt-1.5 text-[11px] text-[var(--text-muted)]" role="status">
                {effectiveRefUsable
                  ? "已有识别结果；点击「继续整理」会补充生成未知人物分组。"
                  : "尚有未分组的未命名图片；点击「继续整理（仅分组）」可完成未知人物分组。"}
              </div>
            )}
            <div
              className="mt-2 flex flex-wrap items-center gap-1.5 text-[11px]"
              data-organize-tools
            >
              <button
                type="button"
                data-open-tool="tools"
                disabled={!onOpenTool}
                onClick={() => onOpenTool?.("identify")}
                className="flex items-center gap-1 rounded border border-[var(--border)] px-2 py-0.5 text-[var(--text-muted)] hover:bg-[var(--bg-hover)] disabled:opacity-50"
                title="打开识图工具（不自动运行）：按需识别已有角色、对未知角色分组或评估识别准确度"
              >
                <ScanFace size={11} />
                打开识图工具
              </button>
              <span className="text-[var(--text-faint)]">
                识图工具内再选范围和模式；不会自动执行，运行前需先勾选或明确选择范围，只有你确认后才移动图片。
              </span>
            </div>
          </div>

          <div className="flex max-w-[280px] shrink-0 flex-col items-end gap-1.5">
            <button
              type="button"
              data-primary-action={action.kind}
              disabled={primaryDisabled}
              onClick={() => {
                if (action.kind === "stop") stopAiLoop();
                else void startOrganizeFlow();
              }}
              title={startBlocked ?? action.hint}
              className={`flex items-center gap-1.5 rounded-md px-4 py-2 text-sm font-semibold text-white transition-colors disabled:opacity-50 ${
                action.kind === "stop"
                  ? "bg-[var(--warning)] hover:brightness-95"
                  : "bg-[var(--accent-solid)] hover:bg-[var(--accent-solid-hover)]"
              }`}
            >
              {action.kind === "stop" ? (
                <Square size={13} />
              ) : (
                <Play size={14} />
              )}
              {action.label}
            </button>
            <span className="text-right text-[11px] leading-4 text-[var(--text-faint)]">
              {startBlocked ?? action.hint}
            </span>
            <label
              className="flex items-center gap-1.5 text-[11px] text-[var(--text-muted)]"
              title="分阶段快速处理：先跑一部分最相似的供你确认，处理完再继续下一批，无需一次等全部跑完"
            >
              <span>本阶段上限</span>
              <select
                value={stageLimit}
                disabled={aiRunning || acting}
                onChange={(e) => setStageLimit?.(Number(e.target.value))}
                className="rounded border border-[var(--border)] bg-[var(--bg-elevated)] px-1.5 py-0.5 text-[11px] text-[var(--text)] disabled:opacity-50"
                data-stage-limit-select
              >
                {ORGANIZE_STAGE_OPTIONS.map((opt) => (
                  <option key={opt.value} value={opt.value}>
                    {opt.label}
                  </option>
                ))}
              </select>
            </label>
            <div className="flex flex-wrap items-center justify-end gap-1.5">
              <button
                type="button"
                onClick={() => void load()}
                disabled={acting || loading}
                title="刷新并重新核对进度/人物卡"
                className="flex items-center gap-1 rounded border border-[var(--border)] px-2 py-0.5 text-[11px] text-[var(--text-muted)] hover:bg-[var(--bg-hover)] disabled:opacity-50"
              >
                <RefreshCw size={11} className={loading ? "animate-spin" : ""} />
                刷新
              </button>
              <button
                type="button"
                onClick={() => void restoreDocs()}
                disabled={acting || aiRunning || !!restoreBlocked}
                title={
                  restoreBlocked ??
                  (aiRunning
                    ? "AI 后台识图中，暂不可恢复记录"
                    : "从图库 _aim_public_docs 恢复人工决定（按相对路径+内容标识匹配，歧义单列）")
                }
                className="rounded border border-[var(--border)] px-2 py-0.5 text-[11px] text-[var(--text-muted)] hover:bg-[var(--bg-hover)] disabled:opacity-50"
              >
                从 _aim_public_docs 恢复
              </button>
            </div>
          </div>
        </div>

        {(message || error) && (
          <div className="mt-1.5 flex flex-wrap items-center gap-2 text-xs">
            {message && (
              <span className="flex items-center gap-1 text-[var(--success)]">
                <CheckCircle2 size={12} />
                {message}
                <button
                  type="button"
                  onClick={dismissMessage}
                  className="text-[var(--text-faint)]"
                  aria-label="关闭提示"
                >
                  <X size={11} />
                </button>
              </span>
            )}
            {error && (
              <span className="flex max-w-full items-center gap-1 break-words text-[var(--danger)]">
                <AlertTriangle size={12} className="shrink-0" />
                {error}
                <button
                  type="button"
                  onClick={dismissError}
                  className="text-[var(--text-faint)]"
                  aria-label="关闭错误"
                >
                  <X size={11} />
                </button>
              </span>
            )}
          </div>
        )}
        {restoreReport && (
          <div className="mt-1.5 rounded border border-[var(--border)] bg-[var(--bg-elevated)] px-2 py-1 text-[11px] text-[var(--text-muted)]">
            恢复报告：匹配 {restoreReport.matched} · 组{" "}
            {restoreReport.applied_groups}（成员 {restoreReport.applied_members}
            ）· 暂缓 {restoreReport.applied_deferred} · 拒绝/排除{" "}
            {restoreReport.applied_rejected}
            {restoreReport.ambiguous.length > 0 && (
              <span className="ml-2 text-[var(--warning)]">
                歧义 {restoreReport.ambiguous.length}：
                {restoreReport.ambiguous
                  .slice(0, 5)
                  .map((a) => `${a.rel_path}（${a.reason}）`)
                  .join("；")}
              </span>
            )}
            {restoreReport.unmatched.length > 0 && (
              <span className="ml-2 text-[var(--text-faint)]">
                未匹配 {restoreReport.unmatched.length}
              </span>
            )}
          </div>
        )}
      </div>

      {/* Secondary tabs */}
      {round && (
        <div className="flex flex-wrap items-center gap-1 border-b border-[var(--border)] bg-[var(--bg-panel)] px-4 py-1.5">
          {tabs.map((t) => (
            <button
              key={t.key}
              type="button"
              data-organize-tab={t.key}
              onClick={() => setTab(t.key)}
              className={`rounded-md px-2.5 py-1 text-xs ${
                tab === t.key
                  ? "bg-[var(--accent-solid)] text-white"
                  : "text-[var(--text-muted)] hover:bg-[var(--bg-hover)]"
              }`}
            >
              {t.label}
            </button>
          ))}
          {deferred.length + conflicts.length > 0 && (
            <span className="ml-auto text-[11px] text-[var(--text-faint)]">
              暂缓与冲突保留原图位置，可随时恢复或重试
            </span>
          )}
        </div>
      )}

      {/* Body */}
      <div className="min-h-0 flex-1 overflow-auto">
        {!round ? (
          <div className="flex h-full flex-col items-center justify-center gap-3 p-6 text-center">
            <Archive size={30} className="text-[var(--text-faint)]" />
            <p className="text-sm font-medium">开始整理未命名图片</p>
            <p className="max-w-lg text-xs leading-relaxed text-[var(--text-muted)]">
              {unnamedTotal > 0
                ? `当前有 ${fmtCount(unnamedTotal)} 张未命名图片。点击右上角「${action.label}」后固定本轮清单，新图留到下一轮；后台分批识图，首批结果出来即可复核。`
                : "未命名目录暂无可整理图片。"}
              <br />
              AI 只给出建议；只有你勾选并确认的图片才会移动。不知道名字的图片可先锁定为待命名组。
            </p>
          </div>
        ) : tab === "cards" ? (
          <OrganizeHome />
        ) : tab === "deferred" ? (
          <DeferredTab />
        ) : tab === "conflict" ? (
          <ConflictTab />
        ) : (
          <AllListTab />
        )}
      </div>

      {zoom && (
        <GroupViewer
          items={zoom.items}
          start={zoom.start}
          onClose={() => useOrganizeStore.getState().setZoom(null)}
        />
      )}
    </div>
  );
}
