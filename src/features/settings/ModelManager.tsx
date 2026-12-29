import { useCallback, useEffect, useState } from "react";
import { Trash2 } from "lucide-react";
import { requestConfirm } from "@/components/ConfirmDialog";
import {
  aiModelDelete,
  aiModelEvaluate,
  aiModelImport,
  aiModelSwitch,
  aiModelSwitchStatus,
  aiModelsList,
  type AiCalibration,
  type AiModelsInfo,
  type AiModelView,
  type AiSwitchState,
} from "@/lib/ipc";
import { useUiStore } from "@/stores/ui";
import {
  formatModelBytes,
  isSwitchRunning,
  modelKindLabel,
  referenceStateLabel,
  shortFingerprint,
  switchPercent,
  switchStateLabel,
} from "./modelManagerUtils";

export interface ModelManagerViewProps {
  info: AiModelsInfo | null;
  loading: boolean;
  working: boolean;
  switching: boolean;
  error: string | null;
  notice: string | null;
  pathInput: string;
  switchState: AiSwitchState | null;
  evalLoadingId: string | null;
  evalResult: { modelId: string; data: AiCalibration } | null;
  onPathChange: (value: string) => void;
  onImport: () => void;
  onSwitch: (id: string) => void;
  onRestorePrevious: () => void;
  onDelete: (id: string) => void;
  onEvaluate: (id: string) => void;
  onRefresh: () => void;
}

function FileBadges({ model }: { model: AiModelView }) {
  return (
    <div className="mt-1 flex flex-wrap gap-x-3 gap-y-1 text-[11px] text-[var(--text-faint)]">
      {model.files.map((f) => (
        <span key={`${f.role}-${f.path}`} className="break-all">
          {f.role === "embed"
            ? "特征权重"
            : f.role === "detector"
              ? "检测权重"
              : "辅助文件"}
          ：{f.path}（{f.exists ? "就绪" : "缺失"} · {formatModelBytes(f.size)}）
        </span>
      ))}
    </div>
  );
}

export function ModelManagerView(props: ModelManagerViewProps) {
  const {
    info,
    loading,
    working,
    switching,
    error,
    notice,
    pathInput,
    switchState,
    evalLoadingId,
    evalResult,
  } = props;
  const busy = working || switching;
  const active = info?.models.find((m) => m.id === info.active_id) ?? null;
  const previous = info?.previous ?? null;
  const sw = switchState ?? info?.switch ?? null;
  const running = isSwitchRunning(sw) || switching;
  const percent = switchPercent(sw);

  return (
    <div className="flex flex-col gap-3 px-3.5 py-3 text-xs" data-model-manager>
      <div className="flex flex-wrap items-center gap-2">
        <strong className="text-sm text-[var(--text)]">AI 模型管理</strong>
        <span className="text-[11px] text-[var(--text-faint)]">
          默认模型保持 ArcFace；切换需显式点击，不会自动升级。
        </span>
        <button
          onClick={() => props.onRefresh()}
          disabled={busy || loading}
          className="ml-auto min-h-7 shrink-0 rounded-md border border-[var(--border)] px-2.5 py-1 text-xs text-[var(--text-muted)] hover:bg-[var(--bg-hover)] disabled:opacity-50"
        >
          刷新状态
        </button>
      </div>

      {error && (
        <div
          role="alert"
          data-model-error
          className="break-all rounded-md border border-[var(--danger)]/50 bg-[var(--danger)]/10 px-3 py-2 text-xs text-[var(--danger)]"
        >
          {error}
        </div>
      )}
      {notice && (
        <div
          role="status"
          data-model-notice
          className="break-all rounded-md border border-[var(--success)]/40 bg-[var(--success)]/10 px-3 py-2 text-xs text-[var(--text)]"
        >
          {notice}
        </div>
      )}

      {active && (
        <section
          className="min-w-0 rounded-lg border border-[var(--border)] bg-[var(--bg-hover)]/40 p-3"
          data-active-model
          data-model-id={active.id}
          data-model-fingerprint={active.fingerprint}
        >
          <div className="flex flex-wrap items-center gap-2">
            <span className="rounded bg-[var(--accent-soft)] px-1.5 py-0.5 text-[11px] text-[var(--accent)]">
              当前使用
            </span>
            <strong className="text-sm text-[var(--text)]">{active.name}</strong>
            <span className="break-all text-[11px] text-[var(--text-muted)]">
              {modelKindLabel(active.kind)}
            </span>
          </div>
          <div className="mt-2 grid gap-1 text-[11px] text-[var(--text-muted)] sm:grid-cols-2">
            <span className="break-all">
              指纹：<code data-model-active-fp>{shortFingerprint(active.fingerprint)}</code>
              <span className="text-[var(--text-faint)]">
                {" "}
                （{active.fingerprint || "—"}）
              </span>
            </span>
            <span>
              维度：{active.embed_dim} 维 · 预处理版本：{active.preprocess_version}
            </span>
            <span>
              权重合计：{formatModelBytes(active.total_size)} ·{" "}
              {active.ready ? "文件就绪" : "文件不完整"}
            </span>
            <span>
              当前库参照：
              <strong
                data-active-reference-state={active.reference.state}
                className={
                  active.reference.state === "ready"
                    ? "text-[var(--success)]"
                    : "text-[var(--warning)]"
                }
              >
                {referenceStateLabel(active.reference.state, active.reference.usable)}
              </strong>
              {active.reference.message ? ` · ${active.reference.message}` : ""}
              {active.reference.images > 0
                ? ` · ${active.reference.chars} 人 / ${active.reference.images} 张特征`
                : ""}
            </span>
          </div>
          <FileBadges model={active} />
          {active.notes && (
            <p className="mt-1 break-all text-[11px] text-[var(--text-faint)]">{active.notes}</p>
          )}
        </section>
      )}

      {(running || sw?.state === "failed" || sw?.state === "succeeded") && (
        <section
          className="min-w-0 rounded-lg border border-[var(--border)] bg-[var(--bg-panel)] p-3"
          data-model-switch-progress
          data-switch-state={sw?.state ?? (running ? "preparing" : "idle")}
        >
          <div className="flex flex-wrap items-center justify-between gap-2">
            <span className="text-xs font-medium text-[var(--text)]">
              模型切换状态：{switchStateLabel(sw?.state ?? (running ? "preparing" : "idle"))}
            </span>
            <span className="text-[11px] text-[var(--text-muted)]">
              {sw?.target_name ? `目标：${sw.target_name}` : ""}
              {sw?.from_name ? ` · 原模型：${sw.from_name}` : ""}
            </span>
          </div>
          {running && (
            <div className="mt-2">
              <div className="h-2 w-full overflow-hidden rounded bg-[var(--border)]">
                <div
                  className="h-full rounded bg-[var(--accent-solid)] transition-all"
                  style={{ width: `${percent.toFixed(1)}%` }}
                  data-model-switch-bar
                />
              </div>
              <div className="mt-1 flex flex-wrap justify-between gap-2 text-[11px] text-[var(--text-muted)]">
                <span data-model-switch-phase>
                  {sw?.phase || "准备中"}
                </span>
                <span data-model-switch-counts>
                  {sw?.done ?? 0} / {sw?.total ?? 0}（{percent.toFixed(0)}%）
                </span>
              </div>
            </div>
          )}
          {sw?.error && (
            <p className="mt-2 break-all text-[11px] text-[var(--danger)]" data-model-switch-error>
              {sw.error}
            </p>
          )}
          {!running && sw?.state === "succeeded" && sw.reference_state && (
            <p className="mt-1 text-[11px] text-[var(--text-muted)]">
              当前模型已激活；参照状态：{referenceStateLabel(sw.reference_state)}。
            </p>
          )}
        </section>
      )}

      <section className="min-w-0 rounded-lg border border-[var(--border)] p-3" data-model-list>
        <div className="flex flex-wrap items-center gap-2">
          <strong className="text-xs text-[var(--text)]">可用模型</strong>
          <span className="text-[11px] text-[var(--text-faint)]">
            内置 ArcFace 默认模型 + 已导入的本地模型包（arcface / ccip / dinov2）
          </span>
        </div>
        <div className="mt-2 flex flex-col gap-2">
          {(info?.models ?? []).map((m) => {
            const isActive = m.id === info?.active_id;
            const isBusyEval = evalLoadingId === m.id;
            return (
              <div
                key={m.id}
                data-model-item
                data-model-item-id={m.id}
                data-model-item-active={isActive ? "1" : "0"}
                className={`min-w-0 rounded-md border p-2.5 ${
                  isActive
                    ? "border-[var(--accent)]/50 bg-[var(--accent-soft)]/25"
                    : "border-[var(--border)] bg-[var(--bg-panel)]"
                }`}
              >
                <div className="flex flex-wrap items-center gap-2">
                  <strong className="break-all text-xs text-[var(--text)]">{m.name}</strong>
                  <span className="rounded border border-[var(--border)] px-1.5 py-0.5 text-[10px] text-[var(--text-muted)]">
                    {m.kind}
                  </span>
                  <span className="text-[10px] text-[var(--text-faint)]">
                    {m.source === "builtin" ? "内置默认" : "已导入"}
                  </span>
                  {isActive && (
                    <span className="rounded bg-[var(--accent-soft)] px-1.5 py-0.5 text-[10px] text-[var(--accent)]">
                      当前使用
                    </span>
                  )}
                  {!m.ready && (
                    <span className="rounded bg-[var(--warning)]/15 px-1.5 py-0.5 text-[10px] text-[var(--warning)]">
                      文件未就绪
                    </span>
                  )}
                </div>
                <div className="mt-1 grid gap-1 text-[11px] text-[var(--text-muted)] sm:grid-cols-2">
                  <span className="break-all">
                    指纹：<code data-model-fp>{m.fingerprint_short || shortFingerprint(m.fingerprint)}</code>
                  </span>
                  <span>
                    {m.embed_dim} 维 · {m.preprocess_version} · {formatModelBytes(m.total_size)}
                  </span>
                  <span>
                    当前库参照：
                    <strong
                      data-model-ref-state={m.reference.state}
                      className={
                        m.reference.state === "ready"
                          ? "text-[var(--success)]"
                          : "text-[var(--warning)]"
                      }
                    >
                      {referenceStateLabel(m.reference.state, m.reference.usable)}
                    </strong>
                    {m.reference.message ? ` · ${m.reference.message}` : ""}
                    {m.reference.images > 0
                      ? ` · ${m.reference.chars} 人 / ${m.reference.images} 张特征`
                      : ""}
                  </span>
                  {m.license || m.version ? (
                    <span className="break-all">
                      {[m.version, m.license].filter(Boolean).join(" · ")}
                    </span>
                  ) : null}
                </div>
                <FileBadges model={m} />
                {m.notes && (
                  <p className="mt-1 break-all text-[11px] text-[var(--text-faint)]">{m.notes}</p>
                )}
                {m.error && (
                  <p className="mt-1 break-all text-[11px] text-[var(--danger)]">{m.error}</p>
                )}
                <div className="mt-2 flex flex-wrap items-center gap-1.5">
                  <button
                    data-model-action="evaluate"
                    onClick={() => props.onEvaluate(m.id)}
                    disabled={busy || isBusyEval || !m.ready}
                    className="min-h-7 rounded-md border border-[var(--border)] px-2.5 py-1 text-xs text-[var(--text-muted)] hover:bg-[var(--bg-hover)] disabled:opacity-50"
                  >
                    {isBusyEval ? "评估中…" : "评估"}
                  </button>
                  {isActive ? (
                    <button
                      data-model-action="active"
                      disabled
                      className="min-h-7 rounded-md border border-[var(--accent)]/50 bg-[var(--accent-soft)] px-2.5 py-1 text-xs text-[var(--accent)]"
                    >
                      当前使用
                    </button>
                  ) : (
                    <button
                      data-model-action="switch"
                      onClick={() => props.onSwitch(m.id)}
                      disabled={busy || !m.ready}
                      className="min-h-7 rounded-md bg-[var(--accent-solid)] px-2.5 py-1 text-xs font-medium text-white hover:bg-[var(--accent-solid-hover)] disabled:opacity-50"
                    >
                      切换到此模型
                    </button>
                  )}
                  {!m.builtin && (
                    <button
                      data-model-action="delete"
                      onClick={() => props.onDelete(m.id)}
                      disabled={busy || isActive}
                      className="flex min-h-7 items-center gap-1 rounded-md border border-[var(--danger)] px-2.5 py-1 text-xs text-[var(--danger)] hover:bg-[var(--danger)] hover:text-white disabled:opacity-50"
                    >
                      <Trash2 size={12} />
                      删除
                    </button>
                  )}
                </div>
              </div>
            );
          })}
        </div>
      </section>

      <section className="min-w-0 rounded-lg border border-[var(--border)] p-3" data-model-import>
        <div className="text-xs font-medium text-[var(--text)]">导入本地模型包</div>
        <div className="mt-1 text-[11px] text-[var(--text-faint)]">
          支持目录或 zip：根目录含 <code>model-package.json</code>（schema_version=1、id、name、
          kind、preprocess_version、embed_dim、files[role/path/sha256/size]）。支持 kind：
          arcface / ccip / dinov2；导入会校验哈希、大小、路径安全与 ONNX 形状，成功后复制到应用
          数据目录受管仓库，不联网、不改当前模型。
        </div>
        <div className="mt-2 flex flex-wrap items-center gap-1.5">
          <input
            data-model-import-path
            value={pathInput}
            onChange={(e) => props.onPathChange(e.target.value)}
            placeholder="本地模型包目录或 zip 路径"
            className="min-w-0 flex-1 rounded-md border border-[var(--border)] bg-[var(--bg-hover)] px-2 py-1 text-xs"
          />
          <button
            data-model-action="import"
            onClick={() => props.onImport()}
            disabled={busy || working || !pathInput.trim()}
            className="min-h-7 shrink-0 rounded-md bg-[var(--accent-solid)] px-3 py-1 text-xs font-medium text-white hover:bg-[var(--accent-solid-hover)] disabled:opacity-50"
          >
            {working ? "导入校验中…" : "导入本地模型包"}
          </button>
        </div>
      </section>

      {previous && previous.id !== info?.active_id && (
        <div className="flex flex-wrap items-center gap-2">
          <button
            data-model-action="restore-previous"
            onClick={() => props.onRestorePrevious()}
            disabled={busy}
            className="min-h-7 rounded-md border border-[var(--border)] px-2.5 py-1 text-xs text-[var(--text-muted)] hover:bg-[var(--bg-hover)] disabled:opacity-50"
          >
            恢复上一模型（{previous.name}）
          </button>
          <span className="text-[11px] text-[var(--text-faint)]">
            若上一模型的参照与缓存仍有效会直接复用，不重复构建。
          </span>
        </div>
      )}

      {evalResult && (
        <section
          className="min-w-0 rounded-lg border border-[var(--border)] bg-[var(--bg-panel)] p-3"
          data-model-eval-result
          data-eval-model={evalResult.data.model_kind ?? ""}
        >
          <div className="text-xs font-medium text-[var(--text)]">
            只读评估结果：{evalResult.data.model_name || evalResult.modelId}
            {evalResult.data.model_kind ? `（${modelKindLabel(evalResult.data.model_kind)}）` : ""}
          </div>
          <p className="mt-1 text-[11px] leading-relaxed text-[var(--text-muted)]">
            样本来源：当前图库已归类人物文件夹（每人最多 24 张，留一评测）；只读，不移动图片、不切换
            当前模型、不自动应用阈值。本次有效 {evalResult.data.total} 张 / {evalResult.data.chars} 人，
            Top-1 {(evalResult.data.top1 * 100).toFixed(1)}%，Top-3{" "}
            {(evalResult.data.top3 * 100).toFixed(1)}%。
            {evalResult.data.note ? ` ${evalResult.data.note}` : ""}
          </p>
          <p className="mt-1 text-[11px] text-[var(--text-faint)]">
            升级门槛：错认率不升、混组率不升，且正确推荐覆盖率或同人分组召回率至少提高 5 个百分点，才可
            建议升级（仍需主人手动确认，不会自动切换默认模型）。
          </p>
        </section>
      )}

      <p className="text-[11px] leading-relaxed text-[var(--text-faint)]" data-model-gap-note>
        评估数据缺口：目前缺少可合法使用的隔离国漫标注集；非国漫/样本不足的评估结果不能用于准入判断，
        因此保留 ArcFace 默认模型。设置页「识别准确度评估」同样按当前激活模型只读评测。
      </p>
      {loading && !info && (
        <span className="text-[11px] text-[var(--text-faint)]">正在读取模型状态…</span>
      )}
    </div>
  );
}

export default function ModelManager() {
  const [info, setInfo] = useState<AiModelsInfo | null>(null);
  const [loading, setLoading] = useState(true);
  const [working, setWorking] = useState(false);
  const [switching, setSwitching] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [pathInput, setPathInput] = useState("");
  const [switchStatus, setSwitchStatus] = useState<AiSwitchState | null>(null);
  const [evalModelId, setEvalModelId] = useState<string | null>(null);
  const [evalResult, setEvalResult] = useState<{ modelId: string; data: AiCalibration } | null>(null);
  const bumpDataVersion = useUiStore((s) => s.bumpDataVersion);

  const refresh = useCallback(async () => {
    setLoading(true);
    try {
      const next = await aiModelsList();
      setInfo(next);
      if (next.switch && isSwitchRunning(next.switch)) {
        setSwitching(true);
        setSwitchStatus(next.switch);
      }
      setError(null);
    } catch (e) {
      setError(String(e));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  useEffect(() => {
    if (!switching) return;
    let cancelled = false;
    const tick = async () => {
      try {
        const st = await aiModelSwitchStatus();
        if (cancelled) return;
        setSwitchStatus(st.switch);
        if (!st.in_progress) {
          setSwitching(false);
          await refresh();
          bumpDataVersion();
        }
      } catch (e) {
        if (!cancelled) {
          setSwitching(false);
          setError(String(e));
        }
      }
    };
    void tick();
    const timer = window.setInterval(() => void tick(), 350);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
    };
  }, [switching, refresh, bumpDataVersion]);

  const handleImport = async () => {
    if (!pathInput.trim()) return;
    setWorking(true);
    setError(null);
    setNotice(null);
    try {
      const model = await aiModelImport(pathInput.trim());
      setNotice(`已导入模型包：${model.name}（${model.id}，${model.kind}，${model.embed_dim} 维，指纹 ${shortFingerprint(model.fingerprint)}）`);
      setPathInput("");
      await refresh();
    } catch (e) {
      setError(String(e));
    } finally {
      setWorking(false);
    }
  };

  const handleSwitch = async (modelId: string) => {
    setError(null);
    setNotice(null);
    try {
      await aiModelSwitch(modelId);
      setSwitching(true);
      setSwitchStatus({ state: "preparing", phase: "校验模型", target_id: modelId, done: 0, total: 0, percent: 0 });
    } catch (e) {
      setError(String(e));
    }
  };

  const handleRestorePrevious = async () => {
    if (!info?.previous_id) return;
    await handleSwitch(info.previous_id);
  };

  const handleDelete = async (modelId: string) => {
    const target = info?.models.find((m) => m.id === modelId);
    const ok = await requestConfirm({
      title: "删除已导入模型",
      message: `删除模型「${target?.name ?? modelId}」及其受管权重、独立参照与特征缓存？不会影响当前使用中的模型和其他库数据。`,
      confirmLabel: "确认删除",
      danger: true,
    });
    if (!ok) return;
    setWorking(true);
    setError(null);
    setNotice(null);
    try {
      await aiModelDelete(modelId);
      setNotice(`已删除模型：${target?.name ?? modelId}`);
      await refresh();
    } catch (e) {
      setError(String(e));
    } finally {
      setWorking(false);
    }
  };

  const handleEvaluate = async (modelId: string) => {
    setEvalModelId(modelId);
    setError(null);
    try {
      const data = await aiModelEvaluate(modelId);
      setEvalResult({ modelId, data });
    } catch (e) {
      setError(String(e));
    } finally {
      setEvalModelId(null);
    }
  };

  return (
    <ModelManagerView
      info={info}
      loading={loading}
      working={working}
      switching={switching}
      error={error}
      notice={notice}
      pathInput={pathInput}
      switchState={switchStatus ?? info?.switch ?? null}
      evalLoadingId={evalModelId}
      evalResult={evalResult}
      onPathChange={setPathInput}
      onImport={() => void handleImport()}
      onSwitch={(id) => void handleSwitch(id)}
      onRestorePrevious={() => void handleRestorePrevious()}
      onDelete={(id) => void handleDelete(id)}
      onEvaluate={(id) => void handleEvaluate(id)}
      onRefresh={() => void refresh()}
    />
  );
}
