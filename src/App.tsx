import { useEffect, useState } from "react";
import {
  BookUser,
  Eye,
  EyeOff,
  History,
  Image as ImageIcon,
  Layers,
  Moon,
  Search,
  Sparkles,
  Sun,
  Settings as SettingsIcon,
  Trash2,
  Upload,
  Users,
  X,
} from "lucide-react";
import { open } from "@tauri-apps/plugin-dialog";
import { listen } from "@tauri-apps/api/event";
import { useThemeStore } from "./stores/theme";
import { useUiStore, type View } from "./stores/ui";
import { useGalleryStore } from "./features/gallery/galleryStore";
import { useDuplicatesStore } from "./features/duplicates/duplicatesStore";
import ReferencePanel from "./features/ai/ReferencePanel";
import { useTextScale } from "./stores/textScale";
import { useTrashStore } from "./features/trash/trashStore";
import { getVersion, jobCancel, setupState, type JobProgress } from "./lib/ipc";
import { useOrganizeStore } from "./features/ai/organizeStore";
import { taskLabel, useTaskGate } from "./lib/taskGate";
import Gallery from "./features/gallery/Gallery";
import Duplicates from "./features/duplicates/Duplicates";
import AiPanel from "./features/ai/AiPanel";
import ImportPanel from "./features/import/ImportPanel";
import Characters from "./features/characters/Characters";
import Trash from "./features/trash/Trash";
import Settings from "./features/settings/Settings";
import CommandPalette, { type Command } from "./components/CommandPalette";
import HistoryPanel from "./components/HistoryPanel";
import SetupWizard from "./components/SetupWizard";
import ConfirmDialogHost, { requestConfirm } from "./components/ConfirmDialog";
import { redoLatestOp, undoLatestOp } from "./lib/historyOps";
import { shouldDeferCtrlZToWorkbench } from "./features/characters/screeningLogic";

const NAV: { view: View; label: string; icon: typeof ImageIcon }[] = [
  { view: "library", label: "图库", icon: ImageIcon },
  { view: "characters", label: "人物", icon: Users },
  { view: "duplicates", label: "整理", icon: Layers },
  { view: "reference", label: "人物参照", icon: BookUser },
  { view: "ai", label: "AI 识图", icon: Sparkles },
  { view: "import", label: "导入", icon: Upload },
  { view: "trash", label: "回收站", icon: Trash2 },
  { view: "settings", label: "设置", icon: SettingsIcon },
];

const TITLES: Record<View, string> = {
  library: "图库 / 全部图片",
  characters: "人物",
  duplicates: "整理 / 重复审查",
  reference: "人物参照",
  ai: "AI / 识图与分组",
  import: "导入 / 队列",
  trash: "回收站",
  settings: "设置",
};

const HINTS: Record<View, string> = {
  library: "M1 将接入真实图库：扫描、缩略图、虚拟瀑布流、Lightbox。",
  characters: "M2 将提供人物卡片墙、资料编辑与封面选择。",
  duplicates: "M3 将提供连续分组流、规则选择助手与批量清理。",
  reference: "检查人物样本，按变化更新参照库。",
  ai: "M4：AI 边车 + 参照库 + 识图/分组审查。",
  import: "M5 将提供拖放导入、阶段进度与文件夹监视。",
  trash: "M2 将提供移入、恢复与彻底删除（带 manifest）。",
  settings: "M0 已可用：主题、数据目录与设置存储。",
};

export default function App() {
  useTextScale();
  const dataVersion = useUiStore((s) => s.dataVersion);
  const [readOnly, setReadOnly] = useState(false);
  useEffect(() => {
    let live = true;
    if ("__TAURI_INTERNALS__" in window) {
      const refresh = () => setupState().then(s => { if (live) setReadOnly(!!s.read_only); }).catch(() => {});
      void refresh();
      window.addEventListener("focus", refresh);
      window.addEventListener("public-library-change", refresh);
      return () => { live = false; window.removeEventListener("focus", refresh); window.removeEventListener("public-library-change", refresh); };
    }
  }, [dataVersion]);
  const { resolved: theme, toggle: toggleTheme } = useThemeStore();
  const { view, setView, privacy, togglePrivacy, job, setJob, notice, setNotice } =
    useUiStore();
  const activeTask = useTaskGate((s) => s.active);
  const favoritesOnly = useGalleryStore((s) => s.favoritesOnly);
  const [version, setVersion] = useState("…");
  const [cancellingId, setCancellingId] = useState<string | null>(null);

  const [paletteOpen, setPaletteOpen] = useState(false);
  const [historyOpen, setHistoryOpen] = useState(false);
  const [wizardOpen, setWizardOpen] = useState(false);

  useEffect(() => {
    let dismissed = false;
    try {
      dismissed = localStorage.getItem("aiimage.setup_dismissed") === "1";
    } catch {
      dismissed = false;
    }
    if (
      typeof window !== "undefined" &&
      "__TAURI_INTERNALS__" in window &&
      !dismissed
    ) {
      setupState()
        .then((s) => {
          if (!s.has_root) setWizardOpen(true);
        })
        .catch(() => {});
    }
  }, []);

  useEffect(() => {
    getVersion()
      .then(setVersion)
      .catch(() => setVersion("dev"));
  }, []);

  // Background job progress events (scan / import / dups / ai).
  useEffect(() => {
    let cancelled = false;
    let unlisten: (() => void) | undefined;
    let timer: number | undefined;
    let liveJobId: string | null = null;
    const closedJobs = new Set<string>();
    if (typeof window !== "undefined" && "__TAURI_INTERNALS__" in window) {
      listen<JobProgress>("job://progress", (event) => {
        const p = event.payload;
        if (p.finished) setCancellingId((id) => (id === p.id ? null : id));
        if (closedJobs.has(p.id)) return;
        if (liveJobId && liveJobId !== p.id) closedJobs.add(liveJobId);
        liveJobId = p.id;
        if (p.finished) closedJobs.add(p.id);
        setJob(p);
        if (timer) window.clearTimeout(timer);
        if (p.finished) {
          timer = window.setTimeout(() => {
            if (useUiStore.getState().job?.id === p.id)
              useUiStore.getState().setJob(null);
          }, 6000);
        }
      })
        .then((fn) => {
          // StrictMode runs setup -> cleanup -> setup before this resolves:
          // unsubscribe immediately if the effect was already cleaned up.
          if (cancelled) fn();
          else unlisten = fn;
        })
        .catch(() => {});
    }
    return () => {
      cancelled = true;
      if (unlisten) unlisten();
      if (timer) window.clearTimeout(timer);
    };
  }, [setJob]);

  useEffect(() => {
    const announce = (message: string) => {
      setNotice(message);
      window.setTimeout(() => {
        if (useUiStore.getState().notice === message) setNotice(null);
      }, 4000);
    };
    const runHistory = (fn: () => Promise<string>) => {
      fn()
        .then(announce)
        .catch((e) => announce(String(e)));
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.isComposing) return;
      const el = e.target as HTMLElement | null;
      const tag = el?.tagName;
      const typing =
        tag === "INPUT" ||
        tag === "TEXTAREA" ||
        tag === "SELECT" ||
        !!el?.isContentEditable;
      const modalEl = document.querySelector<HTMLElement>(
        '[role="dialog"][aria-modal="true"]',
      );
      const historyPanelOpen = !!modalEl?.hasAttribute("data-history-panel");
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "k") {
        e.preventDefault();

        // Toggle the palette itself; never open it underneath another modal
        // (SetupWizard / History / dialogs).
        if (paletteOpen) {
          setPaletteOpen(false);
          return;
        }
        if (modalEl) return;
        setPaletteOpen(true);
      } else if (modalEl && !historyPanelOpen) {
        // SetupWizard / Lightbox / dialogs / palette own the keyboard and
        // handle their own Esc/Enter/arrows.
        return;
      } else if (
        (e.ctrlKey || e.metaKey) &&
        !typing &&
        e.key.toLowerCase() === "z"
      ) {
        const screeningActive = Boolean(
          document.querySelector('[data-testid="screening-view"]'),
        );
        if (
          shouldDeferCtrlZToWorkbench({
            screeningActive,
            ctrlOrMeta: e.ctrlKey || e.metaKey,
            shiftKey: e.shiftKey,
            key: e.key,
          })
        ) {
          // Screening workbench exclusively owns Ctrl+Z for pick-draft undo;
          // never fall through to global file history undoLatestOp.
          return;
        }
        e.preventDefault();
        if (e.repeat) return;
        runHistory(e.shiftKey ? redoLatestOp : undoLatestOp);
      } else if (
        (e.ctrlKey || e.metaKey) &&
        !typing &&
        e.key.toLowerCase() === "y"
      ) {
        e.preventDefault();
        if (e.repeat) return;
        runHistory(redoLatestOp);
      } else if (
        (e.ctrlKey || e.metaKey) &&
        !typing &&
        e.key === ","
      ) {
        e.preventDefault();
        if (!historyPanelOpen) useUiStore.getState().setView("settings");
      } else if (e.key === "Escape") {
        if (paletteOpen) setPaletteOpen(false);
      } else if (e.key === "/" && !typing && !modalEl) {
        if (useUiStore.getState().view !== "library") return;
        e.preventDefault();
        document.getElementById("global-search")?.focus();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [setNotice, paletteOpen]);

  const commands: Command[] = [
    {
      id: "nav-library",
      label: "前往：图库",
      hint: "图库",
      keywords: "library gallery 图片",
      run: () => setView("library"),
    },
    {
      id: "nav-characters",
      label: "前往：人物库",
      hint: "人物",
      run: () => setView("characters"),
    },
    {
      id: "nav-duplicates",
      label: "前往：整理 / 重复审查",
      hint: "整理",
      keywords: "duplicates 查重",
      run: () => setView("duplicates"),
    },
    {
      id: "nav-ai",
      label: "前往：AI 识图",
      hint: "AI",
      run: () => setView("ai"),
    },
    {
      id: "nav-import",
      label: "前往：导入",
      hint: "导入",
      run: () => setView("import"),
    },
    {
      id: "nav-trash",
      label: "前往：回收站",
      hint: "回收站",
      run: () => setView("trash"),
    },
    {
      id: "nav-settings",
      label: "前往：设置",
      hint: "设置",
      run: () => setView("settings"),
    },
    {
      id: "scan",
      label: "扫描图库目录…",
      hint: "选择文件夹",
      run: async () => {
        const dir = await open({ directory: true, title: "选择图库根目录" });
        if (dir) {
          setView("library");
          void useGalleryStore.getState().scan(dir as string);
        }
      },
    },
    {
      id: "ref",
      label: "人物参照 · 检查与更新",
      hint: "AI",
      run: () => setView("reference"),
    },
    {
      id: "dup-exact",
      label: "检测完全重复",
      hint: "整理",
      run: () => {
        setView("duplicates");
        const d = useDuplicatesStore.getState();
        d.setKind("exact");
        void d.detect();
      },
    },
    {
      id: "dup-near",
      label: "检测相似重复",
      hint: "整理",
      run: () => {
        setView("duplicates");
        const d = useDuplicatesStore.getState();
        d.setKind("near");
        void d.detect();
      },
    },
    {
      id: "theme",
      label: "切换深色 / 浅色主题",
      run: toggleTheme,
    },
    {
      id: "privacy",
      label: "切换隐私模糊",
      run: togglePrivacy,
    },
    {
      id: "history",
      label: "打开操作历史",
      keywords: "history undo redo 撤销 重做",
      run: () => setHistoryOpen(true),
    },
    {
      id: "undo",
      label: "撤销最近操作",
      hint: "Ctrl+Z",
      keywords: "undo 撤销",
      run: () => {
        undoLatestOp()
          .then((m) => useUiStore.getState().setNotice(m))
          .catch((e) => useUiStore.getState().setNotice(String(e)));
      },
    },
    {
      id: "redo",
      label: "重做最近撤销",
      hint: "Ctrl+Shift+Z",
      keywords: "redo 重做",
      run: () => {
        redoLatestOp()
          .then((m) => useUiStore.getState().setNotice(m))
          .catch((e) => useUiStore.getState().setNotice(String(e)));
      },
    },
    {
      id: "fav-filter",
      label: "只看收藏 / 取消收藏筛选",
      keywords: "favorite 收藏",
      run: () => {
        setView("library");
        void useGalleryStore.getState().toggleFavoritesOnly();
      },
    },
    {
      id: "empty-trash",
      label: "清空回收站",
      hint: "需确认",
      run: () => {
        void requestConfirm({
          title: "清空回收站",
          message: "彻底删除回收站中的全部图片？此操作不可撤销。",
          confirmLabel: "彻底删除",
          danger: true,
        }).then((ok) => {
          if (ok) void useTrashStore.getState().empty();
        });
      },
    },
  ];

  const current = NAV.find((n) => n.view === view) ?? NAV[0];
  const CurrentIcon = current.icon;
  const crumbs =
    view === "library" && favoritesOnly
      ? [TITLES[view].split(" / ")[0], "我的收藏"]
      : TITLES[view].split(" / ");

  return (
    <div
      className={`flex h-screen w-screen bg-transparent text-[var(--text)] ${
        privacy ? "privacy-on" : ""
      }`}
    >
      {/* Icon rail */}
      <nav className="flex w-14 shrink-0 flex-col items-center gap-[3px] border-r border-[var(--border)] bg-[var(--bg-panel)] py-2">
        <div className="mb-2 flex h-9 w-9 items-center justify-center rounded-[9px] bg-[var(--accent-soft)] text-[var(--accent)]">
          <Layers size={19} />
        </div>
        {NAV.map((item) => {
          const active = view === item.view;
          const Icon = item.icon;
          return (
            <button
              key={item.view}
              onClick={() => setView(item.view)}
              title={item.label}
              className={`relative flex h-10 w-10 items-center justify-center rounded-[9px] transition-colors ${
                active
                  ? "bg-[var(--accent-soft)] text-[var(--accent)]"
                  : "text-[var(--text-faint)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-muted)]"
              }`}
            >
              {active && (
                <span className="absolute -left-2 bottom-2.5 top-2.5 w-0.5 rounded bg-[var(--accent-solid)]" />
              )}
              <Icon size={19} />
            </button>
          );
        })}
      </nav>

      {/* Main column */}
      <div className="flex min-w-0 flex-1 flex-col">
        {/* Top bar */}
        {readOnly && <div role="status" className="shrink-0 bg-amber-100 px-4 py-2 text-xs text-amber-950">
          发现旧版管理记录，当前图库只读。请将照片复制到独立新目录，避开旧管理目录，再切换图库整理。
        </div>}
        <header className="flex h-14 shrink-0 items-center gap-2 border-b border-[var(--border)] bg-[var(--bg-panel)] px-3.5">
          <div className="flex min-w-0 items-center gap-1.5 text-xs text-[var(--text-faint)]">
            {crumbs.map((c, i) => (
              <span key={i} className="flex min-w-0 items-center gap-1.5">
                {i > 0 && <span className="opacity-50">/</span>}
                <span
                  className={
                    i === crumbs.length - 1
                      ? "truncate font-semibold text-[var(--text)]"
                      : "truncate"
                  }
                >
                  {c}
                </span>
              </span>
            ))}
          </div>

          {view === "library" && <SearchBox />}

          <div className="ml-auto flex items-center gap-1">
            {<button
              onClick={() => setHistoryOpen(true)}
              title="操作历史（可撤销/重做）"
              className="flex h-7 items-center gap-1 rounded-md px-2 text-xs text-[var(--text-muted)] hover:bg-[var(--bg-hover)] hover:text-[var(--text)]"
            >
              <History size={14} />
              历史
            </button>}
            <button
              onClick={togglePrivacy}
              className="flex h-7 items-center gap-1 rounded-md px-2 text-xs text-[var(--text-muted)] hover:bg-[var(--bg-hover)] hover:text-[var(--text)]"
            >
              {privacy ? <Eye size={14} /> : <EyeOff size={14} />}
              模糊：{privacy ? "开" : "关"}
            </button>
            <button
              onClick={toggleTheme}
              title="切换主题"
              className="flex h-7 w-7 items-center justify-center rounded-md text-[var(--text-muted)] hover:bg-[var(--bg-hover)] hover:text-[var(--text)]"
            >
              {theme === "dark" ? <Sun size={15} /> : <Moon size={15} />}
            </button>
          </div>
        </header>

        {/* Content */}
        <main className="min-h-0 flex-1 overflow-hidden">
          {view === "library" ? (
            <Gallery />
          ) : view === "characters" ? (
            <Characters />
          ) : view === "duplicates" ? (
            <Duplicates />
          ) : view === "reference" ? (
            <ReferencePanel />
          ) : view === "ai" ? (
            <AiPanel />
          ) : view === "import" ? (
            <ImportPanel />
          ) : view === "trash" ? (
            <Trash />
          ) : view === "settings" ? (
            <Settings />
          ) : (
            <div className="flex h-full items-center justify-center p-6">
              <div className="w-full max-w-md rounded-xl border border-[var(--border)] bg-[var(--bg-panel)] p-8 text-center shadow-[var(--shadow)]">
                <div className="mx-auto mb-3 flex h-11 w-11 items-center justify-center rounded-xl bg-[var(--accent-soft)] text-[var(--accent)]">
                  <CurrentIcon size={21} />
                </div>
                <h2 className="text-base font-semibold">{TITLES[view]}</h2>
                <p className="mt-2 text-sm text-[var(--text-muted)]">{HINTS[view]}</p>
              </div>
            </div>
          )}
        </main>

        {/* Status bar */}
        <footer className="flex h-7 shrink-0 items-center justify-between gap-3 border-t border-[var(--border)] bg-[var(--bg-panel)] px-3.5 text-[11px] text-[var(--text-faint)]">
          <span className="flex min-w-0 items-center gap-2">
            {job && !job.finished ? (
              <>
                <span className="truncate font-medium text-[var(--text)]">
                  {job.message ?? `${job.kind} · ${job.phase}`}
                </span>
                {job.total > 0 && (
                  <span className="hidden h-1.5 w-24 shrink-0 overflow-hidden rounded-full bg-[var(--bg-hover)] sm:inline-block">
                    <span
                      className="block h-full rounded-full bg-[var(--accent-solid)] transition-all duration-300"
                      style={{
                        width: `${Math.min(100, Math.round((job.done / job.total) * 100))}%`,
                      }}
                    />
                  </span>
                )}
                <span className="shrink-0 font-[var(--font-num)] text-[var(--text-muted)]">
                  {job.total > 0
                    ? `${job.done}/${job.total} (${Math.min(100, Math.round((job.done / job.total) * 100))}%)`
                    : job.done}
                </span>
                <button
                  disabled={cancellingId === job.id}
                  onClick={() => {
                    if (cancellingId === job.id) return;
                    setCancellingId(job.id);
                    if (job.kind === "organize-ai") {
                      useOrganizeStore.getState().stopAiLoop();
                      return;
                    }
                    void jobCancel(job.id).catch(() => {
                      setCancellingId((id) => (id === job.id ? null : id));
                    });
                  }}
                  className="shrink-0 rounded border border-[var(--border)] px-1.5 py-0.5 text-[10px] text-[var(--text-muted)] hover:bg-[var(--bg-hover)] hover:text-[var(--text)]"
                >
                  {cancellingId === job.id ? "取消中…" : "取消"}
                </button>
                {notice && (
                  <span className="truncate text-[var(--accent)]">{notice}</span>
                )}
              </>
            ) : activeTask ? (
              <button
                type="button"
                onClick={() => {
                  if (activeTask === "ai_build_reference") setView("reference");
                  else if (activeTask.startsWith("ai_") || activeTask.startsWith("organize_"))
                    setView("ai");
                  else if (activeTask.startsWith("dups_")) setView("duplicates");
                  else if (activeTask.startsWith("import_")) setView("import");
                }}
                className="truncate text-[var(--accent)] hover:underline"
                title="点击查看正在执行的后台任务"
              >
                后台运行中：{taskLabel(activeTask)}（点击查看）
              </button>
            ) : notice ? (
              <span className="truncate text-[var(--text-muted)]">{notice}</span>
            ) : job?.error ? (
              <span className="truncate text-[var(--danger)]">{job.error}</span>
            ) : job?.message ? (
              <span className="truncate">{job.message}</span>
            ) : (
              "就绪"
            )}
          </span>
          <span className="shrink-0 font-[var(--font-num)]">v{version}</span>
        </footer>
      </div>
      {paletteOpen && (
        <CommandPalette
          commands={commands}
          onClose={() => setPaletteOpen(false)}
        />
      )}
      {historyOpen && <HistoryPanel onClose={() => setHistoryOpen(false)} />}
      {wizardOpen && <SetupWizard onClose={() => setWizardOpen(false)} />}
      <ConfirmDialogHost />
    </div>
  );
}

/** Top-bar search, scoped to the library view. Debounced 220ms. */
function SearchBox() {
  const { search, setSearch } = useGalleryStore();
  const [q, setQ] = useState(search);

  // Keep the input in sync when filters are cleared from elsewhere (e.g. 清除筛选).
  useEffect(() => {
    setQ(search);
  }, [search]);

  useEffect(() => {
    const t = setTimeout(() => {
      if (q !== search) void setSearch(q);
    }, 220);
    return () => clearTimeout(t);
  }, [q, search, setSearch]);

  return (
    <div className="ml-2 flex min-h-8 w-64 items-center gap-2 rounded-md border border-[var(--border)] bg-[var(--bg-hover)] px-2.5 transition-colors focus-within:border-[var(--accent)]">
      <Search size={14} className="shrink-0 text-[var(--text-faint)]" />
      <input
        id="global-search"
        value={q}
        onChange={(e) => setQ(e.target.value)}
        aria-label="搜索文件名 / 人物 / 标签"
        placeholder="搜索图片、人物或标签"
        className="min-w-0 flex-1 bg-transparent text-xs text-[var(--text)] placeholder:text-[var(--text-faint)]"
      />
      {q && (
        <button
          onClick={() => setQ("")}
          className="text-[var(--text-faint)] hover:text-[var(--text)]"
        >
          <X size={12} />
        </button>
      )}
    </div>
  );
}
