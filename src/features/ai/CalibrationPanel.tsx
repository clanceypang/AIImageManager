import type { AiCalibration } from "@/lib/ipc";
import { displayName, fmtCount } from "@/lib/format";
import { calibrationVerdict } from "./aiEffect";
import { decodeFailureText } from "./aiStatus";

function Stat({ label, value }: { label: string; value: string }) {
  return (
    <div className="rounded-xl border border-[var(--border)] bg-[var(--bg-panel)] p-4">
      <div className="text-xs text-[var(--text-faint)]">{label}</div>
      <div className="mt-1 text-2xl font-semibold">{value}</div>
    </div>
  );
}

/** CalibrationPanel text shown when no calibration result is available. */
export const CALIBRATION_DATA_GAP_NOTE =
  "当前缺少可合法使用的隔离国漫标注集；非国漫或样本不足时的评估结果不可用于默认模型准入判断，因此保留 ArcFace 默认模型。";

/** CalibrationPanel text explaining the default-model upgrade gate. */
export const CALIBRATION_UPGRADE_GATE_NOTE =
  "升级默认模型需同时满足：错认率不升、混组率不升，且正确推荐覆盖率或同人分组召回率至少提高 5 个百分点；仍需主人手动确认，不会自动切换或自动应用阈值。";

/**
 * "识别准确度评估" (docs/13 §4): calibration is evaluation-only over classified
 * samples, ignores pool checks/scope, never moves images and never applies
 * suggested thresholds automatically. Plain-language verdict comes first.
 */
export default function CalibrationPanel({
  calibration,
}: {
  calibration: AiCalibration | null;
}) {
  if (!calibration) {
    return (
      <div
        className="flex flex-col gap-3 p-4 text-sm text-[var(--text-muted)]"
        data-calibrate-intro
      >
        <div
          className="rounded-xl border border-[var(--accent)]/40 bg-[var(--accent-soft)] px-3 py-2 text-xs leading-relaxed text-[var(--text)]"
          role="status"
        >
          识别准确度评估只做留一评测：使用当前图库<strong>已归类人物文件夹</strong>的样本评估已有角色准确度，
          <strong>忽略图片池勾选与范围</strong>，
          <strong>不会移动、删除、修改或归档任何图片</strong>，建议阈值只展示、
          <strong>不会自动应用</strong>。按当前激活模型（ArcFace / CCIP / DINOv2）分别评测。
        </div>
        <p className="text-xs leading-relaxed">
          点击上方「开始识别准确度评估」。样本由当前图库已归类样本按每人最多 24 张均匀抽样，实际参与张数与人数见结果；读取/解码失败与未检测到人脸/无有效特征会分别单列，不会混为一类。完成后先用一句话给出通俗结论，Top-1/Top-3、分人物建议阈值与覆盖-精度曲线收在「查看详细指标与曲线」中，可按需展开。
        </p>
        <p className="text-xs leading-relaxed" data-calibration-upgrade-gate>
          {CALIBRATION_UPGRADE_GATE_NOTE}
        </p>
        <p className="text-xs leading-relaxed" data-calibration-data-gap>
          {CALIBRATION_DATA_GAP_NOTE}
        </p>
      </div>
    );
  }
  const verdict = calibrationVerdict(calibration);
  const hasIssueLists =
    Array.isArray(calibration.decode_failed) ||
    Array.isArray(calibration.no_face);
  const decodeFailed = calibration.decode_failed ?? [];
  const noFace = calibration.no_face ?? [];
  const toneClass =
    verdict.level === "good"
      ? "border-[var(--success)]/45 bg-[var(--success)]/10"
      : verdict.level === "fair"
        ? "border-[var(--warning)]/45 bg-[var(--warning)]/10"
        : "border-[var(--danger)]/45 bg-[var(--danger)]/10";
  return (
    <div className="flex flex-col gap-3 p-4">
      <section
        className={`rounded-xl border px-3 py-2.5 ${toneClass}`}
        role="status"
        data-calibration-verdict={verdict.level}
      >
        <div className="text-[11px] text-[var(--text-faint)]">
          识别准确度评估 · 只评测，不移动任何图片、不自动应用阈值
        </div>
        <div className="mt-1 text-base font-semibold text-[var(--text)]">
          {verdict.title}
        </div>
        <p className="mt-1 text-xs leading-relaxed text-[var(--text-muted)]">
          {verdict.detail}
        </p>
        {calibration.note && (
          <p className="mt-2 text-xs text-[var(--warning)]">{calibration.note}</p>
        )}
      </section>

      <section
        className="rounded-xl border border-[var(--border)] bg-[var(--bg-panel)] px-3 py-2 text-[11px] text-[var(--text-muted)]"
        data-calibration-source
      >
        当前激活模型：
        <strong className="text-[var(--text)]" data-calibration-model>
          {calibration.model_name || calibration.model_id || "当前模型"}
        </strong>
        {calibration.model_kind
          ? `（${calibration.model_kind}${calibration.model_embed_dim ? ` · ${calibration.model_embed_dim} 维` : ""}${calibration.model_fingerprint ? ` · 指纹 ${calibration.model_fingerprint.slice(0, 12)}` : ""}）`
          : ""}
        。样本来源：当前图库已归类人物文件夹（不含未命名）；本次实际评测{" "}
        <strong className="text-[var(--text)]">
          {fmtCount(calibration.total)} 张 / {fmtCount(calibration.chars)} 人
        </strong>
        （每人最多 24 张，留一评测）；忽略图片池勾选/范围；只读，不移动图片、不切换模型、不自动应用阈值。
        <span className="mt-1 block text-[10px] leading-relaxed text-[var(--text-faint)]">
          {CALIBRATION_UPGRADE_GATE_NOTE}
        </span>
        <span className="mt-1 block text-[10px] leading-relaxed text-[var(--text-faint)]">
          {CALIBRATION_DATA_GAP_NOTE}
        </span>
      </section>

      {hasIssueLists && (
        <section
          className="rounded-xl border border-[var(--border)] bg-[var(--bg-panel)] px-3 py-2"
          data-calibration-issues
        >
          <div className="text-xs font-medium text-[var(--text)]">
            本次评测状态（读取/解码失败与未检测到人脸单列，不参与准确率计算）
          </div>
          <div className="mt-1 flex flex-wrap items-center gap-x-3 gap-y-1 text-[11px]">
            <span
              className={
                decodeFailed.length > 0
                  ? "font-medium text-[var(--danger)]"
                  : "text-[var(--text-muted)]"
              }
              data-calibration-decode-failed
            >
              读取/解码失败 {fmtCount(decodeFailed.length)} 张（未参与评测，非无人脸）
            </span>
            <span
              className={
                noFace.length > 0
                  ? "text-[var(--warning)]"
                  : "text-[var(--text-muted)]"
              }
              data-calibration-no-face
            >
              未检测到人脸 {fmtCount(noFace.length)} 张（未参与评测）
            </span>
          </div>
          {decodeFailed.length > 0 && (
            <div
              className="mt-1 break-words text-[11px] leading-4 text-[var(--danger)]"
              data-calibration-decode-details
            >
              {decodeFailed.slice(0, 3).map(decodeFailureText).join("；")}
              {decodeFailed.length > 3 ? " …" : ""}
            </div>
          )}
        </section>
      )}

      <details
        className="rounded-xl border border-[var(--border)] bg-[var(--bg-panel)]"
        data-calibration-details
      >
        <summary className="cursor-pointer select-none px-3 py-2 text-sm font-medium text-[var(--text)]">
          查看详细指标与曲线
        </summary>
        <div className="flex flex-col gap-4 border-t border-[var(--border)] p-3">
          <div className="grid grid-cols-3 gap-3">
            <Stat
              label="Top-1 准确率"
              value={`${(calibration.top1 * 100).toFixed(1)}%`}
            />
            <Stat
              label="Top-3 准确率"
              value={`${(calibration.top3 * 100).toFixed(1)}%`}
            />
            <Stat
              label="样本 / 人物"
              value={`${fmtCount(calibration.total)} / ${fmtCount(calibration.chars)}`}
            />
          </div>

          <section className="rounded-xl border border-[var(--border)] bg-[var(--bg-panel)] p-3">
            <h3 className="mb-2 text-sm font-medium">
              覆盖-精度（阈值 + 0.05 margin）
            </h3>
            <table className="w-full text-left text-xs">
              <thead className="text-[var(--text-faint)]">
                <tr>
                  <th className="py-1">阈值</th>
                  <th className="py-1">覆盖率</th>
                  <th className="py-1">精度</th>
                </tr>
              </thead>
              <tbody>
                {calibration.curve.map((p) => (
                  <tr key={p.threshold} className="border-t border-[var(--border)]">
                    <td className="py-1">{p.threshold.toFixed(2)}</td>
                    <td className="py-1">{(p.coverage * 100).toFixed(1)}%</td>
                    <td className="py-1">{(p.precision * 100).toFixed(1)}%</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </section>

          <section className="rounded-xl border border-[var(--border)] bg-[var(--bg-panel)] p-3">
            <h3 className="mb-2 text-sm font-medium">
              分人物建议阈值（前 20，仅供参考，不会自动应用）
            </h3>
            <div className="max-h-72 overflow-auto">
              <table className="w-full text-left text-xs">
                <thead className="text-[var(--text-faint)]">
                  <tr>
                    <th className="py-1">人物</th>
                    <th className="py-1">样本</th>
                    <th className="py-1">建议阈值</th>
                  </tr>
                </thead>
                <tbody>
                  {[...calibration.per_char]
                    .sort((a, b) => b.n - a.n)
                    .slice(0, 20)
                    .map((c) => (
                      <tr key={c.char} className="border-t border-[var(--border)]">
                        <td className="py-1">{displayName(c.char)}</td>
                        <td className="py-1">{fmtCount(c.n)}</td>
                        <td className="py-1">{c.threshold.toFixed(3)}</td>
                      </tr>
                    ))}
                </tbody>
              </table>
            </div>
          </section>
        </div>
      </details>
    </div>
  );
}
