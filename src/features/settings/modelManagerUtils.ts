import type { AiSwitchState } from "@/lib/ipc";

export function modelKindLabel(kind: string): string {
  switch ((kind || "").trim().toLowerCase()) {
    case "arcface":
      return "ArcFace 人脸识别（检测框 + 112 裁切）";
    case "ccip":
      return "CCIP 整图特征（384 CLIP 预处理）";
    case "dinov2":
      return "DINOv2 整图特征（224 ImageNet 预处理）";
    default:
      return kind || "未知类型";
  }
}

export function referenceStateLabel(state: string, usable?: boolean): string {
  switch (state) {
    case "ready":
      return "已就绪";
    case "stale":
      return usable ? "已过期（旧参照仍可用）" : "已过期";
    case "missing":
      return "未构建";
    default:
      return "未知";
  }
}

export function formatModelBytes(n: number): string {
  if (!Number.isFinite(n) || n <= 0) return "0 B";
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`;
  if (n < 1024 * 1024 * 1024) return `${(n / (1024 * 1024)).toFixed(1)} MB`;
  return `${(n / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}

export function shortFingerprint(fp?: string | null): string {
  const s = (fp ?? "").trim();
  return s ? s.slice(0, 12) : "—";
}

export function isSwitchRunning(sw?: AiSwitchState | null): boolean {
  return Boolean(sw && (sw.state === "preparing" || sw.state === "rebuilding"));
}

export function switchPercent(sw?: AiSwitchState | null): number {
  if (!sw) return 0;
  if (typeof sw.percent === "number" && Number.isFinite(sw.percent)) {
    return Math.max(0, Math.min(100, sw.percent));
  }
  if (sw.total && sw.total > 0) {
    return Math.max(0, Math.min(100, ((sw.done ?? 0) / sw.total) * 100));
  }
  return 0;
}

export function switchStateLabel(state?: string): string {
  switch (state) {
    case "preparing":
      return "准备中";
    case "rebuilding":
      return "后台重建参照中";
    case "succeeded":
      return "切换成功";
    case "failed":
      return "切换失败（已保留原模型）";
    default:
      return "空闲";
  }
}
