import { ArrowRight, Info } from "lucide-react";
import { taskLabel } from "@/lib/taskGate";
import { useUiStore, type View } from "@/stores/ui";

function targetViewForTask(task: string): View | null {
  if (task.startsWith("ai_") || task.startsWith("organize_")) return "ai";
  if (task.startsWith("dups_")) return "duplicates";
  if (task.startsWith("import_")) return "import";
  if (task.startsWith("trash_")) return "trash";
  if (task === "scan_library" || task.startsWith("ops_")) return "library";
  return null;
}

/**
 * Visible inline explanation shown whenever a page's actions are temporarily
 * disabled by another running background task (via `taskGate`). Replaces
 * silent disabled buttons with clear guidance and a quick jump back to the
 * active task's page.
 */
export default function TaskBlockedBanner({
  activeTask,
  blocked,
  actionHint,
  currentView,
}: {
  activeTask: string | null;
  blocked: string | null;
  actionHint: string;
  currentView?: View;
}) {
  const setView = useUiStore((s) => s.setView);
  if (!activeTask || !blocked) return null;

  const target = targetViewForTask(activeTask);
  const canJump = target !== null && target !== currentView;

  return (
    <div
      role="status"
      data-testid="task-blocked-banner"
      className="flex flex-wrap items-center gap-2 border-b border-[var(--warning)]/40 bg-[var(--warning)]/10 px-4 py-2 text-xs text-[var(--warning)]"
    >
      <Info size={14} className="shrink-0" />
      <span className="min-w-0 flex-1 leading-relaxed">
        当前正在执行「<strong>{taskLabel(activeTask)}</strong>」，{actionHint}
        已暂时置灰以防文件与索引冲突；任务完成后会自动恢复，或可前往查看进度与暂停。
      </span>
      {canJump && (
        <button
          type="button"
          onClick={() => setView(target)}
          className="flex shrink-0 items-center gap-1 rounded-md border border-[var(--warning)]/50 bg-[var(--bg-panel)] px-2.5 py-1 text-xs font-medium text-[var(--text)] hover:bg-[var(--bg-hover)]"
        >
          前往查看进度
          <ArrowRight size={12} />
        </button>
      )}
    </div>
  );
}
