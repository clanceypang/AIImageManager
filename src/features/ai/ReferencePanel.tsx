import { useEffect, useState } from "react";
import {
  AlertTriangle,
  BookUser,
  CheckCircle2,
  Clock,
  Cpu,
  Database,
  RefreshCw,
  Users,
  XCircle,
} from "lucide-react";
import {
  aiReferenceStatus,
  aiStatus,
  jobCancel,
  type AiStatus,
  type RefDecodeFailure,
  type ReferenceStatus,
} from "@/lib/ipc";
import { fmtCount, formatSize } from "@/lib/format";
import { useUiStore } from "@/stores/ui";
import { useTaskGate, taskLabel } from "@/lib/taskGate";
import { useAiStore } from "./aiStore";
import { ReferencePeople } from "./ReferencePeople";
import {
  decodeCodeLabel,
  formatReferenceFormat,
  formatRelativeTime,
} from "./referenceMeta";

export interface ReferenceBuildOutcome {
  ok: boolean;
  cancelled?: boolean;
  message: string;
  warning?: string | null;
  decodeFailedCount: number;
  decodeFailedExamples: RefDecodeFailure[];
}

function DecodeFailureDetails({
  count,
  examples,
  label,
}: {
  count: number;
  examples: RefDecodeFailure[];
  label: string;
}) {
  if (count <= 0) return null;
  return (
    <details className="mt-2 rounded-lg border border-[var(--warning)]/40 bg-[var(--bg-elevated)]/60 px-3 py-2 text-xs">
      <summary className="cursor-pointer select-none font-medium text-[var(--warning)]">
        {label}（共 {fmtCount(count)} 张，点击展开明细）
      </summary>
      <ul className="mt-2 space-y-1.5 text-[var(--text-muted)]">
        {examples.map((item, idx) => (
          <li key={`${item.id ?? idx}-${item.filename}`} className="break-words leading-relaxed">
            <span className="font-medium text-[var(--text)]">{item.filename}</span>
            {" · "}
            <span className="text-[var(--warning)]">{decodeCodeLabel(item.code)}</span>
            {item.reason && `：${item.reason}`}
          </li>
        ))}
        {count > examples.length && (
          <li className="text-[var(--text-faint)]">
            其余 {fmtCount(count - examples.length)} 张未保留逐张明细
          </li>
        )}
      </ul>
    </details>
  );
}

export function ReferencePanelBody({
  privacy = false,
  info,
  aiInfo,
  problem,
  outcome,
  active,
  loading,
  running,
  job,
  onRefresh,
  onRun,
  onCancelJob,
  onNavigate,
  nowMs,
}: {
  info?: ReferenceStatus;
  aiInfo?: AiStatus;
  problem: string;
  outcome: ReferenceBuildOutcome | null;
  active: ReturnType<typeof useTaskGate.getState>["active"];
  loading: boolean;
  running: boolean;
  job: ReturnType<typeof useUiStore.getState>["job"];
  onRefresh: () => void;
  onRun: () => void;
  onCancelJob: (id: string) => void;
  onNavigate: (view: "library" | "ai") => void;
  nowMs?: number;
  privacy?: boolean;
}) {
  const ready = info?.state === "ready";
  const staleUsable = info?.state === "stale" && !!info.usable;
  const action =
    info?.action === "update"
      ? "增量更新"
      : info?.action === "rebuild"
        ? "重新构建"
        : "构建参照库";

  const hasBuiltRef = Boolean(info && info.created_at > 0);
  const createdExact = hasBuiltRef && info
    ? new Date(info.created_at * 1000).toLocaleString()
    : null;
  const createdRelative = info ? formatRelativeTime(info.created_at, nowMs) : "正在检查";
  const currentModelVersion =
    aiInfo?.model_version || info?.current_model_version || "未知";
  const manifestModelVersion = info?.manifest_model_version ?? null;
  const modelVersionMismatch = Boolean(
    manifestModelVersion &&
      currentModelVersion &&
      manifestModelVersion !== currentModelVersion,
  );
  const modelFiles = aiInfo?.model_files ?? [];
  const plannedImages = info?.planned_images ?? 0;
  const classifiedImages = info?.classified_images ?? 0;
  const persistedDfCount = info?.decode_failed_count ?? 0;
  const persistedDfExamples = info?.decode_failed_examples ?? [];

  return (
    <div className="h-full overflow-auto p-5 text-sm" data-reference-panel>

      <section className="rounded-xl border border-[var(--border)] bg-[var(--bg-panel)] p-5">
        <div className="flex flex-wrap items-center gap-3">
          <BookUser size={22} className="shrink-0" />
          <h2 className="text-lg font-semibold">人物参照</h2>
          <strong
            role="status"
            className={
              ready ? "text-[var(--success)]" : "text-[var(--warning)]"
            }
          >
            {running
              ? "更新中"
              : !info
                ? problem
                  ? "检查失败"
                  : "正在检查"
                : ready
                  ? "已是最新"
                  : info.total
                    ? "需要" + action
                    : "暂无人物样本"}
          </strong>
          {staleUsable && (
            <span
              data-ref-stale-usable
              className="rounded-full border border-[var(--success)]/40 bg-[var(--success)]/10 px-2.5 py-0.5 text-xs font-medium text-[var(--success)]"
            >
              旧参照仍可用于识图
            </span>
          )}
          <div className="ml-auto flex flex-wrap gap-2">
            {info && !privacy && (
              <button
                type="button"
                className="rounded-md border border-[var(--border)] px-2.5 py-1 hover:bg-[var(--bg-hover)]"
                onClick={() => {
                  const section = document.getElementById("ref-people");
                  section?.scrollIntoView({ block: "start" });
                  section?.querySelector("input")?.focus({ preventScroll: true });
                }}
              >
                查看逐人明细
              </button>
            )}
            <button
              type="button"
              className="flex shrink-0 items-center gap-1 rounded-md border border-[var(--border)] px-2.5 py-1 hover:bg-[var(--bg-hover)] disabled:opacity-50"
              disabled={!!active || loading}
              onClick={onRefresh}
            >
              <RefreshCw size={14} /> 重新检查
            </button>
          </div>
        </div>

        {info && (
          <p className="mt-3 break-words leading-relaxed">
            {info.message ?? "已归类人物的抽样与现有参照一致，无需更新。"}
          </p>
        )}

        {info && (
          <div className="mt-4 grid grid-cols-1 gap-3 md:grid-cols-2">
            {/* 1. 上次更新 */}
            <div
              data-ref-card="updated"
              className="min-w-0 rounded-lg border border-[var(--border)] bg-[var(--bg-elevated)]/40 p-3.5"
            >
              <div className="flex items-center gap-2 text-xs font-medium text-[var(--text-muted)]">
                <Clock size={14} className="shrink-0" />
                <span>上次更新</span>
              </div>
              <div className="mt-1.5 flex flex-wrap items-baseline gap-2">
                <span className="text-base font-semibold" data-ref-relative-time>
                  {createdRelative}
                </span>
                {createdExact && (
                  <span className="break-all text-xs text-[var(--text-muted)]">
                    {createdExact}
                  </span>
                )}
              </div>
              <p className="mt-1.5 break-words text-xs text-[var(--text-muted)]">
                {staleUsable
                  ? "当前旧参照仍可正常用于识图；有空时点击下方按钮更新即可。"
                  : ready
                    ? "与当前图库已归类样本一致。"
                    : hasBuiltRef
                      ? "当前旧参照不可直接复用，需重新构建后才能用于已知人物识图。"
                      : "尚未构建过人物参照，构建后即可启用已知人物自动识别。"}
              </p>
            </div>

            {/* 2. 当前生效参照 */}
            <div
              data-ref-card="current"
              className="min-w-0 rounded-lg border border-[var(--border)] bg-[var(--bg-elevated)]/40 p-3.5"
            >
              <div className="flex items-center gap-2 text-xs font-medium text-[var(--text-muted)]">
                <Database size={14} className="shrink-0" />
                <span>当前生效参照</span>
              </div>
              {hasBuiltRef && info.usable ? (
                <>
                  <div className="mt-1.5 flex flex-wrap items-baseline gap-x-3 gap-y-1">
                    <span className="text-base font-semibold">
                      参考 {fmtCount(info.chars)} 位人物
                    </span>
                    <span className="text-xs text-[var(--text-muted)]">
                      有效特征 {fmtCount(info.images)} 条 · 跳过 {fmtCount(info.skipped)} 张
                    </span>
                  </div>
                  <p className="mt-1.5 break-words text-xs text-[var(--text-muted)]">
                    参照文件：
                    {info.reference_file_exists
                      ? `${formatSize(info.reference_file_size)} · ${formatReferenceFormat(info.reference_format)}`
                      : "文件缺失"}
                  </p>
                  {!privacy && persistedDfCount > 0 && (
                    <DecodeFailureDetails
                      count={persistedDfCount}
                      examples={persistedDfExamples}
                      label="上次构建容错跳过无法读取样本"
                    />
                  )}
                </>
              ) : (
                <p className="mt-1.5 text-xs text-[var(--text-muted)]">
                  {info.reference_file_exists ? "参照文件不可用，请重新构建。" : "暂无已构建的参照文件（尚未提取人物特征）。"}
                </p>
              )}
            </div>

            {/* 3. 当前图库样本规模 */}
            <div
              data-ref-card="library"
              className="min-w-0 rounded-lg border border-[var(--border)] bg-[var(--bg-elevated)]/40 p-3.5"
            >
              <div className="flex items-center gap-2 text-xs font-medium text-[var(--text-muted)]">
                <Users size={14} className="shrink-0" />
                <span>当前图库样本规模</span>
              </div>
              <div className="mt-1.5 flex flex-wrap items-baseline gap-x-3 gap-y-1">
                <span className="text-base font-semibold">
                  已归类 {fmtCount(info.total)} 位人物
                </span>
                <span className="text-xs text-[var(--text-muted)]">
                  预计抽样 {fmtCount(plannedImages)} 张
                  {classifiedImages > 0 && `（共 ${fmtCount(classifiedImages)} 张归类图）`}
                </span>
              </div>
              <p className="mt-1.5 break-words text-xs text-[var(--text-muted)]">
                {info.affected > 0 ? (
                  <>
                    待同步变动：涉及 {fmtCount(info.affected)} 位人物
                    {!privacy && info.examples.length > 0 &&
                      `（${info.examples.join("、")}${info.affected > info.examples.length ? "…" : ""}）`}
                  </>
                ) : info.total > 0 ? (
                  "所有已归类人物的抽样均已同步，无待更新变动。"
                ) : (
                  "图库中尚无已归类人物照片，请先在图库中指派人物。"
                )}
              </p>
            </div>

            {/* 4. AI 模型状态 */}
            <div
              data-ref-card="model"
              className="min-w-0 rounded-lg border border-[var(--border)] bg-[var(--bg-elevated)]/40 p-3.5"
            >
              <div className="flex items-center gap-2 text-xs font-medium text-[var(--text-muted)]">
                <Cpu size={14} className="shrink-0" />
                <span>AI 模型与文件状态</span>
              </div>
              <div className="mt-1.5 flex flex-wrap items-center gap-2">
                <span className="font-mono text-xs font-semibold">
                  {currentModelVersion}
                </span>
                <span
                  className={`rounded-full px-2 py-0.5 text-[11px] font-medium ${
                    aiInfo?.available
                      ? "bg-[var(--success)]/15 text-[var(--success)]"
                      : "bg-[var(--warning)]/15 text-[var(--warning)]"
                  }`}
                >
                  {aiInfo?.available ? "模型就绪" : "模型未就绪"}
                </span>
              </div>
              {modelVersionMismatch && (
                <p className="mt-1 break-words text-xs text-[var(--warning)]">
                  版本不一致：旧参照为 {manifestModelVersion}，当前运行 {currentModelVersion}
                </p>
              )}
              {modelFiles.length > 0 && (
                <ul className="mt-1.5 space-y-1 text-xs text-[var(--text-muted)]">
                  {modelFiles.map((f) => (
                    <li
                      key={f.filename}
                      className="flex flex-wrap items-center gap-x-2 gap-y-0.5 break-all"
                    >
                      <span
                        className={
                          f.exists
                            ? "text-[var(--success)]"
                            : "text-[var(--warning)]"
                        }
                      >
                        {f.exists ? "✓" : "✗"}
                      </span>
                      <span>{f.label}</span>
                      <span className="font-mono text-[11px] opacity-80">
                        {f.filename}
                      </span>
                      {f.exists && (
                        <span className="text-[11px] text-[var(--text-faint)]">
                          ({formatSize(f.size)})
                        </span>
                      )}
                    </li>
                  ))}
                </ul>
              )}
              {!privacy && aiInfo?.models && (
                <p
                  className="mt-1.5 break-all text-[11px] text-[var(--text-faint)]"
                  title={aiInfo.models}
                >
                  模型目录：{aiInfo.models}
                </p>
              )}
            </div>
          </div>
        )}

        {problem && (
          <p className="mt-3 break-words text-[var(--warning)]">
            {problem}
            {" · 请检查设置中的 AI 组件。"}
          </p>
        )}

        {active && (
          <p className="mt-3 flex flex-wrap items-center gap-2">
            正在{taskLabel(active)}{" "}
            {running && job && !job.finished && job.kind === "ai-reference" && (
              <>
                {job.done} / {job.total}{" "}
                <button
                  type="button"
                  className="rounded border border-[var(--danger)] px-2 py-0.5 text-xs text-[var(--danger)] hover:bg-[var(--danger)]/10"
                  onClick={() => onCancelJob(job.id)}
                >
                  停止任务
                </button>
              </>
            )}
          </p>
        )}

        {outcome && !outcome.ok && !outcome.cancelled && (
          <div
            role="alert"
            data-ref-error-card
            className="mt-4 rounded-lg border border-[var(--danger)]/50 bg-[var(--danger)]/10 p-3.5 text-xs leading-relaxed"
          >
            <div className="flex items-center gap-2 font-semibold text-[var(--danger)]">
              <XCircle size={15} className="shrink-0" />
              <span>人物参照更新失败</span>
            </div>
            <p className="mt-1.5 break-words text-[var(--text)]">
              {privacy ? "隐私模式下已隐藏失败详情。" : outcome.message}
            </p>
            <p className="mt-1.5 break-words text-[var(--text-muted)]">
              {hasBuiltRef && info?.usable && createdExact
                ? `原有参照未被替换，仍停留在 ${createdExact}（${createdRelative}，参考 ${fmtCount(info.chars)} 人 / ${fmtCount(info.images)} 条特征），可继续正常用于识图。`
                : "当前尚未生成可用参照，请排查上述原因后重试。"}
            </p>
          </div>
        )}

        {outcome && outcome.ok && outcome.decodeFailedCount > 0 && (
          <div
            role="status"
            data-ref-warning-card
            className="mt-4 rounded-lg border border-[var(--warning)]/50 bg-[var(--warning)]/10 p-3.5 text-xs leading-relaxed"
          >
            <div className="flex items-center gap-2 font-semibold text-[var(--warning)]">
              <AlertTriangle size={15} className="shrink-0" />
              <span>人物参照已更新（容错跳过 {fmtCount(outcome.decodeFailedCount)} 张无法读取样本）</span>
            </div>
            <p className="mt-1.5 break-words text-[var(--text)]">
              {outcome.message}
            </p>
            {!privacy && <DecodeFailureDetails
              count={outcome.decodeFailedCount}
              examples={outcome.decodeFailedExamples}
              label="查看本次跳过的样本明细"
            />}
          </div>
        )}

        {outcome && (outcome.cancelled || (outcome.ok && outcome.decodeFailedCount === 0)) && (
          <div
            role="status"
            data-ref-success-card
            className="mt-4 flex items-start gap-2 rounded-lg border border-[var(--success)]/40 bg-[var(--success)]/10 p-3 text-xs leading-relaxed"
          >
            <CheckCircle2
              size={15}
              className="mt-0.5 shrink-0 text-[var(--success)]"
            />
            <span className="break-words">{outcome.message}</span>
          </div>
        )}

        <div className="mt-5 flex flex-wrap gap-3">
          {info && !ready && info.total > 0 && (
            <button
              type="button"
              className="rounded-md bg-[var(--accent-solid)] px-4 py-2 text-white disabled:opacity-50"
              disabled={!!active || loading || !!problem}
              onClick={onRun}
            >
              {action}
            </button>
          )}
          <button
            type="button"
            className="rounded-md border border-[var(--border)] px-4 py-2"
            onClick={() => onNavigate(info?.total === 0 ? "library" : "ai")}
          >
            {info?.total === 0 ? "去图库指派人物" : "前往识图与分组"}
          </button>
        </div>
      </section>
      {privacy ? (
        <p className="p-4 text-[var(--text-muted)]">隐私模式已隐藏逐人明细。</p>
      ) : info && <ReferencePeople info={info} />}
      <details className="space-y-2 p-4 leading-relaxed text-[var(--text-muted)]">
        <summary className="cursor-pointer">抽样和更新规则</summary>
        <p>
          每人按文件名均匀抽取最多 24 张。改封面、评分、收藏或备注无需更新。外部文件有变化时，请先重新扫描。
        </p>
        <p>
          新增、改名、合并、改派或删除影响样本时，按最新归属重新排列，复用有效特征和无人脸记录。更新不会移动原图。
        </p>
        <p>
          首次使用、切换图库、模型变化、参照文件损坏或旧清单首次过期时，需要核对全部样本。如个别图片损坏或超限且同人物仍有有效样本，会跳过并提示明细；大面积读取失败时自动中止并保留旧参照。
        </p>
      </details>
    </div>
  );
}

export default function ReferencePanel() {
  const [info, setInfo] = useState<ReferenceStatus>();
  const [aiInfo, setAiInfo] = useState<AiStatus>();
  const [problem, setProblem] = useState("");
  const [refresh, setRefresh] = useState(0);
  const [outcome, setOutcome] = useState<ReferenceBuildOutcome | null>(null);
  const active = useTaskGate((s) => s.active);
  const { loading, buildReference, activeOp } = useAiStore();
  const { job, dataVersion, setView, privacy } = useUiStore();
  const running = activeOp?.kind === "reference";

  useEffect(() => {
    let stale = false;
    if (active || loading) return;
    setInfo(undefined);
    setProblem("");
    Promise.all([aiReferenceStatus(!privacy), aiStatus()])
      .then(([next, status]) => {
        if (stale) return;
        setInfo(next);
        setAiInfo(status);
        if (!status.available) setProblem(status.reason || "请检查 AI 模型目录");
      })
      .catch((err) => {
        if (!stale) setProblem(String(err));
      });
    return () => {
      stale = true;
    };
  }, [active, loading, refresh, dataVersion, privacy]);

  const run = async () => {
    setOutcome(null);
    await buildReference();
    const state = useAiStore.getState();
    if (state.referenceBuildOutcome) {
      setOutcome(state.referenceBuildOutcome);
    } else if (state.error) {
      setOutcome({
        ok: false,
        message: state.error,
        decodeFailedCount: 0,
        decodeFailedExamples: [],
      });
    } else if (state.message) {
      setOutcome({
        ok: true,
        message: state.message,
        decodeFailedCount: 0,
        decodeFailedExamples: [],
      });
    }
  };

  return (
    <ReferencePanelBody
      privacy={privacy}
      info={info}
      aiInfo={aiInfo}
      problem={problem}
      outcome={outcome}
      active={active}
      loading={loading}
      running={running}
      job={job}
      onRefresh={() => {
        setOutcome(null);
        setRefresh((v) => v + 1);
      }}
      onRun={() => void run()}
      onCancelJob={(id) =>
        void jobCancel(id).catch((e) =>
          setOutcome({
            ok: false,
            message: String(e),
            decodeFailedCount: 0,
            decodeFailedExamples: [],
          }),
        )
      }
      onNavigate={setView}
    />
  );
}
