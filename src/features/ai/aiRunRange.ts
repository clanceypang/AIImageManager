import type { AssetDto } from "@/lib/ipc";

export type AiModeKey = "identify" | "cluster" | "calibrate";

/** Mode names by purpose (batch 2). Internal mode keys stay unchanged. */
export const AI_MODE_META: Record<
  AiModeKey,
  { label: string; description: string }
> = {
  identify: {
    label: "识别已有角色",
    description:
      "根据当前可用的人物参照为图片推荐已有角色；需要可用参照，否则无法运行（请先前往「人物参照」构建或更新）。需先勾选图片或明确选择处理范围，不会默认扫描全库。",
  },
  cluster: {
    label: "未知角色分组",
    description:
      "只处理「未命名」图片，无需人物参照；勾选里混有已归类图片时会自动跳过。分组沿用现有算法，逐组核对并由你确认后才会移动图片。",
  },
  calibrate: {
    label: "识别准确度评估",
    description:
      "使用当前图库已归类人物文件夹样本做留一评测，忽略图片池勾选/范围；只评测，不移动、不归档，也不会自动应用建议阈值。",
  },
};

export const CALIBRATION_MAX_PER_CHAR = 24;

export interface ExplicitRangeOption {
  key: "unnamed" | "pool";
  label: string;
  count: number;
  detail?: string;
}

export interface RunRangeInput {
  mode: AiModeKey;
  assets: AssetDto[];
  selectedIds: number[];
  explicitRange: "unnamed" | "pool" | null;
  rejected: Record<number, string[]>;
  scope: "unnamed" | "all" | "folder";
  scopeFolder: string | null;
  referenceState: "ready" | "stale" | "missing" | null;
  referenceUsable: boolean;
}

export interface RunRangeResult {
  ids: number[];
  source: "selected" | "explicit" | "none";
  selectedCount: number;
  unnamedSelected: number;
  assignedSelected: number;
  skippedAssigned: number;
  skippedRejected: number;
  poolEffectiveCount: number;
  unnamedEffectiveCount: number;
  unnamedPoolCount: number;
  assignedPoolCount: number;
  options: ExplicitRangeOption[];
  summary: string;
  blockCode: "reference" | "no-range" | "too-few" | "empty" | null;
  blockReason: string | null;
  referenceBlocked: boolean;
  referenceNote: string | null;
  runnable: boolean;
  runLabel: string;
}

export function isUnnamedFolder(folder: string | null | undefined): boolean {
  return folder === "未命名";
}

function breakdown(assetsById: Map<number, AssetDto>, ids: number[]) {
  let unnamed = 0;
  let assigned = 0;
  for (const id of ids) {
    const a = assetsById.get(id);
    if (!a) continue;
    if (isUnnamedFolder(a.folder)) unnamed += 1;
    else assigned += 1;
  }
  return { unnamed, assigned };
}

export function computeRunRange(input: RunRangeInput): RunRangeResult {
  const { mode, assets, selectedIds, explicitRange, rejected } = input;
  const assetsById = new Map(assets.map((a) => [a.id, a] as const));
  const unnamedAssets = assets.filter((a) => isUnnamedFolder(a.folder));
  const unnamedEffective = unnamedAssets.filter(
    (a) => !(rejected[a.id]?.length > 0),
  );
  const poolEffective = assets.filter((a) => !(rejected[a.id]?.length > 0));
  const skippedRejectedUnnamed = unnamedAssets.length - unnamedEffective.length;
  const skippedRejectedPool = assets.length - poolEffective.length;
  const assignedPoolCount = assets.length - unnamedAssets.length;

  const options: ExplicitRangeOption[] = [];
  if (unnamedEffective.length > 0) {
    options.push({
      key: "unnamed",
      label: `未命名全部（${unnamedEffective.length} 张）`,
      count: unnamedEffective.length,
      ...(skippedRejectedUnnamed > 0
        ? { detail: `已排除已拒绝 ${skippedRejectedUnnamed} 张` }
        : {}),
    });
  }
  if (mode === "identify") {
    const folderScopeIsUnnamed =
      input.scope === "folder" && isUnnamedFolder(input.scopeFolder);
    if (input.scope !== "unnamed" && !folderScopeIsUnnamed && poolEffective.length > 0) {
      if (
        input.scope === "all" ||
        poolEffective.length !== unnamedEffective.length
      ) {
        options.push({
          key: "pool",
          label:
            input.scope === "all"
              ? `全部范围（${poolEffective.length} 张）`
              : `当前人物「${input.scopeFolder ?? ""}」（${poolEffective.length} 张）`,
          count: poolEffective.length,
          ...(skippedRejectedPool > 0
            ? { detail: `已排除已拒绝 ${skippedRejectedPool} 张` }
            : {}),
        });
      }
    }
  }

  const selectedValid = selectedIds
    .filter((id) => assetsById.has(id))
    .filter((id, index, arr) => arr.indexOf(id) === index);

  let ids: number[] = [];
  let source: "selected" | "explicit" | "none" = "none";
  let skippedAssigned = 0;
  let skippedRejected = 0;

  if (selectedValid.length > 0) {
    source = "selected";
    if (mode === "cluster") {
      ids = selectedValid.filter(
        (id) => isUnnamedFolder(assetsById.get(id)?.folder),
      );
      skippedAssigned = selectedValid.length - ids.length;
    } else {
      ids = selectedValid;
    }
  } else if (explicitRange) {
    const option = options.find((o) => o.key === explicitRange);
    if (option) {
      source = "explicit";
      if (explicitRange === "unnamed") {
        ids = unnamedEffective.map((a) => a.id);
        skippedRejected = skippedRejectedUnnamed;
      } else if (mode === "cluster") {
        ids = unnamedEffective.map((a) => a.id);
        skippedRejected = skippedRejectedUnnamed;
      } else {
        ids = poolEffective.map((a) => a.id);
        skippedRejected = skippedRejectedPool;
      }
    }
  }

  const { unnamed: unnamedSelected, assigned: assignedSelected } = breakdown(
    assetsById,
    ids,
  );

  const referenceBlocked =
    mode === "identify" && !input.referenceUsable;
  let referenceNote: string | null = null;
  if (
    mode === "identify" &&
    !referenceBlocked &&
    input.referenceState === "stale"
  ) {
    referenceNote =
      "当前沿用已过期的旧人物参照（可用）；新加或变动抽样的人物暂未纳入最新参照，可前往「人物参照」更新。";
  }

  let blockCode: RunRangeResult["blockCode"] = null;
  let blockReason: string | null = null;
  if (referenceBlocked) {
    blockCode = "reference";
    blockReason =
      input.referenceState === null
        ? "尚未确认人物参照状态：识别已有角色需要可用的人物参照，请先前往「人物参照」检查或构建；无需参照时可改用「未知角色分组」。"
        : input.referenceState === "missing"
          ? "识别已有角色需要可用的人物参照：当前尚未构建人物参照，请先前往「人物参照」构建；无需参照时可改用「未知角色分组」。"
          : "识别已有角色需要可用的人物参照：当前参照不可用，请前往「人物参照」检查并更新；无需参照时可改用「未知角色分组」。";
  } else if (source === "none") {
    blockCode = "no-range";
    blockReason =
      mode === "cluster"
        ? "请先在图片池勾选未命名图片，或明确点选「未命名全部」后再运行（不会默认扫描全库）。"
        : "请先在图片池勾选图片，或明确点选处理范围后再运行（不会默认扫描全库）。";
  } else if (ids.length === 0) {
    blockCode = "empty";
    blockReason =
      mode === "cluster" && skippedAssigned > 0
        ? `已勾选的 ${selectedValid.length} 张均为已归类角色（已跳过 ${skippedAssigned} 张）；未知角色分组只处理未命名图片，请改选未命名图片或选择「未命名全部」。`
        : "当前所选/范围没有可处理的图片，请调整勾选或处理范围。";
  } else if (mode === "cluster" && ids.length < 2) {
    blockCode = "too-few";
    blockReason = `未知角色分组至少需要 2 张未命名图片（当前 ${ids.length} 张${
      skippedAssigned > 0 ? `，已跳过已归类勾选 ${skippedAssigned} 张` : ""
    }）。`;
  }

  let summary: string;
  if (source === "selected") {
    if (mode === "cluster") {
      summary =
        ids.length === 0
          ? `将处理：0 张（已勾选 ${selectedValid.length} 张均为已归类，全部跳过；未知角色分组只处理未命名图片）`
          : `将处理：所选中的未命名 ${ids.length} 张${
              skippedAssigned > 0 ? `（已跳过已归类勾选 ${skippedAssigned} 张）` : ""
            }`;
    } else {
      summary = `将处理：已勾选 ${ids.length} 张（未命名 ${unnamedSelected} · 已归类 ${assignedSelected}）`;
    }
  } else if (source === "explicit") {
    const opt = options.find((o) => o.key === explicitRange);
    const label = opt?.label.replace(/（.*）$/, "") ?? "所选范围";
    const rejectedNote =
      skippedRejected > 0 ? `（已排除已拒绝 ${skippedRejected} 张）` : "";
    if (mode === "cluster") {
      summary = `将处理：${label} ${ids.length} 张${rejectedNote}${
        assignedPoolCount > 0
          ? ` · 当前池内另有已归类 ${assignedPoolCount} 张不参与`
          : ""
      }`;
    } else if (explicitRange === "unnamed") {
      summary = `将处理：${label} ${ids.length} 张${rejectedNote}`;
    } else {
      summary = `将处理：${label} ${ids.length} 张（未命名 ${unnamedSelected} · 已归类 ${assignedSelected}）${rejectedNote}`;
    }
  } else {
    summary =
      mode === "cluster"
        ? "未选择处理范围：请在图片池勾选未命名图片，或明确点选「未命名全部」（不会默认扫描全库）。"
        : "未选择处理范围：请在图片池勾选图片，或明确点选下方处理范围（不会默认扫描全库）。";
  }

  const runnable =
    !referenceBlocked &&
    (mode === "identify" ? ids.length >= 1 : ids.length >= 2);
  const meta = AI_MODE_META[mode];
  const countLabel =
    source === "none" ? "未选范围" : `${ids.length} 张`;
  const runLabel = `${meta.label}（${countLabel}）`;

  return {
    ids,
    source,
    selectedCount: selectedValid.length,
    unnamedSelected,
    assignedSelected,
    skippedAssigned,
    skippedRejected,
    poolEffectiveCount: mode === "cluster" ? unnamedEffective.length : poolEffective.length,
    unnamedEffectiveCount: unnamedEffective.length,
    unnamedPoolCount: unnamedAssets.length,
    assignedPoolCount,
    options,
    summary,
    blockCode,
    blockReason,
    referenceBlocked,
    referenceNote,
    runnable,
    runLabel,
  };
}

export interface CalibrationRangeSummary {
  chars: number;
  total: number;
  estimated: number;
  text: string;
}

export function calibrationRangeSummary(
  chars: { name: string; count: number }[],
): CalibrationRangeSummary {
  const named = chars.filter(
    (c) =>
      !!c.name &&
      !isUnnamedFolder(c.name) &&
      !c.name.startsWith("_") &&
      Number.isFinite(c.count) &&
      c.count > 0,
  );
  const total = named.reduce((n, c) => n + c.count, 0);
  const estimated = named.reduce(
    (n, c) => n + Math.min(c.count, CALIBRATION_MAX_PER_CHAR),
    0,
  );
  const text = `将评估：当前图库已归类样本（${named.length} 人 · 共 ${total} 张，每人最多 ${CALIBRATION_MAX_PER_CHAR} 张 → 最多评测 ${estimated} 张）· 忽略图片池勾选/范围 · 只读留一评测，不移动/不归档、不自动应用阈值`;
  return { chars: named.length, total, estimated, text };
}
