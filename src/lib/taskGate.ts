import { create } from "zustand";

type TaskGateState = {
  active: string | null;
};

export const useTaskGate = create<TaskGateState>(() => ({ active: null }));

const ALWAYS_ALLOWED = new Set<string>([
  "ai_feedback_stats",
  "import_preview",
  "ai_latest_runs",
  "ai_status",
  "ai_reference_status",
  "system_text_scale",
  "asset_tags_get",
  "asset_tags_set",
  "assets_list",
  "assets_set_favorite_many",
  "assets_set_rating",
  "assets_set_rating_many",
  "assets_toggle_favorite",
  "characters_detail",
  "characters_list",
  "chars_list",
  "collections_assets",
  "collections_for_asset",
  "collections_list",
  "cover_head_box",
  "dups_list",
  "folders_list",
  "get_setting",
  "get_version",
  "job_cancel",
  "keeps_summary",
  "ops_list",
  "ops_op_items",
  "organize_group_suggestions",
  "organize_groups",
  "organize_list",
  "organize_review",
  "organize_state",
  "reveal_in_explorer",
  "reveal_asset",
  "screening_draft_clear",
  "screening_draft_load",
  "screening_draft_save",
  "screening_drafts_summary",
  "setup_state",
  "system_info",
  "tags_list",
  "trash_list",
]);

const MANUAL_REVIEW = new Set<string>([
  "organize_confirm",
  "organize_group_create",
  "organize_group_add",
  "organize_group_unlock",
  "organize_group_update",
  "organize_group_archive",
  "organize_defer",
  "organize_exclude",
  "organize_reject",
  "organize_undefer",
]);

const ORGANIZE_AI = "organize_run_ai";

const LABELS = new Map<string, string>([
  ["ai_build_reference", "构建人物参照"],
  ["ai_calibrate", "校准 AI 识图"],
  ["ai_cluster", "AI 人物分组"],
  ["ai_feedback_add", "提交 AI 反馈"],
  ["ai_feedback_stats", "读取 AI 反馈统计"],
  ["ai_identify", "AI 识图"],
  ["ai_latest_runs", "读取最近 AI 运行记录"],
  ["ai_reference_status", "检查人物参照"],
  ["system_text_scale", "读取系统文字大小"],
  ["ai_status", "读取 AI 状态"],
  ["asset_tags_get", "读取资源标签"],
  ["asset_tags_set", "保存资源标签"],
  ["assets_list", "读取资源列表"],
  ["assets_set_favorite_many", "批量设置收藏"],
  ["assets_set_rating", "设置评分"],
  ["assets_set_rating_many", "批量设置评分"],
  ["assets_toggle_favorite", "切换收藏"],
  ["cache_clear", "清理缓存"],
  ["characters_create", "创建人物"],
  ["characters_delete", "删除人物"],
  ["characters_detail", "读取人物详情"],
  ["characters_list", "读取人物列表"],
  ["characters_merge", "合并人物"],
  ["characters_rename", "重命名人物"],
  ["characters_set_cover", "设置人物封面"],
  ["characters_undo", "撤销人物操作"],
  ["characters_update", "更新人物"],
  ["chars_list", "读取人物列表"],
  ["collections_assets", "读取合集资源"],
  ["collections_create", "创建合集"],
  ["collections_create_manual", "创建手动收藏集"],
  ["collections_delete", "删除合集"],
  ["collections_for_asset", "读取图片所属收藏集"],
  ["collections_list", "读取合集列表"],
  ["collections_manual_add_assets", "加入手动收藏集"],
  ["collections_manual_remove_assets", "移出手动收藏集"],
  ["collections_rename_manual", "重命名手动收藏集"],
  ["cover_head_box", "自动头部构图检测"],
  ["db_backup", "备份数据库"],
  ["dups_detect", "检测重复图像"],
  ["dups_list", "读取重复项列表"],
  ["dups_process", "执行重复项处理"],
  ["dups_set_ignored", "忽略重复项"],
  ["dups_set_keeper", "设置重复项保留项"],
  ["folders_list", "读取文件夹列表"],
  ["get_setting", "读取设置"],
  ["get_version", "读取版本信息"],
  ["import_preview", "预览导入"],
  ["import_run", "导入图像"],
  ["import_undo", "撤销导入"],
  ["job_cancel", "取消后台任务"],
  ["keeps_confirm", "确认普通保留"],
  ["keeps_revoke", "取消普通保留"],
  ["keeps_summary", "读取保留统计"],
  ["ops_assign", "指派操作"],
  ["ops_list", "读取操作列表"],
  ["ops_op_items", "读取操作明细"],
  ["ops_redo", "重做操作"],
  ["ops_redo_latest", "重做最近操作"],
  ["ops_undo", "撤销操作"],
  ["ops_undo_latest", "撤销最近操作"],
  ["organize_confirm", "确认整理"],
  ["organize_defer", "暂缓整理"],
  ["organize_exclude", "排除整理项"],
  ["organize_group_add", "添加整理分组项"],
  ["organize_group_archive", "归档整理分组"],
  ["organize_group_create", "创建整理分组"],
  ["organize_group_suggestions", "读取整理分组建议"],
  ["organize_group_unlock", "解锁整理分组"],
  ["organize_group_update", "更新整理分组"],
  ["organize_groups", "读取整理分组"],
  ["organize_list", "读取整理列表"],
  ["organize_reject", "拒绝整理建议"],
  ["organize_restore_docs", "恢复整理记录"],
  ["organize_retry_conflict", "重试整理冲突"],
  ["organize_retry_docs", "重试整理记录"],
  ["organize_retry_feedback", "重试整理反馈"],
  ["organize_review", "读取整理复核"],
  ["organize_run_ai", "整理 AI"],
  ["organize_start", "新建整理轮次"],
  ["organize_state", "读取整理状态"],
  ["organize_undefer", "取消暂缓整理"],
  ["reveal_in_explorer", "在文件资源管理器中定位图像"],
  ["scan_library", "扫描图库"],
  ["screening_draft_clear", "清空筛图断点"],
  ["screening_draft_load", "读取筛图断点"],
  ["screening_draft_save", "保存筛图断点"],
  ["screening_drafts_summary", "读取筛图断点摘要"],
  ["set_setting", "保存设置"],
  ["setup_state", "读取初始化状态"],
  ["system_info", "读取系统信息"],
  ["tags_list", "读取标签列表"],
  ["trash_assets", "移入回收站"],
  ["trash_empty", "清空回收站"],
  ["trash_list", "读取回收站列表"],
  ["trash_purge", "彻底清理回收站"],
  ["trash_restore", "从回收站恢复"],
]);

export function taskLabel(command: string): string {
  return LABELS.get(command) ?? "后台任务";
}

function conflictMessage(command: string, active: string): string {
  return `无法执行“${taskLabel(command)}”：“${taskLabel(active)}”正在进行，请等待完成或取消再试。`;
}

export function blockedReason(
  command: string,
  active: string | null,
): string | null {

  if (active === null || ALWAYS_ALLOWED.has(command)) {
    return null;
  }
  if (MANUAL_REVIEW.has(command) && active === ORGANIZE_AI) {
    return null;
  }
  return conflictMessage(command, active);
}

type LockOwner = {
  command: string;
  token: number;
};

let primaryOwner: LockOwner | null = null;
let reviewOwner: LockOwner | null = null;
let nextToken = 1;
let series: { command: string; started: boolean; busy: boolean } | null = null;

function syncActive(): void {
  const active = reviewOwner?.command ?? primaryOwner?.command ?? null;
  if (useTaskGate.getState().active !== active) {
    useTaskGate.setState({ active });
  }
}

export async function runSeries<T>(
  command: string,
  work: () => Promise<T>,
): Promise<T> {
  if (series) throw new Error(conflictMessage(command, series.command));
  const entry = { command, started: false, busy: false };
  series = entry;
  try {
    return await runGuarded(command, async () => {
      entry.started = true;
      try {
        return await work();
      } finally {
        entry.started = false;
        entry.busy = false;
      }
    });
  } finally {
    if (series === entry) series = null;
  }
}

export async function runGuarded<T>(
  command: string,
  work: () => Promise<T>,
): Promise<T> {
  if (series?.started && series.command === command) {
    if (series.busy) throw new Error(conflictMessage(command, command));
    const owner = series;
    owner.busy = true;
    try {
      return await work();
    } finally {
      owner.busy = false;
    }
  }
  if (ALWAYS_ALLOWED.has(command)) {
    return work();
  }

  const token = nextToken++;

  if (
    MANUAL_REVIEW.has(command) &&
    primaryOwner?.command === ORGANIZE_AI &&
    reviewOwner === null
  ) {
    reviewOwner = { command, token };
    syncActive();
    try {
      return await work();
    } finally {
      if (reviewOwner?.token === token) {
        reviewOwner = null;
        syncActive();
      }
    }
  }

  const blockingOwner = reviewOwner ?? primaryOwner;
  if (blockingOwner !== null) {
    throw new Error(
      blockedReason(command, blockingOwner.command) ??
        conflictMessage(command, blockingOwner.command),
    );
  }

  primaryOwner = { command, token };
  syncActive();
  try {
    return await work();
  } finally {
    if (primaryOwner?.token === token) {
      primaryOwner = null;
      syncActive();
    }
  }
}
