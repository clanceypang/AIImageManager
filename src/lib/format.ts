/**
 * Shared display formatting for the frontend (bytes, counts, dimensions, names).
 * Mirrors the prototype break-ui fixes so empty / huge / missing values render
 * predictably across Gallery, Inspector, Lightbox, Duplicates, Trash, AI.
 */

/** Integer with thousands separators, e.g. 1284 → "1,284". */
export function fmtCount(n: number | null | undefined): string {
  const v = Number(n ?? 0);
  if (!Number.isFinite(v)) return "0";
  return v.toLocaleString("zh-CN");
}

/** Bytes → B / KB / MB / GB (rolls up at 1024 so totals don't stay in MB). */
export function formatSize(bytes: number | null | undefined): string {
  const n = Number(bytes ?? 0);
  if (!Number.isFinite(n) || n <= 0) return "0 B";
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`;
  if (n < 1024 * 1024 * 1024) return `${(n / (1024 * 1024)).toFixed(1)} MB`;
  return `${(n / (1024 * 1024 * 1024)).toFixed(1)} GB`;
}

/** Dimensions, or "未知" when width/height are missing (e.g. corrupt or unindexed image). */
export function fmtDims(
  w: number | null | undefined,
  h: number | null | undefined,
): string {
  return (w ?? 0) > 0 && (h ?? 0) > 0 ? `${w} × ${h}` : "未知";
}

/** Display name with a fallback for whitespace-only / empty names. */
export function displayName(name: string | null | undefined): string {
  const t = (name ?? "").trim();
  return t || "（无名称）";
}
