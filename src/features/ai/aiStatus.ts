import type { AiCandidate, AiDecodeFailure, AiIdentifyResult } from "@/lib/ipc";

export const IDENTIFY_RELIABLE_SCORE = 0.70;
export const IDENTIFY_RELIABLE_MARGIN = 0.08;
export const IDENTIFY_REVIEW_MIN_SCORE = 0.45;

export type IdentifyOutcome = "ok" | "no_face" | "error";

export interface IdentifySummary {
  total: number;
  ok: number;
  actionable: number;
  lowScore: number;
  noFace: number;
  error: number;
  zeroCandidates: number;
}

export function splitIdentifyCandidates(candidates: AiCandidate[] | undefined | null): {
  usable: AiCandidate[];
  low: AiCandidate[];
  highConfidence: boolean;
} {
  const list = candidates ?? [];
  const usable = list.filter(
    (c) => Number.isFinite(c.score) && c.score >= IDENTIFY_REVIEW_MIN_SCORE,
  );
  const low = list.filter(
    (c) => !Number.isFinite(c.score) || c.score < IDENTIFY_REVIEW_MIN_SCORE,
  );
  const top = usable[0];
  const second = list[1];
  const highConfidence =
    !!top &&
    top.score >= IDENTIFY_RELIABLE_SCORE &&
    (!second || top.score - second.score >= IDENTIFY_RELIABLE_MARGIN);
  return { usable, low, highConfidence };
}

export interface ClusterIssueSummary {
  noFace: number[];
  decodeFailed: AiDecodeFailure[];
  doubtful: number[];
  /** True when the backend response explicitly reported status lists. */
  reported: boolean;
}

export function emptyClusterIssues(): ClusterIssueSummary {
  return { noFace: [], decodeFailed: [], doubtful: [], reported: false };
}

/**
 * Distinguish a real read/decode failure from "no face".
 * Sidecar errors carry `status: "error"` (with `face: false`), while older
 * persisted results may only have `face` and no `status`/`error` fields.
 */
export function identifyOutcome(r: AiIdentifyResult): IdentifyOutcome {
  const status = typeof r.status === "string" ? r.status.trim().toLowerCase() : "";
  if (status === "error" || (r.error !== undefined && r.error !== null && r.error !== "")) {
    return "error";
  }
  if (status === "no_face") return "no_face";
  if (status === "ok") return r.face === false ? "no_face" : "ok";
  return r.face ? "ok" : "no_face";
}

export function identifyErrorText(r: AiIdentifyResult): string {
  const err = r.error;
  if (typeof err === "string") return err;
  if (err && typeof err === "object") {
    const code = typeof err.code === "string" ? err.code.trim() : "";
    const message = typeof err.message === "string" ? err.message.trim() : "";
    if (code && message) return `${code}：${message}`;
    if (message) return message;
    if (code) return code;
  }
  return "读取或解码失败，未完成识图（不等同于无人脸）";
}

export function summarizeIdentifyResults(
  results: AiIdentifyResult[],
): IdentifySummary {
  const summary: IdentifySummary = {
    total: results.length,
    ok: 0,
    actionable: 0,
    lowScore: 0,
    noFace: 0,
    error: 0,
    zeroCandidates: 0,
  };
  for (const r of results) {
    const outcome = identifyOutcome(r);
    if (outcome === "error") {
      summary.error++;
    } else if (outcome === "no_face") {
      summary.noFace++;
    } else {
      summary.ok++;
      const cands = r.candidates ?? [];
      if (cands.length === 0) {
        summary.zeroCandidates++;
      } else if (splitIdentifyCandidates(cands).usable.length > 0) {
        summary.actionable++;
      } else {
        summary.lowScore++;
      }
    }
  }
  return summary;
}

export function mergeIdList(prev: number[], add?: number[] | null): number[] {
  if (!add || add.length === 0) return prev;
  const next = [...prev];
  const seen = new Set(prev);
  for (const id of add) {
    if (typeof id !== "number" || seen.has(id)) continue;
    seen.add(id);
    next.push(id);
  }
  return next;
}

export function mergeDecodeFailures(
  prev: AiDecodeFailure[],
  add?: AiDecodeFailure[] | null,
): AiDecodeFailure[] {
  if (!add || add.length === 0) return prev;
  const next = [...prev];
  const seen = new Set(
    prev.map((d) => `${d.id ?? ""}|${d.code ?? ""}|${d.reason ?? ""}`),
  );
  for (const item of add) {
    const key = `${item.id ?? ""}|${item.code ?? ""}|${item.reason ?? ""}`;
    if (seen.has(key)) continue;
    seen.add(key);
    next.push(item);
  }
  return next;
}

export function decodeFailureText(d: AiDecodeFailure): string {
  const head = d.id !== undefined && d.id !== null ? `#${d.id} ` : "";
  const parts = [d.code, d.reason].filter(
    (s): s is string => typeof s === "string" && s.trim().length > 0,
  );
  return `${head}${parts.length ? parts.join(" · ") : "读取或解码失败"}`;
}
