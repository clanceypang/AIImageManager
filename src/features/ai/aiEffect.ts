import type { AiCalibration } from "@/lib/ipc";
import { fmtCount } from "@/lib/format";

export interface CalibrationVerdict {
  level: "good" | "fair" | "weak" | "empty";
  title: string;
  detail: string;
}

/**
 * Plain-language summary shown first under "识别准确度评估" (docs/13 §4):
 * calibration only evaluates, ignores pool selection, never moves images and
 * never applies suggested thresholds automatically.
 */
export function calibrationVerdict(calibration: AiCalibration): CalibrationVerdict {
  const total = calibration.total ?? 0;
  if (total <= 0) {
    return {
      level: "empty",
      title: "暂无足够样本可评测",
      detail:
        "已归类人物图片不足。请先在人物目录中积累样本，再回来做识别准确度评估；本评估只评测，不会移动任何图片，也不会自动应用阈值。",
    };
  }
  const top1 = Math.max(0, Math.min(1, calibration.top1 ?? 0));
  const top3 = Math.max(0, Math.min(1, calibration.top3 ?? 0));
  const p1 = (top1 * 100).toFixed(0);
  const p3 = (top3 * 100).toFixed(0);
  if (top1 >= 0.85) {
    return {
      level: "good",
      title: `识别效果较稳定：首选命中约 ${p1}%`,
      detail: `在 ${fmtCount(total)} 张已归类样本中，约 ${p1}% 能首选命中正确人物，前三候选覆盖约 ${p3}%。可把首选建议作为辅助，仍建议逐张复核后再确认归档；本评估只评测，不移动图片、不自动应用阈值。`,
    };
  }
  if (top1 >= 0.65) {
    return {
      level: "fair",
      title: `识别效果一般：首选命中约 ${p1}%，需要人工核对`,
      detail: `在 ${fmtCount(total)} 张已归类样本中，前三候选覆盖约 ${p3}%。建议把高把握候选作为参考，其余逐张核对；可先补充人物样本或核对参照库后再试。本评估只评测，不移动图片、不自动应用阈值。`,
    };
  }
  return {
    level: "weak",
    title: `识别效果偏弱：首选命中约 ${p1}%，不建议直接批量归档`,
    detail: `在 ${fmtCount(total)} 张已归类样本中，首选命中约 ${p1}%，前三候选覆盖约 ${p3}%。请逐张核对，或先补充更多人物样本、更新参照库后再评估。本评估只评测，不移动图片、不自动应用阈值。`,
  };
}
