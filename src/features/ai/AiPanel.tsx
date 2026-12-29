import CharacterAvatar from "@/components/CharacterAvatar";
import CharacterPicker from "@/components/CharacterPicker";
import { requestConfirm } from "@/components/ConfirmDialog";
import TrashConfirmDialog, {
  type TrashConfirmItem,
} from "@/components/TrashConfirmDialog";
import { useEffect, useMemo, useState } from "react";
import {
  AlertTriangle,
  Check,
  CheckCircle2,
  FolderOpen,
  Gauge,
  Lock,
  ScanFace,
  Sparkles,
  Square,
  Trash2,
  Users,
  X,
} from "lucide-react";
import {
  jobCancel,
  revealAsset,
  thumbUrl,
  trashAssets,
  type AiIdentifyResult,
  type AiClusterGroup,
  type CharDto,
} from "@/lib/ipc";
import GroupViewer, { type GroupImage } from "@/features/lightbox/GroupViewer";
import { useUiStore } from "@/stores/ui";
import { displayName, fmtCount } from "@/lib/format";
import SafeImg from "@/components/SafeImg";
import TaskBlockedBanner from "@/components/TaskBlockedBanner";
import { taskLabel, useTaskGate } from "@/lib/taskGate";
import { useAiStore } from "./aiStore";
import OrganizePanel, { type OrganizeTool } from "./OrganizePanel";
import CalibrationPanel from "./CalibrationPanel";
import {
  AI_MODE_META,
  calibrationRangeSummary,
  computeRunRange,
} from "./aiRunRange";
import {
  CLUSTER_GROUP_PAGE_SIZE,
  REVIEW_PAGE_SIZE,
} from "./incrementalList";
import { useIncrementalWindow } from "./useIncrementalWindow";
import IncrementalFooter from "./IncrementalFooter";
import {
  decodeFailureText,
  IDENTIFY_REVIEW_MIN_SCORE,
  identifyErrorText,
  identifyOutcome,
  splitIdentifyCandidates,
  summarizeIdentifyResults,
  type ClusterIssueSummary,
} from "./aiStatus";

interface AssetSnap {
  filename: string;
  folder: string;
  content_hash: string | null;
}

export default function AiPanel() {
  const [view, setView] = useState<"organize" | "tools">(
    "organize",
  );
  const openTool = (tool: OrganizeTool) => {
    useAiStore.getState().setMode(tool);
    setView("tools");
  };
  return (
    <div className="flex h-full min-h-0 flex-col">
      <div className="flex items-center gap-1 border-b border-[var(--border)] bg-[var(--bg-panel)] px-4 py-1.5">
        <button
          type="button"
          data-ai-view="organize"
          onClick={() => setView("organize")}
          className={`flex items-center gap-1 rounded-md px-2.5 py-1 text-xs ${
            view === "organize"
              ? "bg-[var(--accent-solid)] text-white"
              : "text-[var(--text-muted)] hover:bg-[var(--bg-hover)]"
          }`}
        >
          <Sparkles size={12} />
          智能整理
        </button>
        <button
          type="button"
          data-ai-view="tools"
          onClick={() => setView("tools")}
          className={`flex items-center gap-1 rounded-md px-2.5 py-1 text-xs ${
            view === "tools"
              ? "bg-[var(--accent-solid)] text-white"
              : "text-[var(--text-muted)] hover:bg-[var(--bg-hover)]"
          }`}
        >
          <ScanFace size={12} />
          识图工具
        </button>
        <span className="ml-auto text-[10px] text-[var(--text-faint)]">
          {view === "organize"
            ? "先处理未命名图片，逐张确认后才移动；可随时回来继续。"
            : "按需识别已有角色、对未知角色分组或评估识别准确度；运行前先选范围，不自动移动图片。"}
        </span>
      </div>

      <div className="min-h-0 flex-1 overflow-hidden">
        {view === "organize" ? <OrganizePanel onOpenTool={openTool} /> : <ToolsPanel />}
      </div>
    </div>
  );
}

export function ToolsPanel() {
  const rejected = useAiStore((s) => s.rejected);
  const externalTask = useTaskGate((s) => s.active);
  const job = useUiStore((s) => s.job);
  const {
    status,
    reference,
    epoch,
    resultsToken,
    groupsToken,
    assets,
    poolTotal,
    selectedIds,
    scope,
    scopeFolder,
    chars,
    resultAssets,
    results,
    groups,
    clusterStats,
    calibration,
    feedback,
    mode,
    loading,
    activeOp,
    scopeLoading,
    assigning,
    message,
    error,
    load,
    setScope,
    toggleSelect,
    selectMany,
    selectAll,
    clearSelection,
    setMode,
    runIdentify,
    runCluster,
    runCalibrate,
    assignOne,
    assignGroup,
    rejectOne,
    dismissMessage,
    dismissError,
  } = useAiStore();

  const [explicitRange, setExplicitRange] = useState<"unnamed" | "pool" | null>(
    null,
  );
  const poolWindow = useIncrementalWindow(
    assets.length,
    `${epoch}:${scope}:${scopeFolder ?? ""}`,
    REVIEW_PAGE_SIZE,
  );
  const loadedAssets = useMemo(
    () => assets.slice(0, poolWindow.loaded),
    [assets, poolWindow.loaded],
  );
  const poolImages = useMemo<GroupImage[]>(
    () =>
      assets.flatMap((a) =>
        a.content_hash
          ? [
              {
                id: a.id,
                hash: a.content_hash,
                title: a.filename,
                folder: a.folder,
              },
            ]
          : [],
      ),
    [assets],
  );
  const [poolViewerId, setPoolViewerId] = useState<number | null>(null);
  const poolViewerIndex =
    poolViewerId === null
      ? -1
      : poolImages.findIndex((img) => img.id === poolViewerId);
  const [groupChar, setGroupChar] = useState<Record<string, string>>({});

  useEffect(() => {
    void load();
  }, [load]);

  useEffect(() => {
    if (mode === "cluster" && scope !== "unnamed" && !loading && !assigning) {
      void setScope("unnamed", null);
    }
  }, [mode, scope, loading, assigning, setScope]);

  // Range choice is isolated per scope/mode/library; checking images clears it.
  useEffect(() => {
    setExplicitRange(null);
  }, [epoch, mode, scope, scopeFolder]);
  useEffect(() => {
    if (selectedIds.length > 0 && explicitRange !== null) setExplicitRange(null);
  }, [selectedIds.length, explicitRange]);

  const liveAssets = useMemo(
    () => new Map(assets.map((a) => [a.id, a] as const)),
    [assets],
  );
  const resolve = (id: number): AssetSnap | null => {
    const live = liveAssets.get(id);
    if (live) {
      return {
        filename: live.filename,
        folder: live.folder,
        content_hash: live.content_hash,
      };
    }
    return resultAssets[String(id)] ?? null;
  };

  const referenceState = reference?.state ?? null;
  const referenceUsable =
    !!reference && (reference.usable ?? reference.state !== "missing");
  const folderOptions = chars.filter((c) => c.name !== "未命名");
  const scopeValue = scope === "folder" ? `folder:${scopeFolder ?? ""}` : scope;
  const onScopeChange = (v: string) => {
    if (mode === "cluster") return;
    setExplicitRange(null);
    if (v === "unnamed" || v === "all") void setScope(v);
    else if (v.startsWith("folder:")) void setScope("folder", v.slice(7));
  };
  const range = computeRunRange({
    mode,
    assets,
    selectedIds,
    explicitRange,
    rejected,
    scope,
    scopeFolder,
    referenceState,
    referenceUsable,
  });
  const calibrationInfo = useMemo(() => calibrationRangeSummary(chars), [chars]);
  const busy = loading || assigning || scopeLoading || !!externalTask;
  const runCurrent = () => {
    if (mode === "identify") void runIdentify(range.ids);
    else if (mode === "cluster") void runCluster(range.ids);
    else void runCalibrate();
  };
  const cannotRun = externalTask
    ? `正在${taskLabel(externalTask)}，请等待任务完成或取消后再操作。`
    : scopeLoading
      ? "正在加载处理范围，请稍候。"
      : !status?.available
        ? "AI 服务尚未就绪，请先检查识图服务。"
        : mode !== "calibrate" && !range.runnable
          ? range.blockReason
          : null;
  const hint = cannotRun ?? AI_MODE_META[mode].description;
  const canRun =
    !busy &&
    !!status?.available &&
    (mode === "calibrate" ? true : range.runnable);
  const runLabel = loading
    ? "处理中…"
    : mode === "calibrate"
      ? "开始识别准确度评估"
      : range.runLabel;
  const runSummary =
    mode === "calibrate" ? calibrationInfo.text : range.summary;

  const activeJob = job && !job.finished ? job : null;
  const opTitle =
    activeOp?.kind === "reference"
      ? "正在构建人物参照库"
      : activeOp?.kind === "identify"
        ? "正在识别已有角色"
        : activeOp?.kind === "cluster"
          ? "正在分组未知角色"
          : activeOp?.kind === "calibrate"
            ? "正在评估识别准确度（留一评测）"
            : "AI 正在处理中";
  const opTotal =
    activeOp && activeOp.total > 0
      ? activeOp.total
      : activeJob && activeJob.total > 0
        ? activeJob.total
        : 0;
  const opDone =
    activeOp?.kind === "identify" && activeOp.total > 0
      ? Math.min(
          activeOp.total,
          activeOp.completed + (activeJob ? activeJob.done : 0),
        )
      : activeJob
        ? activeJob.done
        : activeOp?.completed ?? 0;
  const opPct =
    opTotal > 0 ? Math.min(100, Math.round((opDone / opTotal) * 100)) : 0;

  return (
    <div className="flex h-full flex-col overflow-auto">
      {!loading && externalTask && (
        <TaskBlockedBanner
          activeTask={externalTask}
          blocked={cannotRun}
          actionHint="按需识图、分组与校准操作"
          currentView="ai"
        />
      )}
      {/* Status */}
      <div
        className="flex flex-wrap items-center gap-2 border-b border-[var(--border)] bg-[var(--bg-panel)] px-4 py-2"
        title={
          status
            ? `python: ${status.python ?? "未找到"}\nmodels: ${status.models ?? "未找到"}\n模型版本: ${status.model_version ?? "未知"}`
            : undefined
        }
      >
        {status?.available ? (
          <span className="flex items-center gap-1 text-sm text-[var(--success)]">
            <CheckCircle2 size={15} /> AI 组件可用
          </span>
        ) : (
          <span className="flex items-center gap-1 text-sm text-[var(--warning)]">
            <AlertTriangle size={15} />
            AI 不可用：{status?.reason ?? "正在检测…"}。可按设置页说明手动安装运行组件与授权模型。
          </span>
        )}
        {feedback && feedback.total > 0 && (
          <span className="text-xs text-[var(--text-faint)]">
            反馈：接受 {feedback.accepted} · 纠正 {feedback.corrected} · 拒绝{" "}
            {feedback.rejected}
          </span>
        )}
        <button type="button" onClick={() => useUiStore.getState().setView("reference")}
          className="ml-auto text-xs text-[var(--accent)]">检查人物参照 →</button>
      </div>

      {/* Scope */}
      <div className="flex flex-wrap items-center gap-2 border-b border-[var(--border)] bg-[var(--bg-panel)] px-4 py-2 text-xs text-[var(--text-muted)]">
        <span className="font-medium text-[var(--accent)]">1 选择范围</span>
        <span className="text-[11px] text-[var(--text-muted)]">
          可在底部图片池勾选图片（左键选中/取消、右键直接放大）。未勾选时需在下方「2 运行方式」明确点选处理范围，不会自动处理整个范围。
        </span>
        {mode === "cluster" ? (
          <span
            className="inline-flex items-center gap-1 rounded-md border border-[var(--border)] bg-[var(--bg-elevated)] px-2 py-1 text-xs font-medium text-[var(--text)]"
            data-cluster-scope-locked="unnamed"
            title="未知角色分组固定只扫描未命名（未指定人物）的照片，不会扫描已归类人物目录"
          >
            <Lock size={11} className="text-[var(--accent)]" />
            仅限未命名（未指定人物）
          </span>
        ) : (
          <select
            value={scopeValue}
            onChange={(e) => onScopeChange(e.target.value)}
            disabled={busy}
            className="rounded-md border border-[var(--border)] bg-[var(--bg-elevated)] px-2 py-1 text-xs disabled:opacity-50"
            data-ai-scope-select
          >
            <option value="unnamed">未命名（待归类）</option>
            <option value="all">全部图片</option>
            {folderOptions.map((c) => (
              <option key={c.name} value={`folder:${c.name}`}>
                人物：{displayName(c.name)}
              </option>
            ))}
          </select>
        )}
        <span data-selection-summary>
          {scopeLoading
            ? "正在加载范围…"
            : selectedIds.length > 0
              ? `已勾选 ${fmtCount(selectedIds.length)} 张（未命名 ${fmtCount(
                  selectedIds.filter((id) => assets.find((a) => a.id === id)?.folder === "未命名").length,
                )} · 已归类 ${fmtCount(
                  selectedIds.filter((id) => {
                    const folder = assets.find((a) => a.id === id)?.folder;
                    return folder !== undefined && folder !== "未命名";
                  }).length,
                )}）`
              : `范围 ${fmtCount(assets.length)} 张（未命名 ${fmtCount(range.unnamedEffectiveCount)} 可用 · 已归类 ${fmtCount(range.assignedPoolCount)}）`}
        </span>
        <button
          onClick={selectAll}
          disabled={assets.length === 0 || busy}
          className="rounded border border-[var(--border)] px-1.5 py-0.5 hover:bg-[var(--bg-hover)] disabled:opacity-40"
          data-select-all-range
        >
          全选整个范围（共 {fmtCount(assets.length)} 张）
        </button>
        <button
          onClick={clearSelection}
          disabled={selectedIds.length === 0 || busy}
          className="rounded border border-[var(--border)] px-1.5 py-0.5 hover:bg-[var(--bg-hover)] disabled:opacity-40"
        >
          清除勾选（{fmtCount(selectedIds.length)} 张）
        </button>
        {poolTotal > assets.length && (
          <span className="text-[var(--warning)]">
            仅加载前 {fmtCount(assets.length)} 张；可缩小范围，或勾选后分批处理
          </span>
        )}
      </div>

      {/* Mode tabs */}
      <div className="flex flex-wrap items-center gap-2 border-b border-[var(--border)] bg-[var(--bg-panel)] px-4 py-2">
        <span className="text-xs font-medium text-[var(--accent)]">
          2 运行方式
        </span>
        <div className="flex overflow-hidden rounded-md border border-[var(--border)]">
          <Tab
            active={mode === "identify"}
            disabled={busy}
            onClick={() => setMode("identify")}
          >
            <ScanFace size={14} /> {AI_MODE_META.identify.label}
          </Tab>
          <Tab
            active={mode === "cluster"}
            disabled={busy}
            onClick={() => setMode("cluster")}
          >
            <Users size={14} /> {AI_MODE_META.cluster.label}
          </Tab>
          <Tab
            active={mode === "calibrate"}
            disabled={busy}
            onClick={() => setMode("calibrate")}
          >
            <Gauge size={14} /> {AI_MODE_META.calibrate.label}
          </Tab>
        </div>
        <button
          onClick={runCurrent}
          disabled={!canRun}
          data-run-mode={mode}
          className="rounded-md bg-[var(--accent-solid)] px-3 py-1.5 text-sm font-medium text-white hover:bg-[var(--accent-solid-hover)] disabled:opacity-50"
        >
          {runLabel}
        </button>
        {mode !== "calibrate" && (
          <div
            className="basis-full flex flex-wrap items-center gap-1.5"
            data-explicit-range
            role="group"
            aria-label="未勾选时的处理范围"
          >
            <span className="text-[11px] text-[var(--text-faint)]">
              {selectedIds.length > 0
                ? "已勾选图片：按所选处理（取消全部勾选后可明确点选范围）："
                : "未勾选时需明确点选处理范围（不会默认扫描整库）："}
            </span>
            {range.options.length === 0 && (
              <span className="text-[11px] text-[var(--text-faint)]">
                当前范围没有可处理图片
              </span>
            )}
            {range.options.map((opt) => (
              <button
                key={opt.key}
                type="button"
                data-explicit-range-option={opt.key}
                aria-pressed={explicitRange === opt.key}
                disabled={busy || selectedIds.length > 0}
                onClick={() =>
                  setExplicitRange((cur) => (cur === opt.key ? null : opt.key))
                }
                className={`rounded border px-2 py-0.5 text-[11px] disabled:opacity-50 ${
                  explicitRange === opt.key
                    ? "border-[var(--accent)] bg-[var(--accent-soft)] text-[var(--accent)]"
                    : "border-[var(--border)] text-[var(--text-muted)] hover:bg-[var(--bg-hover)]"
                }`}
              >
                {opt.label}
                {opt.detail ? ` · ${opt.detail}` : ""}
              </button>
            ))}
            {mode === "cluster" && range.assignedPoolCount > 0 && (
              <span className="text-[11px] text-[var(--warning)]">
                仅处理未命名；当前池内已归类 {fmtCount(range.assignedPoolCount)} 张不参与
              </span>
            )}
          </div>
        )}
        <div
          className="basis-full rounded border border-[var(--border)] bg-[var(--bg-elevated)]/60 px-2 py-1 text-[11px] leading-5 text-[var(--text)]"
          data-run-summary
        >
          <strong className="text-[var(--accent)]">
            {AI_MODE_META[mode].label}
          </strong>
          {" · "}
          {runSummary}
        </div>
        {mode === "identify" && range.referenceBlocked && (
          <div
            className="basis-full flex flex-wrap items-center gap-2 rounded border border-[var(--warning)]/50 bg-[var(--warning)]/10 px-2 py-1 text-[11px] text-[var(--text)]"
            role="alert"
            data-identify-blocked="reference"
          >
            <AlertTriangle size={12} className="shrink-0 text-[var(--warning)]" />
            <span>{range.blockReason}</span>
            <button
              type="button"
              data-goto-reference
              onClick={() => useUiStore.getState().setView("reference")}
              className="rounded border border-[var(--accent)] px-2 py-0.5 text-[var(--accent)]"
            >
              前往人物参照
            </button>
          </div>
        )}
        {range.referenceNote && (
          <div
            className="basis-full text-[11px] text-[var(--warning)]"
            role="status"
            data-reference-note
          >
            {range.referenceNote}
          </div>
        )}
        <span
          className="basis-full text-[11px] leading-5 text-[var(--text-muted)]"
          role="status"
          data-run-hint
        >
          {hint}
        </span>
        {message && (
          <span className="flex items-center gap-1 text-xs text-[var(--success)]">
            {message}
            <button
              onClick={dismissMessage}
              className="text-[var(--text-faint)] hover:text-[var(--text)]"
            >
              <X size={12} />
            </button>
          </span>
        )}
        {error && (
          <span className="flex items-center gap-1 text-xs text-[var(--danger)]">
            {error}
            <button
              onClick={dismissError}
              className="text-[var(--text-faint)] hover:text-[var(--text)]"
            >
              <X size={12} />
            </button>
          </span>
        )}
      </div>

      {loading && (
        <div
          className="border-b border-[var(--accent)]/40 bg-[var(--accent-soft)]/35 px-4 py-2.5"
          role="status"
          data-testid="ai-tools-progress"
        >
          <div className="flex flex-wrap items-center gap-2">
            <Sparkles
              size={14}
              className="shrink-0 animate-pulse text-[var(--accent)]"
            />
            <span className="text-xs font-semibold text-[var(--text)]">
              {opTitle}
            </span>
            {activeOp?.batchTotal && activeOp.batchTotal > 1 && (
              <span className="rounded bg-[var(--bg-panel)] px-1.5 py-0.5 text-[10px] text-[var(--text-muted)]">
                第 {Math.min(activeOp.batchTotal, (activeOp.batchDone ?? 0) + 1)}{" "}
                / {activeOp.batchTotal} 批
              </span>
            )}
            {activeJob && (
              <button
                type="button"
                onClick={() => void jobCancel(activeJob.id).catch(() => {})}
                className="ml-auto flex items-center gap-1 rounded border border-[var(--warning)]/60 bg-[var(--bg-panel)] px-2 py-0.5 text-[11px] font-medium text-[var(--warning)] hover:bg-[var(--bg-hover)]"
              >
                <Square size={10} />
                停止任务
              </button>
            )}
          </div>
          <div className="mt-2 flex items-center gap-2.5">
            <div className="h-2 flex-1 overflow-hidden rounded-full bg-[var(--bg-panel)]">
              <div
                className="h-full rounded-full bg-[var(--accent-solid)] transition-all duration-300"
                style={{ width: `${opTotal > 0 ? opPct : 18}%` }}
              />
            </div>
            <span className="shrink-0 font-[var(--font-num)] text-xs font-semibold text-[var(--text)]">
              {opTotal > 0
                ? `${fmtCount(opDone)} / ${fmtCount(opTotal)}（${opPct}%）`
                : "计算中…"}
            </span>
          </div>
          <div className="mt-1 text-[11px] text-[var(--text-muted)]">
            {activeJob?.message ?? "正在提取人脸特征并计算，结果就绪后会自动展示，确认前不会移动原图。"}
          </div>
        </div>
      )}

      {/* Body */}
      <div className="min-h-[240px] flex-1 overflow-auto">
        {mode === "identify" && (
          <IdentifyBody
            key={`identify:${epoch}:${resultsToken}`}
            resetKey={`identify:${epoch}:${resultsToken}`}
            chars={chars}
            results={results}
            resolve={resolve}
            assignOne={assignOne}
            rejectOne={rejectOne}
            busy={busy}
          />
        )}
        {mode === "cluster" && (
          <ClusterBody
            key={`cluster:${epoch}:${groupsToken}`}
            resetKey={`cluster:${epoch}:${groupsToken}`}
            groups={groups}
            issues={clusterStats}
            chars={chars}
            resolve={resolve}
            groupChar={groupChar}
            setGroupChar={setGroupChar}
            assignGroup={assignGroup}
            busy={busy}
          />
        )}
        {mode === "calibrate" && <CalibrationPanel calibration={calibration} />}
      </div>

      {/* Scope pool (for selective runs) */}
      {assets.length > 0 && (
        <details className="shrink-0 border-t border-[var(--border)] bg-[var(--bg-panel)] px-4 py-1.5 text-xs">
          <summary className="cursor-pointer select-none text-[var(--text-muted)]">
            当前范围图片池（共 {fmtCount(assets.length)} 张，已加载 {fmtCount(poolWindow.loaded)} 张，点击勾选部分图片）
          </summary>
          <div
            className="my-2 flex flex-wrap items-center gap-2"
            data-pool-loaded={poolWindow.loaded}
            data-pool-total={assets.length}
          >
            <span>
              已加载 {fmtCount(poolWindow.loaded)} / 共 {fmtCount(assets.length)} 张 · 已勾选{" "}
              {fmtCount(selectedIds.length)} 张
            </span>
            <button
              type="button"
              disabled={busy || loadedAssets.length === 0}
              onClick={() => selectMany(loadedAssets.map((a) => a.id))}
              className="rounded border border-[var(--border)] px-1.5 py-0.5 hover:bg-[var(--bg-hover)] disabled:opacity-40"
              data-pool-select-loaded
            >
              全选已加载（{fmtCount(loadedAssets.length)} 张）
            </button>
            <button
              type="button"
              disabled={busy || assets.length === 0}
              onClick={selectAll}
              className="rounded border border-[var(--border)] px-1.5 py-0.5 hover:bg-[var(--bg-hover)] disabled:opacity-40"
            >
              全选整个范围（共 {fmtCount(assets.length)} 张）
            </button>
          </div>
          <div className="flex max-h-[28vh] flex-wrap gap-2 overflow-auto pb-1">
            {loadedAssets.map((a) => {
              const on = selectedIds.includes(a.id);
              return (
                <button
                  key={a.id}
                  type="button"
                  data-pool-tile={a.id}
                  data-pool-checked={on ? "true" : "false"}
                  onClick={() => toggleSelect(a.id)}
                  onContextMenu={(e) => {
                    e.preventDefault();
                    e.stopPropagation();
                    const idx = poolImages.findIndex((img) => img.id === a.id);
                    if (idx >= 0) setPoolViewerId(a.id);
                  }}
                  disabled={busy}
                  title={`${a.filename} · ${displayName(a.folder)} · 左键选中/取消 · 右键直接放大`}
                  aria-pressed={on}
                  className="group flex w-32 shrink-0 flex-col items-start gap-1 rounded-md text-left disabled:opacity-50"
                >
                  <span
                    className={`relative flex h-32 w-32 shrink-0 items-center justify-center overflow-hidden rounded-md border-2 bg-[var(--bg-hover)] ${
                      on
                        ? "border-[var(--accent)] bg-[var(--accent-soft)]/30"
                        : "border-transparent"
                    }`}
                  >
                    {a.content_hash ? (
                      <SafeImg
                        src={thumbUrl(a.content_hash, 320)}
                        alt={a.filename}
                        loading="lazy"
                        className="h-full w-full object-contain"
                      />
                    ) : (
                      <span className="flex h-full w-full items-center justify-center text-[var(--text-faint)]">
                        <Users size={16} />
                      </span>
                    )}
                  </span>
                  <span
                    data-pool-check-state={on ? "checked" : "unchecked"}
                    className={`inline-flex items-center gap-1 text-[11px] ${
                      on ? "text-[var(--accent)]" : "text-[var(--text-faint)]"
                    }`}
                  >
                    <span
                      aria-hidden="true"
                      className={`flex h-3.5 w-3.5 items-center justify-center rounded border text-white ${
                        on
                          ? "border-[var(--accent-solid)] bg-[var(--accent-solid)]"
                          : "border-[var(--border-strong)] bg-[var(--bg-panel)]"
                      }`}
                    >
                      {on && <Check size={10} />}
                    </span>
                    {on ? "已勾选" : "未勾选"}
                  </span>
                </button>
              );
            })}
            {assets.length > REVIEW_PAGE_SIZE && (
              <IncrementalFooter
                loaded={poolWindow.loaded}
                total={assets.length}
                hasMore={poolWindow.hasMore}
                sentinelRef={poolWindow.sentinelRef}
                onLoadMore={poolWindow.loadMore}
              />
            )}
          </div>
          {poolViewerId !== null && poolViewerIndex >= 0 && poolImages.length > 0 && (
            <GroupViewer
              items={poolImages}
              start={poolViewerIndex}
              onClose={() => setPoolViewerId(null)}
              onIndexChange={(_index, image) => {
                const assetIndex = assets.findIndex((a) => a.id === image.id);
                if (assetIndex >= 0) poolWindow.ensureIndex(assetIndex);
              }}
              review={{
                label: `图片池 · 已勾选 ${selectedIds.length} / 共 ${assets.length} 张`,
                checked: (id) => selectedIds.includes(id),
                toggle: (id) => {
                  if (!busy) toggleSelect(id);
                },
              }}
            />
          )}
        </details>
      )}
    </div>
  );
}

function groupImages(
  ids: number[],
  resolve: (id: number) => AssetSnap | null,
): GroupImage[] {
  return ids.flatMap((id) => {
    const asset = resolve(id);
    return asset?.content_hash
      ? [
          {
            id,
            hash: asset.content_hash,
            title: asset.filename,
            folder: asset.folder,
          },
        ]
      : [];
  });
}
function GroupThumb({
  id,
  asset,
  size,
  checked,
  onToggle,
  onOpen,
}: {
  id: number;
  asset: AssetSnap | null;
  size: number;
  checked?: boolean;
  onToggle?: (id: number) => void;
  onOpen: (id: number) => void;
}) {
  const hash = asset?.content_hash ?? null;
  const label = asset?.filename ?? `#${id}`;
  return (
    <button
      type="button"
      disabled={!hash && !onToggle}
      aria-label={onToggle ? `选择 ${label}` : `查看 ${label}`}
      aria-pressed={onToggle ? !!checked : undefined}
      title={
        onToggle
          ? `${label} · 左键选中/取消 · 右键直接放大查看`
          : `${label} · 右键直接放大查看`
      }
      data-ai-thumb={id}
      onClick={() => {
        if (onToggle) onToggle(id);
        else if (hash) onOpen(id);
      }}
      onContextMenu={(event) => {
        event.preventDefault();
        event.stopPropagation();
        if (hash) onOpen(id);
      }}
      className="group flex shrink-0 flex-col items-start gap-1 rounded-lg text-left focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-[var(--accent)]"
    >
      <span
        className={`relative flex items-center justify-center overflow-hidden rounded-lg border-2 bg-[var(--bg-hover)] text-[var(--text-faint)] ${
          checked
            ? "border-[var(--accent)] bg-[var(--accent-soft)]/25"
            : "border-[var(--border)]"
        }`}
        style={{ width: size, height: size }}
      >
        {hash ? (
          <SafeImg
            src={thumbUrl(hash, 320)}
            alt={label}
            loading="lazy"
            className="h-full w-full object-contain"
          />
        ) : (
          <Users size={24} />
        )}
      </span>
      {onToggle && (
        <span
          data-ai-thumb-check={checked ? "true" : "false"}
          className={`inline-flex items-center gap-1 text-[11px] ${
            checked ? "text-[var(--accent)]" : "text-[var(--text-faint)]"
          }`}
        >
          <span
            aria-hidden="true"
            className={`flex h-4 w-4 items-center justify-center rounded border ${
              checked
                ? "border-[var(--accent-solid)] bg-[var(--accent-solid)] text-white"
                : "border-[var(--border)] bg-[var(--bg-panel)] text-transparent"
            }`}
          >
            <Check size={11} />
          </span>
          {checked ? "已勾选" : "未勾选"}
        </span>
      )}
    </button>
  );
}
function IdentifyBody({
  resetKey,
  chars,
  results,
  resolve,
  assignOne,
  rejectOne,
  busy,
}: {
  resetKey: string;
  chars: CharDto[];
  results: AiIdentifyResult[];
  resolve: (id: number) => AssetSnap | null;
  assignOne: AiStoreAssign;
  rejectOne: AiStoreReject;
  busy: boolean;
}) {
  const [viewer, setViewer] = useState<number | null>(null);
  const [rawCheckedIds, setCheckedIds] = useState<number[]>([]);
  const [pendingTrash, setPendingTrash] = useState<TrashConfirmItem | null>(null);
  const [trashing, setTrashing] = useState(false);
  const error = useAiStore((s) => s.error);
  const incremental = useIncrementalWindow(
    results.length,
    resetKey,
    REVIEW_PAGE_SIZE,
  );
  const loadedResults = results.slice(0, incremental.loaded);
  const images = groupImages(
    results.map((r) => r.id),
    resolve,
  );
  const resultIdSet = new Set(results.map((r) => r.id));
  const checkedIds = rawCheckedIds.filter((id) => resultIdSet.has(id));
  const toggleChecked = (id: number) => {
    setCheckedIds((cur) => {
      const valid = cur.filter((x) => resultIdSet.has(x));
      return valid.includes(id)
        ? valid.filter((x) => x !== id)
        : [...valid, id];
    });
  };
  const openViewer = (id: number) => {
    const start = images.findIndex((item) => item.id === id);
    if (start >= 0) setViewer(start);
  };
  const revealOne = (id: number) => {
    const hash = resolve(id)?.content_hash;
    if (!hash) return;
    void revealAsset(id, hash).catch(() =>
      useUiStore.getState().setNotice("定位原图失败"),
    );
  };
  const handleConfirmTrash = async () => {
    if (!pendingTrash || trashing) return;
    setTrashing(true);
    try {
      await trashAssets([pendingTrash.id]);
      setPendingTrash(null);
      setCheckedIds((cur) => cur.filter((x) => x !== pendingTrash.id));
      useUiStore.getState().setNotice("已将 1 张图片移入回收站");
      void useAiStore.getState().load();
    } catch (err) {
      useUiStore.getState().setNotice(`移入回收站失败：${String(err)}`);
    } finally {
      setTrashing(false);
    }
  };
  const choose = async (r: AiIdentifyResult, name: string) => {

    const top = r.candidates?.[0];
    if (
      await requestConfirm({
        title: "确认指派人物",
        message: `将原图「${resolve(r.id)?.filename ?? r.id}」移动到人物「${name}」？`,
        confirmLabel: "确认移动",
      })
    )
      void assignOne(r.id, name, top?.char ?? null, top?.score ?? null);
  };
  if (results.length === 0)
    return (
      <Hint text="3 核对结果 · 运行「识别已有角色」后，每张图展示达到 45% 核对门槛的候选人物（低于门槛的极低分结果默认折叠不误导）。左键点图选中/取消，右键直接放大查看。" />
    );
  const summary = summarizeIdentifyResults(results);
  const floorPct = Math.round(IDENTIFY_REVIEW_MIN_SCORE * 100);
  return (
    <>
      <div className="flex flex-col gap-2 p-4">
        <p className="text-[11px] leading-4 text-[var(--text-muted)]">
          <span className="font-medium text-[var(--accent)]">3 核对结果</span> ·
          左键点图选中/取消 · 右键直接放大查看 · 方向键翻图 · 空格勾选。
          {"点击候选确认指派，或点 × 拒绝。"}
        </p>
        <div
          className="flex flex-wrap items-center gap-x-3 gap-y-1 rounded-lg border border-[var(--border)] bg-[var(--bg-panel)] px-3 py-2 text-[11px]"
          data-identify-summary
        >
          <span className="font-medium text-[var(--text)]">本次识图概览</span>
          <span className="text-[var(--text-muted)]">
            共 {fmtCount(summary.total)} 张
          </span>
          <span className="text-[var(--text-muted)]">
            可参考候选 {fmtCount(summary.actionable)} 张
          </span>
          {summary.lowScore > 0 && (
            <span
              className="text-[var(--warning)]"
              data-identify-low-score-count
            >
              相似度过低（&lt;{floorPct}%）{fmtCount(summary.lowScore)} 张
            </span>
          )}
          <span className="text-[var(--text-muted)]">
            无候选 {fmtCount(summary.zeroCandidates)} 张
          </span>
          <span
            className={
              summary.noFace > 0
                ? "text-[var(--warning)]"
                : "text-[var(--text-muted)]"
            }
            data-identify-no-face-count
          >
            未检测到人脸 {fmtCount(summary.noFace)} 张
          </span>
          <span
            className={
              summary.error > 0
                ? "font-medium text-[var(--danger)]"
                : "text-[var(--text-muted)]"
            }
            data-identify-decode-failed-count
          >
            读取/解码失败 {fmtCount(summary.error)} 张
          </span>
        </div>
        <div
          className="flex flex-wrap items-center gap-3 text-sm"
          data-results-loaded={incremental.loaded}
          data-results-total={results.length}
        >
          <strong>
            范围共 {fmtCount(results.length)} 张 · 已加载 {fmtCount(incremental.loaded)} 张 · 已勾选{" "}
            {fmtCount(checkedIds.length)} 张
          </strong>
          {checkedIds.length > 0 && (
            <span className="text-xs text-[var(--accent)]">
              已勾选 {fmtCount(checkedIds.length)} / {fmtCount(results.length)} 张（仅所选会参与指派/拒绝）
            </span>
          )}
          <button className="rounded border border-[var(--border)] px-2 py-1"
            disabled={!images.length} onClick={() => setViewer(0)}>逐张看大图</button>
          <span className="text-[11px] text-[var(--text-faint)]">
            大图可跨已加载边界连续切图，Esc 返回原位
          </span>
        </div>
        {loadedResults.map((r) => {
          const a = resolve(r.id);
          const candidates = r.candidates ?? [];
          const { usable, low, highConfidence } = splitIdentifyCandidates(candidates);
          const top = candidates[0] ?? null;
          const outcome = identifyOutcome(r);
          const checked = checkedIds.includes(r.id);
          return (
            <div
              key={r.id}
              data-identify-result={r.id}
              data-identify-outcome={outcome}
              onContextMenu={(e) => {
                e.preventDefault();
                e.stopPropagation();
                openViewer(r.id);
              }}
              className={`flex flex-wrap items-center gap-3 rounded-lg border p-2 ${
                checked
                  ? "border-[var(--accent)] bg-[var(--accent-soft)]/20"
                  : "border-[var(--border)] bg-[var(--bg-panel)]"
              }`}
            >
              <GroupThumb
                id={r.id}
                asset={a}
                size={240}
                checked={checked}
                onToggle={toggleChecked}
                onOpen={openViewer}
              />
              <div className="w-36 min-w-0">
                <div
                  className="truncate text-sm"
                  title={a?.filename ?? `#${r.id}`}
                >
                  {a?.filename ?? `#${r.id}`}
                </div>
                <div
                  className="truncate text-xs text-[var(--text-faint)]"
                  title={displayName(a?.folder)}
                >
                  {displayName(a?.folder)}
                </div>
                {(
                <div className="mt-2 flex flex-wrap gap-1">
                  <button
                    type="button"
                    disabled={!a?.content_hash}
                    onClick={() => revealOne(r.id)}
                    className="inline-flex items-center gap-1 rounded border border-[var(--border)] px-1.5 py-0.5 text-[11px] text-[var(--text-muted)] hover:bg-[var(--bg-hover)] disabled:opacity-40"
                    title="在资源管理器中显示"
                  >
                    <FolderOpen size={11} />
                    定位
                  </button>
                  <button
                    type="button"
                    disabled={busy}
                    onClick={() =>
                      setPendingTrash({
                        id: r.id,
                        filename: a?.filename ?? `#${r.id}`,
                        content_hash: a?.content_hash ?? null,
                      })
                    }
                    className="inline-flex items-center gap-1 rounded border border-[var(--border)] px-1.5 py-0.5 text-[11px] text-[var(--text-muted)] hover:border-[var(--danger)] hover:text-[var(--danger)] disabled:opacity-40"
                    title="移入回收站（安全确认）"
                  >
                    <Trash2 size={11} />
                    回收
                  </button>
                </div>
                )}
              </div>
              {outcome === "error" ? (
                <span
                  className="flex min-w-0 flex-1 items-start gap-1.5 text-xs text-[var(--danger)]"
                  data-identify-error
                >
                  <AlertTriangle size={14} className="mt-0.5 shrink-0" />
                  <span className="min-w-0">
                    <span className="font-medium">读取/解码失败：</span>
                    <span className="break-words">{identifyErrorText(r)}</span>
                    <span className="block text-[11px] text-[var(--text-muted)]">
                      未完成识图，不等同于无人脸；可重新识图或检查文件。
                    </span>
                  </span>
                </span>
              ) : outcome === "no_face" ? (
                <span
                  className="text-xs text-[var(--text-faint)]"
                  data-identify-no-face
                >
                  未检测到人脸
                </span>
              ) : (
                <>
                  {usable.length > 0 ? (
                    <div className="flex min-w-0 flex-1 flex-wrap items-center gap-1">
                      {usable.map((c, ci) => (
                        <button
                          key={c.char}
                          disabled={busy}
                          onClick={() => choose(r, c.char)}

                          className={`inline-flex items-center gap-2 max-w-full rounded-full border px-2.5 py-1 text-xs ${
                            "hover:border-[var(--accent)] hover:text-[var(--accent)] disabled:opacity-50"
                          } ${
                            ci === 0 && highConfidence
                              ? "border-[var(--accent)] text-[var(--accent)]"
                              : ci === 0
                                ? "border-[var(--warning)]/60 text-[var(--text)]"
                                : "border-[var(--border)]"
                          }`}
                          title={
                            `指派到 ${displayName(c.char)}`
                          }
                        >
                          <CharacterAvatar name={c.char} hash={chars.find((person) => person.name === c.char)?.cover_hash} />
                          <span className="min-w-0 truncate">{displayName(c.char)}</span>
                          <span className="text-[var(--text-faint)]">
                            {(c.score * 100).toFixed(1)}%
                          </span>
                          {ci === 0 && !highConfidence && (
                            <span className="text-[10px] text-[var(--warning)]">需核对</span>
                          )}
                        </button>
                      ))}
                    </div>
                  ) : low.length > 0 && top ? (
                    <div
                      className="min-w-0 flex-1 text-xs text-[var(--text-muted)]"
                      data-identify-low-score
                    >
                      <p className="text-[var(--warning)]">
                        最高相似度 {(top.score * 100).toFixed(1)}%（低于 {floorPct}% 门槛，不推荐归类；可能是新人物，建议用「未知角色分组」整理）
                      </p>
                      <details className="mt-1">
                        <summary className="cursor-pointer text-[11px] text-[var(--text-faint)]">
                          查看低分参考（不推荐）
                        </summary>
                        <div className="mt-1 flex flex-wrap gap-1">
                          {low.map((c) => (
                            <button
                              key={c.char}
                              type="button"
                              disabled={busy}
                              onClick={() => choose(r, c.char)}
                              className={`inline-flex items-center gap-1.5 rounded-full border border-[var(--border)] px-2 py-0.5 text-[11px] text-[var(--text-muted)] ${
                                "hover:border-[var(--border-strong)] disabled:opacity-50"
                              }`}
                            >
                              <CharacterAvatar name={c.char} hash={chars.find((person) => person.name === c.char)?.cover_hash} />
                              <span className="truncate">{displayName(c.char)}</span>
                              <span>{(c.score * 100).toFixed(1)}%</span>
                            </button>
                          ))}
                        </div>
                      </details>
                    </div>
                  ) : (
                    <span
                      className="min-w-0 flex-1 text-xs text-[var(--text-muted)]"
                      data-identify-no-candidates
                    >
                      识别完成但未返回候选人物（并非已拒绝）；可重新识图或人工核对。
                    </span>
                  )}
                  {usable.length > 0 && (
                    <button
                      disabled={busy}
                      onClick={() =>
                        void rejectOne(
                          r.id,
                          top?.char ?? null,
                          top?.score ?? null,
                        )
                      }
                      title="拒绝建议"
                      className="ml-auto flex h-7 w-7 shrink-0 items-center justify-center rounded-md text-[var(--text-faint)] hover:bg-[var(--bg-hover)] hover:text-[var(--danger)] disabled:opacity-50"
                    >
                      <X size={15} />
                    </button>
                  )}
                </>
              )}
            </div>
          );
        })}
        {results.length > REVIEW_PAGE_SIZE && (
          <IncrementalFooter
            loaded={incremental.loaded}
            total={results.length}
            hasMore={incremental.hasMore}
            sentinelRef={incremental.sentinelRef}
            onLoadMore={incremental.loadMore}
          />
        )}
      </div>
      {viewer !== null && images.length > 0 && (
        <GroupViewer
          items={images}
          start={viewer}
          onClose={() => setViewer(null)}
          onIndexChange={(_index, image) => {
            const resultIndex = results.findIndex((r) => r.id === image.id);
            if (resultIndex >= 0) incremental.ensureIndex(resultIndex);
          }}
          review={{
            label: `识图结果 · 已勾选 ${checkedIds.length} / ${results.length} 张`,
            checked: (id) => checkedIds.includes(id),
            toggle: toggleChecked,
          }}
          actions={(id) => {
            const r = results.find((item) => item.id === id);
            if (!r) return null;
            const { usable, low } = splitIdentifyCandidates(r.candidates);
            const top = r.candidates?.[0];
            const a = resolve(id);
            const isChecked = checkedIds.includes(id);

            return (
              <>
                <span>识图结果 · 已勾选 {checkedIds.length} / {results.length} 张</span>
                <button
                  type="button"
                  aria-pressed={isChecked}
                  className="rounded border border-white/60 px-2.5 py-1 aria-pressed:bg-emerald-800"
                  onClick={() => toggleChecked(id)}
                >
                  {isChecked ? "✓ 已勾选" : "勾选此图"} · 空格
                </button>
                {usable.map((c) => (
                  <button
                    key={c.char}
                    disabled={busy}
                    onClick={() => choose(r, c.char)}
                    title={`指派到 ${displayName(c.char)}`}
                    className="flex items-center gap-2 rounded-full border border-white/40 px-3 py-1 hover:bg-white/15 disabled:opacity-50"
                  >
                    <CharacterAvatar name={c.char} hash={chars.find((p) => p.name === c.char)?.cover_hash} />
                    <span className="max-w-[16vw] truncate">{displayName(c.char)}</span>
                    {(c.score * 100).toFixed(1)}%
                  </button>
                ))}
                {usable.length > 0 && top ? (
                  <button disabled={busy} onClick={() => void rejectOne(id, top.char, top.score)}>拒绝建议</button>
                ) : low.length > 0 && top ? (
                  <span>
                    最高相似度 {(top.score * 100).toFixed(1)}%（低于 {floorPct}% 门槛，不推荐归类）
                  </span>
                ) : (
                  <span>{identifyOutcome(r) === "error" ? identifyErrorText(r) : "没有可用候选"}</span>
                )}
                <button type="button" onClick={() => revealOne(id)}>定位文件</button>
                <button
                  type="button"
                  disabled={busy}
                  onClick={() =>
                    setPendingTrash({
                      id,
                      filename: a?.filename ?? `#${id}`,
                      content_hash: a?.content_hash ?? null,
                    })
                  }
                >
                  移入回收站
                </button>
                {error && <span role="alert" className="break-all text-red-200">{error}</span>}
              </>
            );
          }}
        />
      )}
      {pendingTrash && (
        <TrashConfirmDialog
          items={[pendingTrash]}
          scope="single"
          busy={trashing}
          onCancel={() => {
            if (!trashing) setPendingTrash(null);
          }}
          onConfirm={() => void handleConfirmTrash()}
        />
      )}
    </>
  );
}

type AiStoreAssign = (
  assetId: number,
  char: string,
  suggested: string | null,
  score: number | null,
) => Promise<void>;
type AiStoreReject = (
  assetId: number,
  suggested: string | null,
  score: number | null,
) => Promise<void>;

function clusterKey(g: AiClusterGroup): string {
  return [...g.items].sort((a, b) => a - b).join("-");
}

function ClusterIssuesOverview({
  issues,
  groupCount,
  groupedCount,
}: {
  issues: ClusterIssueSummary;
  groupCount: number;
  groupedCount: number;
}) {
  return (
    <div
      className="mx-4 mt-3 rounded-lg border border-[var(--border)] bg-[var(--bg-panel)] px-3 py-2 text-[11px]"
      data-cluster-overview
    >
      <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
        <span className="font-medium text-[var(--text)]">本次分组概览</span>
        <span className="text-[var(--text-muted)]">
          {fmtCount(groupCount)} 组 · {fmtCount(groupedCount)} 张入组
        </span>
        {issues.reported && (
          <>
            <span
              className={
                issues.decodeFailed.length > 0
                  ? "font-medium text-[var(--danger)]"
                  : "text-[var(--text-muted)]"
              }
              data-cluster-decode-failed
            >
              读取/解码失败 {fmtCount(issues.decodeFailed.length)} 张（未参与分组，非无人脸）
            </span>
            <span
              className={
                issues.noFace.length > 0
                  ? "text-[var(--warning)]"
                  : "text-[var(--text-muted)]"
              }
              data-cluster-no-face
            >
              未检测到人脸 {fmtCount(issues.noFace.length)} 张（未参与分组）
            </span>
            {issues.doubtful.length > 0 && (
              <span className="text-[var(--text-muted)]" data-cluster-doubtful>
                存疑未入组 {fmtCount(issues.doubtful.length)} 张
              </span>
            )}
          </>
        )}
      </div>
      {issues.reported && issues.decodeFailed.length > 0 && (
        <div
          className="mt-1 break-words text-[11px] leading-4 text-[var(--danger)]"
          data-cluster-decode-details
        >
          {issues.decodeFailed.slice(0, 3).map(decodeFailureText).join("；")}
          {issues.decodeFailed.length > 3 ? " …" : ""}
        </div>
      )}
    </div>
  );
}

function ClusterBody({
  resetKey,
  groups,
  issues,
  chars,
  resolve,
  groupChar,
  setGroupChar,
  assignGroup,
  busy,
}: {
  resetKey: string;
  groups: AiClusterGroup[];
  issues: ClusterIssueSummary;
  chars: CharDto[];
  resolve: (id: number) => AssetSnap | null;
  groupChar: Record<string, string>;
  setGroupChar: (v: Record<string, string>) => void;
  assignGroup: (items: number[], char: string) => Promise<void>;
  busy: boolean;
}) {
  const [viewer, setViewer] = useState<{
    groupKey: string;
    groupIndex: number;
    items: GroupImage[];
    start: number;
  } | null>(null);
  const [groupChecked, setGroupChecked] = useState<Record<string, number[]>>({});
  const [pendingTrash, setPendingTrash] = useState<TrashConfirmItem | null>(null);
  const [trashing, setTrashing] = useState(false);
  const incremental = useIncrementalWindow(
    groups.length,
    resetKey,
    CLUSTER_GROUP_PAGE_SIZE,
  );
  const loadedGroups = groups.slice(0, incremental.loaded);

  const selectedForGroup = (key: string, items: number[]): number[] => {
    const saved = groupChecked[key];
    if (!saved) return items;
    const set = new Set(items);
    return saved.filter((id) => set.has(id));
  };

  const toggleGroupItem = (key: string, items: number[], id: number) => {

    setGroupChecked((cur) => {
      const base = cur[key]
        ? cur[key].filter((x) => items.includes(x))
        : [...items];
      const next = base.includes(id)
        ? base.filter((x) => x !== id)
        : [...base, id];
      return { ...cur, [key]: next };
    });
  };

  const revealOne = (id: number) => {
    const hash = resolve(id)?.content_hash;
    if (!hash) return;
    void revealAsset(id, hash).catch(() =>
      useUiStore.getState().setNotice("定位原图失败"),
    );
  };

  const handleConfirmTrash = async () => {
    if (!pendingTrash || trashing) return;
    setTrashing(true);
    try {
      await trashAssets([pendingTrash.id]);
      setPendingTrash(null);
      useUiStore.getState().setNotice("已将 1 张图片移入回收站");
      void useAiStore.getState().load();
    } catch (err) {
      useUiStore.getState().setNotice(`移入回收站失败：${String(err)}`);
    } finally {
      setTrashing(false);
    }
  };

  if (groups.length === 0 && !issues.reported)
    return (
      <Hint
        text={
          "3 核对结果 · 未知角色分组仅扫描未命名照片并把相似面孔分为同组。左键点图选中/取消，右键直接放大查看，选定人物后确认移动。"
        }
      />
    );
  const groupedCount = groups.reduce((n, g) => n + g.items.length, 0);
  const viewerGroup = viewer
    ? groups.find((g) => clusterKey(g) === viewer.groupKey) ?? null
    : null;
  return (
    <>
      <p
        className="px-4 pt-4 text-[11px] leading-4 text-[var(--text-muted)]"

      >
        <span className="font-medium text-[var(--accent)]">3 核对结果</span> ·
        左键点图选中/取消 · 右键直接放大查看 · 方向键翻图 · 空格勾选。
        {"检查后选择人物并确认移动。"}
      </p>
      <ClusterIssuesOverview
        issues={issues}
        groupCount={groups.length}
        groupedCount={groupedCount}
      />
      {groups.length === 0 ? (
        <div
          className="px-4 pb-4 pt-3 text-xs text-[var(--text-muted)]"
          data-cluster-empty
        >
          本次未形成相似人物组。读取/解码失败和未检测到人脸的图片未参与分组，可在识图结果中分别查看。
        </div>
      ) : (
        <div
          className="flex flex-col gap-4 p-4"
          data-cluster-loaded={incremental.loaded}
          data-cluster-total={groups.length}
        >
          {loadedGroups.map((g, gi) => {
            const key = clusterKey(g);
            const checked = selectedForGroup(key, g.items);
            const openViewer = (id: number) => {
              const items = groupImages(g.items, resolve);
              const start = items.findIndex((item) => item.id === id);
              if (start >= 0) {
                setViewer({ groupKey: key, groupIndex: gi, items, start });
              }
            };
            return (
              <section
                key={key}
                data-cluster-group={gi + 1}
                className="rounded-xl border border-[var(--border)] bg-[var(--bg-panel)] p-3"
              >
                <div className="mb-2 flex flex-wrap items-center gap-2">
                  <span className="text-sm font-medium">组 {gi + 1}</span>
                  <span className="text-xs text-[var(--text-faint)]">
                    未命名待处理 {fmtCount(g.size)} 张 · 已选 {fmtCount(checked.length)} 张
                  </span>
                  <button
                    type="button"
                    disabled={busy || checked.length === g.items.length}
                    onClick={() =>
                      setGroupChecked((cur) => ({ ...cur, [key]: [...g.items] }))
                    }
                    className="rounded border border-[var(--border)] px-2 py-0.5 text-[11px] text-[var(--text-muted)] hover:bg-[var(--bg-hover)] disabled:opacity-40"
                  >
                    全选本组
                  </button>
                  <button
                    type="button"
                    disabled={busy || checked.length === 0}
                    onClick={() =>
                      setGroupChecked((cur) => ({ ...cur, [key]: [] }))
                    }
                    className="rounded border border-[var(--border)] px-2 py-0.5 text-[11px] text-[var(--text-muted)] hover:bg-[var(--bg-hover)] disabled:opacity-40"
                  >
                    取消勾选
                  </button>
                  <div className="ml-auto flex flex-wrap items-center gap-1">
                    {(
                      <>
                        <CharacterPicker value={groupChar[key]} disabled={busy} allowCreate={false}
                          chars={chars.filter((c) => c.name !== "未命名")} placeholder="选择人物…"
                          onChange={(name) => setGroupChar({ ...groupChar, [key]: name })} />
                        <button
                          disabled={busy || !groupChar[key] || checked.length === 0}
                          onClick={() => {
                            void requestConfirm({
                              title: "确认指派所选图片",
                              message: `此操作将移动已勾选的 ${checked.length} 张原图到人物「${groupChar[key]}」，是否继续？`,
                              confirmLabel: "确认移动",
                            }).then((ok) => {
                              if (ok) void assignGroup(checked, groupChar[key]);
                            });
                          }}
                          className="rounded-md bg-[var(--accent-solid)] px-2.5 py-1 text-xs font-medium text-white disabled:opacity-50"
                        >
                          指派所选（{fmtCount(checked.length)} 张）
                        </button>
                      </>
                    )}
                  </div>
                </div>
                <div className="flex flex-wrap gap-3">
                  {g.items.map((id) => {
                    const a = resolve(id);
                    const on = checked.includes(id);
                    return (
                      <div key={id} className="flex w-[208px] flex-col gap-1">
                        <GroupThumb
                          id={id}
                          asset={a}
                          size={208}
                          checked={on}
                          onToggle={(tid) => toggleGroupItem(key, g.items, tid)}
                          onOpen={openViewer}
                        />
                        <div className="flex items-center justify-between gap-1 text-[11px] text-[var(--text-muted)]">
                          <span className="min-w-0 truncate" title={a?.filename ?? `#${id}`}>
                            {a?.filename ?? `#${id}`}
                          </span>
                          {(
                          <div className="flex shrink-0 items-center gap-1">
                            <button
                              type="button"
                              disabled={!a?.content_hash}
                              onClick={() => revealOne(id)}
                              title="在资源管理器中显示"
                              className="rounded border border-[var(--border)] px-1 py-0.5 hover:bg-[var(--bg-hover)] disabled:opacity-40"
                            >
                              <FolderOpen size={11} />
                            </button>
                            <button
                              type="button"
                              disabled={busy}
                              onClick={() =>
                                setPendingTrash({
                                  id,
                                  filename: a?.filename ?? `#${id}`,
                                  content_hash: a?.content_hash ?? null,
                                })
                              }
                              title="移入回收站（安全确认）"
                              className="rounded border border-[var(--border)] px-1 py-0.5 hover:border-[var(--danger)] hover:text-[var(--danger)] disabled:opacity-40"
                            >
                              <Trash2 size={11} />
                            </button>
                          </div>
                          )}
                        </div>
                      </div>
                    );
                  })}
                </div>
              </section>
            );
          })}
          {groups.length > CLUSTER_GROUP_PAGE_SIZE && (
            <IncrementalFooter
              loaded={incremental.loaded}
              total={groups.length}
              hasMore={incremental.hasMore}
              sentinelRef={incremental.sentinelRef}
              onLoadMore={incremental.loadMore}
              unit="组"
            />
          )}
        </div>
      )}
      {viewer && (
        <GroupViewer
          items={viewer.items}
          start={viewer.start}
          onClose={() => setViewer(null)}
          review={
            viewerGroup
              ? {
                  label: `组 ${viewer.groupIndex + 1} · 已选 ${selectedForGroup(viewer.groupKey, viewerGroup.items).length} / ${viewerGroup.items.length} 张`,
                  checked: (id) =>
                    selectedForGroup(viewer.groupKey, viewerGroup.items).includes(id),
                  toggle: (id) =>
                    toggleGroupItem(viewer.groupKey, viewerGroup.items, id),
                }
              : undefined
          }
          extraActions={(id) => {

            const a = resolve(id);
            return (
              <>
                <button type="button" onClick={() => revealOne(id)}>
                  定位文件
                </button>
                <button
                  type="button"
                  disabled={busy}
                  onClick={() =>
                    setPendingTrash({
                      id,
                      filename: a?.filename ?? `#${id}`,
                      content_hash: a?.content_hash ?? null,
                    })
                  }
                >
                  移入回收站
                </button>
              </>
            );
          }}
        />
      )}
      {pendingTrash && (
        <TrashConfirmDialog
          items={[pendingTrash]}
          scope="single"
          busy={trashing}
          onCancel={() => {
            if (!trashing) setPendingTrash(null);
          }}
          onConfirm={() => void handleConfirmTrash()}
        />
      )}
    </>
  );
}

function Tab({
  active,
  disabled = false,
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
      type="button"
      disabled={disabled}
      onClick={onClick}
      className={`flex items-center gap-1 px-3 py-1.5 text-sm disabled:cursor-not-allowed disabled:opacity-50 ${active ? "bg-[var(--accent-solid)] text-white" : "text-[var(--text-muted)] hover:bg-[var(--bg-hover)]"}`}
    >
      {children}
    </button>
  );
}

function Hint({ text }: { text: string }) {
  return (
    <div className="flex h-full flex-col items-center justify-center gap-3 p-6 text-center">
      <div className="flex h-14 w-14 items-center justify-center rounded-xl bg-[var(--accent-soft)] text-[var(--accent)]">
        <Sparkles size={26} />
      </div>
      <p className="max-w-md text-sm text-[var(--text-muted)]">{text}</p>
    </div>
  );
}
