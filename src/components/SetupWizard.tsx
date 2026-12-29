import { useEffect, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import {
  CheckCircle2,
  FolderOpen,
  Monitor,
  Moon,
  Sun,
  X,
} from "lucide-react";
import { scanLibrary, setSetting, type ScanStats } from "@/lib/ipc";
import { fmtCount } from "@/lib/format";
import { useGalleryStore } from "@/features/gallery/galleryStore";
import { useThemeStore, type Theme } from "@/stores/theme";
import { useUiStore } from "@/stores/ui";

const DISMISS_KEY = "aiimage.setup_dismissed";

function markDismissed() {
  try {
    localStorage.setItem(DISMISS_KEY, "1");
  } catch {
    // ignore
  }
}

/** Minimal first-run wizard: pick + scan a library root, optional AI model
 * directory, and theme. Can be skipped (all steps remain available later). */
export default function SetupWizard({ onClose }: { onClose: () => void }) {
  const [root, setRoot] = useState<string | null>(null);
  const [scanning, setScanning] = useState(false);
  const [stats, setStats] = useState<ScanStats | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [modelsDir, setModelsDir] = useState("");
  const [modelsSaved, setModelsSaved] = useState(false);
  const job = useUiStore((s) => s.job);
  const { theme, setTheme } = useThemeStore();

  const close = () => {
    markDismissed();
    onClose();
  };

  const pickAndScan = async () => {
    setError(null);
    try {
      const dir = await open({ directory: true, title: "选择图库根目录" });
      if (!dir) return;
      setRoot(dir as string);
      setScanning(true);
      setStats(null);
      const st = await scanLibrary(dir as string);
      setStats(st);
      await useGalleryStore.getState().load();
    } catch (e) {
      setError(String(e));
    } finally {
      setScanning(false);
    }
  };

  const saveModels = async () => {
    setError(null);
    try {
      await setSetting("ai_models_dir", modelsDir.trim());
      setModelsSaved(true);
    } catch (e) {
      setError(String(e));
    }
  };

  const scanJob = job && job.kind === "scan" && !job.finished ? job : null;

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        close();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [onClose]);

  return (
    <div
      role="dialog"
      aria-modal="true"
      aria-label="首次使用向导"
      className="fixed inset-0 z-[70] flex items-center justify-center bg-black/65 p-4"
    >
      <div className="flex max-h-[90vh] w-[560px] flex-col overflow-hidden rounded-2xl border border-[var(--border)] bg-[var(--bg-panel)] shadow-[var(--shadow)]">
        <div className="flex items-center gap-2 border-b border-[var(--border)] px-5 py-4">
          <div className="flex h-9 w-9 items-center justify-center rounded-lg bg-[var(--accent-soft)] text-[var(--accent)]">
            <FolderOpen size={18} />
          </div>
          <div className="min-w-0">
            <h2 className="text-base font-semibold">欢迎使用 AI 图管家 · 公开版</h2>
            <p className="text-xs text-[var(--text-faint)]">
              三步完成初始设置，之后都可以在设置页修改。
            </p>
          </div>
          <button
            onClick={close}
            className="ml-auto text-[var(--text-faint)] hover:text-[var(--text)]"
            title="关闭"
          >
            <X size={18} />
          </button>
        </div>

        <div className="flex-1 space-y-4 overflow-auto px-5 py-4 text-sm">
          {/* Step 1 */}
          <section className="rounded-xl border border-[var(--border)] bg-[var(--bg-elevated)] p-3">
            <div className="mb-1 text-xs font-semibold text-[var(--text-muted)]">
              ① 图库根目录（必需）
            </div>
            {!root && (
              <p className="mb-2 text-xs text-[var(--text-faint)]">
                选择一个图库文件夹（一级文件夹即人物）。扫描只读索引文件，不移动图片；
                以 <code>_</code> 开头的目录会被保留、不参与索引。
              </p>
            )}
            {root && (
              <p
                className="mb-2 break-all text-xs text-[var(--text-muted)]"
                title={root}
              >
                已选择：{root}
              </p>
            )}
            {scanning && (
              <div className="mb-2 flex items-center gap-2 text-xs text-[var(--accent)]">
                <span className="h-3 w-3 animate-spin rounded-full border-2 border-current border-t-transparent" />
                {scanJob
                  ? `${scanJob.message ?? "扫描中…"} ${scanJob.done}/${scanJob.total}`
                  : "扫描中…"}
              </div>
            )}
            {stats && (
              <div className="mb-2 flex items-center gap-1 text-xs text-[var(--success)]">
                <CheckCircle2 size={13} />
                已索引 {fmtCount(stats.count)} 张（新增 {fmtCount(stats.inserted ?? 0)}
                {stats.unchanged ? `，未变 ${fmtCount(stats.unchanged)}` : ""}）
              </div>
            )}
            <button
              onClick={() => void pickAndScan()}
              disabled={scanning}
              className="flex items-center gap-1.5 rounded-md bg-[var(--accent-solid)] px-3 py-1.5 text-sm font-medium text-white hover:bg-[var(--accent-solid-hover)] disabled:opacity-50"
            >
              <FolderOpen size={14} />
              {root ? "重新选择并扫描" : "选择图库文件夹并扫描"}
            </button>
          </section>

          {/* Step 2 */}
          <section className="rounded-xl border border-[var(--border)] bg-[var(--bg-elevated)] p-3">
            <div className="mb-1 text-xs font-semibold text-[var(--text-muted)]">
              ② AI 组件（可选）
            </div>
            <p className="mb-2 text-xs text-[var(--text-faint)]">
              人脸模型目录（含 face_detect_best_s.onnx 与 insight_w600k_r50.onnx）。
              可留空。基础图库无需模型。要启用识图，请按 MODELS.md 手动安装可选 AI 组件并选择有权使用的本地模型。
            </p>
            <div className="flex items-center gap-2">
              <input
                value={modelsDir}
                onChange={(e) => {
                  setModelsDir(e.target.value);
                  setModelsSaved(false);
                }}
                placeholder="默认模型目录（可留空）"
                className="min-w-0 flex-1 rounded-md border border-[var(--border)] bg-[var(--bg-hover)] px-2 py-1.5 text-xs"
              />
              <button
                onClick={() => void saveModels()}
                className="shrink-0 rounded-md border border-[var(--border)] px-3 py-1.5 text-xs text-[var(--text-muted)] hover:bg-[var(--bg-hover)]"
              >
                {modelsSaved ? "已保存" : "保存"}
              </button>
            </div>
          </section>

          {/* Step 3 */}
          <section className="rounded-xl border border-[var(--border)] bg-[var(--bg-elevated)] p-3">
            <div className="mb-2 text-xs font-semibold text-[var(--text-muted)]">
              ③ 外观
            </div>
            <div className="flex gap-2">
              {(
                [
                  ["dark", "深色", <Moon key="m" size={13} />],
                  ["light", "浅色", <Sun key="s" size={13} />],
                  ["system", "跟随系统", <Monitor key="t" size={13} />],
                ] as [Theme, string, React.ReactNode][]
              ).map(([value, label, icon]) => (
                <button
                  key={value}
                  onClick={() => setTheme(value)}
                  className={`flex h-8 items-center gap-1.5 rounded-md border px-3 text-xs ${
                    theme === value
                      ? "border-[var(--accent)] bg-[var(--accent-soft)] text-[var(--accent)]"
                      : "border-[var(--border)] text-[var(--text-muted)] hover:bg-[var(--bg-hover)]"
                  }`}
                >
                  {icon}
                  {label}
                </button>
              ))}
            </div>
          </section>

          {error && (
            <p className="break-words rounded-md border border-[var(--danger)] px-3 py-2 text-xs text-[var(--danger)]">
              {error}
            </p>
          )}
        </div>

        <div className="flex items-center justify-between gap-2 border-t border-[var(--border)] px-5 py-3">
          <button
            onClick={close}
            className="rounded-md px-3 py-1.5 text-sm text-[var(--text-muted)] hover:bg-[var(--bg-hover)]"
          >
            稍后再说
          </button>
          <button
            onClick={close}
            disabled={scanning}
            className="rounded-md bg-[var(--accent-solid)] px-4 py-1.5 text-sm font-medium text-white hover:bg-[var(--accent-solid-hover)] disabled:opacity-50"
          >
            完成，开始使用
          </button>
        </div>
      </div>
    </div>
  );
}
