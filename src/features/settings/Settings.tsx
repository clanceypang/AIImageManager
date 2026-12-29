import { combinedScale, scales, useFontSettings } from "@/stores/textScale";
import { requestConfirm } from "@/components/ConfirmDialog";
import { useEffect, useState } from "react";
import { Database, Eye, EyeOff, HardDrive, Keyboard, Monitor, Moon, Sparkles, Sun, Trash2 } from "lucide-react";
import {
  cacheClear,
  dbBackup,
  getSetting,
  setSetting,
  systemInfo,
  type SystemInfo,
} from "@/lib/ipc";
import {
  readSpaceAdvance,
  writeSpaceAdvance,
} from "@/features/characters/screeningIpc";
import { useThemeStore } from "@/stores/theme";
import { useUiStore } from "@/stores/ui";
import { fmtCount } from "@/lib/format";
import ModelManager from "./ModelManager";

function formatBytes(n: number): string {
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`;
  if (n < 1024 * 1024 * 1024) return `${(n / (1024 * 1024)).toFixed(1)} MB`;
  return `${(n / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}

export default function Settings() {
  const { app, system, setApp } = useFontSettings();
  const { theme, setTheme } = useThemeStore();
  const { privacy, togglePrivacy } = useUiStore();
  const [info, setInfo] = useState<SystemInfo | null>(null);
  const [confirmOn, setConfirmOn] = useState(true);
  const [threshold, setThreshold] = useState(3);
  const [thresholdDraft, setThresholdDraft] = useState("3");
  const [modelsDir, setModelsDir] = useState("");
  const [spaceAdvance, setSpaceAdvance] = useState(true);
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState<string | null>(null);

  const load = async () => {
    try {
      const [i, on, th, md, advance] = await Promise.all([
        systemInfo(),
        getSetting("batch_confirm_on"),
        getSetting("batch_confirm_threshold"),
        getSetting("ai_models_dir"),
        readSpaceAdvance().catch(() => true),
      ]);
      setInfo(i);
      setConfirmOn(on !== "0");
      const parsed = th ? Math.max(2, Number(th) || 3) : 3;
      setThreshold(parsed);
      setThresholdDraft(String(parsed));
      setModelsDir(md ?? "");
      setSpaceAdvance(advance !== false);
    } catch (e) {
      setMessage(String(e));
    }
  };

  useEffect(() => {
    void load();
  }, []);

  const saveSpaceAdvance = async (on: boolean) => {
    const prev = spaceAdvance;
    setSpaceAdvance(on);
    try {
      await writeSpaceAdvance(on);
      setMessage(
        on
          ? "已开启：空格勾选后自动前进到下一张"
          : "已关闭：空格勾选后停留在当前图片",
      );
    } catch (e) {
      setSpaceAdvance(prev);
      setMessage(`保存失败：${String(e)}`);
    }
  };

  const saveConfirm = async (on: boolean, th: number) => {
    const clamped = Math.min(999, Math.max(2, Math.round(th) || 2));
    setConfirmOn(on);
    setThreshold(clamped);
    setThresholdDraft(String(clamped));
    try {
      await setSetting("batch_confirm_on", on ? "1" : "0");
      await setSetting("batch_confirm_threshold", String(clamped));
    } catch (e) {
      setMessage(String(e));
    }
  };

  const clearCache = async () => {
    if (
      !(await requestConfirm({
        title: "清理缩略图缓存",
        message: "清理缩略图缓存？下次浏览会按需重新生成。",
        confirmLabel: "确认清理",
        danger: true,
      }))
    )
      return;
    setBusy(true);
    try {
      const freed = await cacheClear();
      setMessage(`已清理缩略图缓存，释放 ${formatBytes(freed)}`);
      await load();
    } catch (e) {
      setMessage(String(e));
    }
    setBusy(false);
  };

  const saveModelsDir = async () => {
    setBusy(true);
    try {
      await setSetting("ai_models_dir", modelsDir.trim());
      setMessage(
        modelsDir.trim()
          ? `AI 模型目录已保存：${modelsDir.trim()}`
          : "已清除默认模型目录",
      );
    } catch (e) {
      setMessage(String(e));
    }
    setBusy(false);
  };

  const backup = async () => {
    setBusy(true);
    try {
      const path = await dbBackup();
      setMessage(`数据库已备份到 ${path}`);
    } catch (e) {
      setMessage(String(e));
    }
    setBusy(false);
  };

  return (
    <div className="h-full overflow-auto p-4">
      <div className="settings-layout grid items-start gap-4">
        {message && (
          <div className="col-span-full break-all rounded-lg border border-[var(--border)] bg-[var(--bg-panel)] px-3 py-2 text-xs text-[var(--text-muted)]">
            {message}
          </div>
        )}

        <Section title="外观" icon={<Sun size={15} />}>
          <Row label="主题">
            <div className="flex flex-wrap justify-end gap-1">
              <SegButton active={theme === "dark"} onClick={() => setTheme("dark")}>
                <Moon size={13} /> 深色
              </SegButton>
              <SegButton active={theme === "light"} onClick={() => setTheme("light")}>
                <Sun size={13} /> 浅色
              </SegButton>
              <SegButton active={theme === "system"} onClick={() => setTheme("system")}>
                <Monitor size={13} /> 跟随系统
              </SegButton>
            </div>
          </Row>
          <Row label="应用字号">
            <div className="min-w-0">
              <div className="flex flex-wrap justify-end gap-1">
                {scales.map((value) => (
                  <SegButton key={value} active={app === value} onClick={() => setApp(value)}>{value}%</SegButton>
                ))}
              </div>
              <p className="mt-1 text-right text-xs text-[var(--text-muted)]">
                Windows 文字 {system}% · 实际 {combinedScale(app, system)}%（上限 225%）
              </p>
            </div>
          </Row>
          <Row label="隐私模糊">
            <button
              onClick={togglePrivacy}
              className="flex min-h-7 shrink-0 items-center py-1 gap-1 rounded-md border border-[var(--border)] px-2.5 text-xs text-[var(--text-muted)] hover:bg-[var(--bg-hover)]"
            >
              {privacy ? <Eye size={13} /> : <EyeOff size={13} />}
              {privacy ? "已开启" : "已关闭"}
            </button>
          </Row>
        </Section>

        <Section title="图库与数据" icon={<Database size={15} />}>
          <Row label="数据目录（固定）">
            <span className="min-w-0 select-text break-all text-right text-xs text-[var(--text-faint)]" title={info?.data_dir}>
              {info?.data_dir ?? "…"}
            </span>
          </Row>
          <Row label="数据库（固定）">
            <span className="min-w-0 select-text break-all text-right text-xs text-[var(--text-faint)]" title={info?.db_path}>
              {info?.db_path ?? "…"}（{info ? formatBytes(info.db_size) : "…"}）
            </span>
          </Row>
          <Row label="已索引图片">
            <span className="text-xs text-[var(--text-muted)]">
              {info ? `${fmtCount(info.asset_count)} 张` : "…"}
            </span>
          </Row>
          <Row label="备份">
            <button
              onClick={() => void backup()}
              disabled={busy}
              className="flex min-h-7 shrink-0 items-center py-1 gap-1 rounded-md bg-[var(--accent-solid)] px-3 text-xs font-medium text-white hover:bg-[var(--accent-solid-hover)] disabled:opacity-50"
            >
              备份数据库
            </button>
          </Row>
        </Section>

        <Section title="缓存" icon={<HardDrive size={15} />}>
          <Row label="缩略图缓存">
            <span className="text-xs text-[var(--text-muted)]">
              {info
                ? `${fmtCount(info.thumb_count)} 个文件 · ${formatBytes(info.thumb_size)}`
                : "…"}
            </span>
          </Row>
          <Row label="清理">
            <button
              onClick={() => void clearCache()}
              disabled={busy}
              className="flex min-h-7 shrink-0 items-center py-1 gap-1 rounded-md border border-[var(--danger)] px-3 text-xs text-[var(--danger)] hover:bg-[var(--danger)] hover:text-white disabled:opacity-50"
            >
              <Trash2 size={13} />
              清理缩略图缓存
            </button>
          </Row>
        </Section>

        <Section title="AI 组件" icon={<Sparkles size={15} />}>
          <Row label="模型目录">
            <div className="flex min-w-0 flex-1 items-center gap-1.5">
              <input
                value={modelsDir}
                onChange={(e) => setModelsDir(e.target.value)}
                placeholder="可留空，不自动下载"
                title="内置 ArcFace 使用的模型目录（含 face_detect_best_s.onnx 与 insight_w600k_r50.onnx）"
                className="min-w-0 flex-1 rounded-md border border-[var(--border)] bg-[var(--bg-hover)] px-2 py-1 text-xs"
              />
              <button
                onClick={() => void saveModelsDir()}
                disabled={busy}
                className="flex min-h-7 shrink-0 items-center py-1 gap-1 rounded-md bg-[var(--accent-solid)] px-3 text-xs font-medium text-white hover:bg-[var(--accent-solid-hover)] disabled:opacity-50"
              >
                保存
              </button>
            </div>
          </Row>
          <Row label="说明">
            <span className="max-w-[42em] text-right text-[11px] text-[var(--text-faint)]">
              此目录用于内置默认 ArcFace（向后兼容旧设置）；修改后新的 AI 调用会重新定位边车与模型。
              基础图库无需 AI。请从项目发行页手动下载 AI 运行组件并解压到程序旁，按 MODELS.md 配置授权模型。InsightFace 官方预训练权重仅限非商业研究。
            </span>
          </Row>
        </Section>

        <Section title="AI 模型管理" icon={<Sparkles size={15} />}>
          <ModelManager />
        </Section>

        <Section title="批量操作确认">
          <Row label="启用确认">
            <input
              type="checkbox"
              checked={confirmOn}
              onChange={(e) => void saveConfirm(e.target.checked, threshold)}
            />
          </Row>
          <Row label="张数阈值">
            <input
              type="number"
              min={2}
              max={999}
              value={thresholdDraft}
              disabled={!confirmOn}
              onChange={(e) => setThresholdDraft(e.target.value)}
              onBlur={() =>
                void saveConfirm(confirmOn, Number(thresholdDraft) || threshold)
              }
              onKeyDown={(e) => {
                if (e.key === "Enter") {
                  e.preventDefault();
                  (e.target as HTMLInputElement).blur();
                }
              }}
              className="w-20 rounded-md border border-[var(--border)] bg-[var(--bg-hover)] px-2 py-1 text-xs disabled:opacity-50"
            />
          </Row>
        </Section>

        <Section title="人物筛图" icon={<Keyboard size={15} />}>
          <Row label="空格勾选后自动前进">
            <label className="flex cursor-pointer items-center gap-2 text-xs text-[var(--text-muted)]">
              <input
                type="checkbox"
                checked={spaceAdvance}
                onChange={(e) => void saveSpaceAdvance(e.target.checked)}
              />
              {spaceAdvance ? "已开启" : "已关闭"}
            </label>
          </Row>
          <Row label="说明">
            <span className="max-w-[42em] text-right text-[11px] text-[var(--text-faint)]">
              开启后，在人物筛图（含全屏）按空格勾选或取消当前图片后自动前进到下一张；关闭后停留在当前图片。默认开启。
            </span>
          </Row>
        </Section>

        <Section title="关于">
          <Row label="版本">
            <span className="font-[var(--font-num)] text-xs text-[var(--text-muted)]">
              v{info?.version ?? "…"}
            </span>
          </Row>
          <p className="px-3 pb-3 text-xs text-[var(--text-faint)]">
            全程本地运行，不上传图片/路径/特征。所有写操作可撤销。
          </p>
        </Section>
      </div>
    </div>
  );
}

function Section({
  title,
  icon,
  children,
}: {
  title: string;
  icon?: React.ReactNode;
  children: React.ReactNode;
}) {
  return (
    <section className="overflow-hidden rounded-xl border border-[var(--border)] bg-[var(--bg-panel)]">
      <header className="flex items-center gap-1.5 border-b border-[var(--border)] px-3.5 py-2 text-xs font-semibold text-[var(--text-muted)]">
        {icon}
        {title}
      </header>
      <div className="divide-y divide-[var(--border)]">{children}</div>
    </section>
  );
}

function Row({ label, children }: { label: string; children: React.ReactNode }) {
  return (
    <div className="flex items-center justify-between gap-3 px-3.5 py-2.5">
      <span className="shrink-0 text-sm text-[var(--text-muted)]">{label}</span>
      {children}
    </div>
  );
}

function SegButton({
  active,
  onClick,
  children,
}: {
  active: boolean;
  onClick: () => void;
  children: React.ReactNode;
}) {
  return (
    <button
      onClick={onClick}
      aria-pressed={active}
      className={`flex min-h-7 shrink-0 items-center py-1 gap-1 rounded-md border px-2.5 text-xs ${
        active
          ? "border-[var(--accent)] bg-[var(--accent-soft)] text-[var(--accent)]"
          : "border-[var(--border)] text-[var(--text-muted)] hover:bg-[var(--bg-hover)]"
      }`}
    >
      {children}
    </button>
  );
}
