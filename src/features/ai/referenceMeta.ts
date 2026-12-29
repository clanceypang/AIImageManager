/** Pure metadata formatting helpers for ReferencePanel. */

/** Human-readable Chinese relative duration for a Unix timestamp in seconds. */
export function formatRelativeTime(unixSecs: number, nowMs = Date.now()): string {
  if (!Number.isFinite(unixSecs) || unixSecs <= 0) return "尚未构建";
  const diffSec = Math.floor((nowMs - unixSecs * 1000) / 1000);
  if (diffSec < 60) return "刚刚";
  const mins = Math.floor(diffSec / 60);
  if (mins < 60) return `${mins} 分钟前`;
  const hours = Math.floor(mins / 60);
  if (hours < 24) return `${hours} 小时前`;
  const days = Math.floor(hours / 24);
  if (days < 30) return `${days} 天前`;
  const months = Math.floor(days / 30);
  if (months < 12) return `约 ${months} 个月前`;
  const years = Math.floor(days / 365);
  return `约 ${years} 年前`;
}

export function decodeCodeLabel(code: string): string {
  switch (code) {
    case "IMAGE_TOO_LARGE":
      return "超尺寸/超体积";
    case "IMAGE_MISSING":
      return "文件缺失";
    case "IMAGE_DECODE_ERROR":
      return "读取/解码损坏";
    default:
      return "读取失败";
  }
}

export function formatReferenceFormat(fmt?: string): string {
  if (fmt === "incremental") return "增量格式 (v3)";
  if (fmt === "legacy") return "旧版格式 (v2)";
  return "无文件";
}
