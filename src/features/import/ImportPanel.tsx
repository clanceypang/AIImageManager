import { useEffect } from "react";
import { FolderOpen, Import as ImportIcon, RotateCcw } from "lucide-react";
import { open } from "@tauri-apps/plugin-dialog";
import CharacterPicker from "@/components/CharacterPicker";
import { fmtCount } from "@/lib/format";
import { useImportStore } from "./importStore";
import { useTaskGate, blockedReason } from "@/lib/taskGate";
import TaskBlockedBanner from "@/components/TaskBlockedBanner";

export default function ImportPanel() {
  const active = useTaskGate((s) => s.active);
  const runImportBlocked = blockedReason("import_run", active);
  const undoBlocked = blockedReason("import_undo", active);
  const {
    source,
    targetChar,
    copy,
    chars,
    preview,
    previewing,
    previewError,
    result,
    loading,
    error,
    load,
    setSource,
    setTargetChar,
    setCopy,
    runPreview,
    runImport,
    undo,
  } = useImportStore();

  useEffect(() => {
    void load();
  }, [load]);

  const pickSource = async () => {
    const dir = await open({ directory: true, title: "选择要导入的文件夹" });
    if (dir) await setSource(dir as string);
  };

  return (
    <div className="flex h-full flex-col">
      {/* Toolbar */}
      <div className="flex flex-wrap items-center gap-2 border-b border-[var(--border)] bg-[var(--bg-panel)] px-4 py-2">
        <button
          onClick={pickSource}
          disabled={loading}
          className="flex items-center gap-1 rounded-md bg-[var(--accent-solid)] px-3 py-1.5 text-sm font-medium text-white hover:bg-[var(--accent-solid-hover)] disabled:opacity-50"
        >
          <FolderOpen size={15} />
          选择源文件夹
        </button>

        <div className="flex items-center gap-1 text-xs text-[var(--text-muted)]">
          导入到
          <CharacterPicker chars={chars} value={targetChar} allowCreate={false}
            placeholder="未命名（待 AI 识别）" ariaLabel="导入目标人物"
            disabled={loading} onChange={(name) => void setTargetChar(name)} />
          {targetChar && <button disabled={loading} onClick={() => void setTargetChar("")}>恢复未命名</button>}
        </div>

        <label className="flex items-center gap-1 text-xs text-[var(--text-muted)]">
          <input
            type="checkbox"
            checked={copy}
            onChange={(e) => setCopy(e.target.checked)}
            disabled={loading}
          />
          保留源文件（复制）
        </label>

        <button
          onClick={() => void runImport()}
          disabled={loading || previewing || !preview || preview.new === 0 || runImportBlocked !== null}
          title={runImportBlocked ?? undefined}
          className="ml-auto flex items-center gap-1 rounded-md border border-[var(--border)] px-3 py-1.5 text-sm text-[var(--text-muted)] hover:bg-[var(--bg-hover)] disabled:cursor-not-allowed disabled:opacity-50"
        >
          <ImportIcon size={15} />
          开始导入{preview ? `（${fmtCount(preview.new)}）` : ""}
        </button>
      </div>

      <TaskBlockedBanner
        activeTask={active}
        blocked={runImportBlocked ?? undoBlocked}
        actionHint="开始导入与撤销按钮"
        currentView="import"
      />

      {error && (
        <div className="border-b border-[var(--danger)] bg-[var(--bg-panel)] px-4 py-2 text-sm text-[var(--danger)]">
          {error}
        </div>
      )}

      {/* Body */}
      <div className="flex-1 overflow-auto p-4">
        {!source ? (
          <EmptyState onPick={pickSource} />
        ) : result ? (
          <div className="mx-auto max-w-lg rounded-xl border border-[var(--border)] bg-[var(--bg-panel)] p-6 text-center">
            <p className="text-lg font-medium">
              {result.cancelled ? "导入已取消" : "导入完成"}
            </p>
            <p className="mt-2 text-sm text-[var(--text-muted)]">
              {result.cancelled ? "已导入" : "成功导入"}{" "}
              <b>{fmtCount(result.imported)}</b> 张，跳过重复{" "}
              <b>{fmtCount(result.skipped_dup)}</b> 张
              {result.failed ? (
                <>
                  ，<b>{fmtCount(result.failed)}</b> 张未导入
                </>
              ) : null}
              。
            </p>
            {result.cancelled && (
              <p className="mt-1 text-xs text-[var(--warning)]">
                任务被取消，剩余图片仍在源文件夹中；可撤销本次已导入的部分。
              </p>
            )}
            {result.op_id && result.imported > 0 && (
              <button
                onClick={() => void undo()}
                disabled={loading || undoBlocked !== null}
                title={undoBlocked ?? undefined}
                className="mx-auto mt-4 inline-flex items-center gap-1 rounded-md border border-[var(--border)] px-3 py-1.5 text-sm hover:bg-[var(--bg-hover)] disabled:cursor-not-allowed disabled:opacity-50"
              >
                <RotateCcw size={15} />
                撤销本次导入
              </button>
            )}
          </div>
        ) : previewError ? (
          <div className="mx-auto max-w-lg rounded-xl border border-[var(--border)] bg-[var(--bg-panel)] p-6 text-center">
            <p className="text-sm font-medium text-[var(--danger)]">
              预览失败
            </p>
            <p className="mt-2 break-words text-sm text-[var(--text-muted)]">
              {previewError}
            </p>
            <button
              onClick={() => void runPreview()}
              disabled={previewing}
              className="mt-4 rounded-md border border-[var(--border)] px-3 py-1.5 text-sm hover:bg-[var(--bg-hover)] disabled:opacity-50"
            >
              {previewing ? "正在重试…" : "重试预览"}
            </button>
          </div>
        ) : preview ? (
          <div className="flex flex-col gap-3">
            <div className="grid grid-cols-3 gap-3">
              <Stat label="图片总数" value={preview.total} />
              <Stat label="新增" value={preview.new} accent />
              <Stat label="重复（跳过）" value={preview.duplicate} />
            </div>
            <div className="text-xs text-[var(--text-faint)]">
              源：{source}
            </div>
            <section className="rounded-xl border border-[var(--border)] bg-[var(--bg-panel)] p-3">
              <h3 className="mb-2 text-sm font-medium">预览（前 100 个）</h3>
              <table className="w-full text-left text-xs">
                <thead className="text-[var(--text-faint)]">
                  <tr>
                    <th className="py-1">文件名</th>
                    <th className="py-1">状态</th>
                  </tr>
                </thead>
                <tbody>
                  {preview.files.map((f) => (
                    <tr key={f.source} className="border-t border-[var(--border)]">
                      <td className="py-1">{f.filename}</td>
                      <td
                        className={`py-1 ${
                          f.duplicate
                            ? "text-[var(--warning)]"
                            : "text-[var(--success)]"
                        }`}
                      >
                        {f.duplicate ? "重复，将跳过" : "新增"}
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </section>
          </div>
        ) : (
          <p className="text-sm text-[var(--text-muted)]">正在预览…</p>
        )}
      </div>
    </div>
  );
}

function Stat({
  label,
  value,
  accent,
}: {
  label: string;
  value: number;
  accent?: boolean;
}) {
  return (
    <div className="rounded-xl border border-[var(--border)] bg-[var(--bg-panel)] p-4">
      <div className="text-xs text-[var(--text-faint)]">{label}</div>
      <div
        className={`mt-1 text-2xl font-semibold ${
          accent ? "text-[var(--accent)]" : ""
        }`}
      >
        {fmtCount(value)}
      </div>
    </div>
  );
}

function EmptyState({ onPick }: { onPick: () => void }) {
  return (
    <div className="flex h-full flex-col items-center justify-center gap-3 text-center">
      <div className="flex h-14 w-14 items-center justify-center rounded-xl bg-[var(--accent-soft)] text-[var(--accent)]">
        <ImportIcon size={26} />
      </div>
      <div>
        <p className="font-medium">导入图片</p>
        <p className="mt-1 text-sm text-[var(--text-muted)]">
          选择一个文件夹，预览去重结果后导入；默认复制，源文件不动。
        </p>
      </div>
      <button
        onClick={onPick}
        className="mt-1 flex items-center gap-1 rounded-md bg-[var(--accent-solid)] px-3 py-1.5 text-sm font-medium text-white hover:bg-[var(--accent-solid-hover)]"
      >
        <FolderOpen size={15} />
        选择源文件夹
      </button>
    </div>
  );
}
