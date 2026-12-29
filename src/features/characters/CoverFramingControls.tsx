import { useEffect, useRef, useState } from "react";
import { Check, Move, RotateCcw, X } from "lucide-react";
import SafeImg from "@/components/SafeImg";
import { thumbUrl } from "@/lib/ipc";
import {
  clamp01,
  clampFramingZoom,
  DEFAULT_FILL_ZOOM,
  DEFAULT_FOCUS_X,
  DEFAULT_FOCUS_Y,
  FRAMING_ZOOM_MAX,
  FRAMING_ZOOM_MIN,
  framingStatusText,
  framingStyle,
  resolveFraming,
  type CoverFrameMode,
  type ResolvedFraming,
} from "./coverFraming";
import { useCoverFramingStore } from "./coverFramingStore";
import { autoHeadKey, useCoverHeadStore } from "./coverHeadStore";

function useEscape(onClose: () => void) {
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        onClose();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);
}

function CoverFramingDialog({
  name,
  coverHash,
  onClose,
}: {
  name: string;
  coverHash: string;
  onClose: () => void;
}) {
  const stored = useCoverFramingStore((s) => s.entries[name]);
  const initial = resolveFraming(stored, coverHash);
  const [mode, setMode] = useState<CoverFrameMode>(initial.mode);
  const [x, setX] = useState(initial.mode === "fill" ? initial.x : DEFAULT_FOCUS_X);
  const [y, setY] = useState(initial.mode === "fill" ? initial.y : DEFAULT_FOCUS_Y);
  const [zoom, setZoom] = useState(initial.mode === "fill" ? initial.zoom : DEFAULT_FILL_ZOOM);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const boxRef = useRef<HTMLDivElement | null>(null);
  const dragRef = useRef<{
    pointerId: number;
    startX: number;
    startY: number;
    focalX: number;
    focalY: number;
  } | null>(null);
  useEscape(() => {
    if (!busy) onClose();
  });

  const draft: ResolvedFraming = {
    mode,
    x: clamp01(x),
    y: clamp01(y),
    zoom: clampFramingZoom(zoom),
  };

  const switchToFill = () => {
    setMode("fill");
  };

  const onPointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    const box = boxRef.current;
    if (!box) return;
    e.preventDefault();
    box.setPointerCapture?.(e.pointerId);
    const baseX = mode === "fill" ? x : DEFAULT_FOCUS_X;
    const baseY = mode === "fill" ? y : DEFAULT_FOCUS_Y;
    dragRef.current = {
      pointerId: e.pointerId,
      startX: e.clientX,
      startY: e.clientY,
      focalX: baseX,
      focalY: baseY,
    };
    if (mode !== "fill") {
      setZoom((z) => (z < DEFAULT_FILL_ZOOM ? DEFAULT_FILL_ZOOM : z));
      setMode("fill");
    }
  };

  const onPointerMove = (e: React.PointerEvent<HTMLDivElement>) => {
    const drag = dragRef.current;
    const box = boxRef.current;
    if (!drag || !box || drag.pointerId !== e.pointerId) return;
    const rect = box.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0) return;
    const dx = (e.clientX - drag.startX) / rect.width;
    const dy = (e.clientY - drag.startY) / rect.height;
    // Drag the image: dragging right moves the image right (focal x decreases).
    setX(clamp01(drag.focalX - dx));
    setY(clamp01(drag.focalY - dy));
  };

  const endDrag = (e: React.PointerEvent<HTMLDivElement>) => {
    if (dragRef.current?.pointerId === e.pointerId) {
      dragRef.current = null;
      e.currentTarget.releasePointerCapture?.(e.pointerId);
    }
  };

  const resetDraft = () => {
    setMode("contain");
    setX(DEFAULT_FOCUS_X);
    setY(DEFAULT_FOCUS_Y);
    setZoom(DEFAULT_FILL_ZOOM);
  };

  const save = async () => {
    if (busy) return;
    setBusy(true);
    setErr(null);
    try {
      const store = useCoverFramingStore.getState();
      if (draft.mode === "fill") {
        await store.save(name, {
          mode: "fill",
          x: draft.x,
          y: draft.y,
          zoom: draft.zoom,
          coverHash,
        });
      } else {
        await store.clear(name);
      }
      onClose();
    } catch (e) {
      setErr(String(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div
      role="dialog"
      aria-modal="true"
      aria-label={`调整「${name}」封面构图`}
      data-testid="cover-framing-dialog"
      className="fixed inset-0 z-[95] flex items-center justify-center bg-black/60 p-4"
      onClick={() => {
        if (!busy) onClose();
      }}
    >
      <div
        className="flex max-h-[92vh] w-[min(640px,calc(100vw-24px))] flex-col gap-3 overflow-auto rounded-xl border border-[var(--border)] bg-[var(--bg-panel)] p-4 text-[var(--text)] shadow-[var(--shadow)]"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="flex items-center justify-between gap-2">
          <h3 className="min-w-0 truncate text-sm font-semibold">
            调整封面构图 · {name}
          </h3>
          <button
            type="button"
            aria-label="关闭构图设置"
            onClick={onClose}
            disabled={busy}
            className="shrink-0 text-[var(--text-faint)] hover:text-[var(--text)]"
          >
            <X size={16} />
          </button>
        </div>
        <p className="text-xs leading-relaxed text-[var(--text-muted)]">
          检测到可靠单人框时默认可自动头部构图（头顶留白）；无可靠单人框或无法保证头顶空间时完整显示。手调填充优先于自动构图，只改变人物封面的显示方式，不改封面归属、原图或参照数据；换封面后旧手调不再套用。
        </p>
        <div className="flex flex-wrap items-center gap-2 text-xs">
          <button
            type="button"
            data-testid="framing-mode-contain"
            aria-pressed={mode === "contain"}
            onClick={() => setMode("contain")}
            className={`rounded-md border px-2.5 py-1 ${
              mode === "contain"
                ? "border-[var(--accent)] bg-[var(--accent-soft)] text-[var(--accent)]"
                : "border-[var(--border)] text-[var(--text-muted)] hover:bg-[var(--bg-hover)]"
            }`}
          >
            完整显示
          </button>
          <button
            type="button"
            data-testid="framing-mode-fill"
            aria-pressed={mode === "fill"}
            onClick={switchToFill}
            className={`rounded-md border px-2.5 py-1 ${
              mode === "fill"
                ? "border-[var(--accent)] bg-[var(--accent-soft)] text-[var(--accent)]"
                : "border-[var(--border)] text-[var(--text-muted)] hover:bg-[var(--bg-hover)]"
            }`}
          >
            填充构图（手调）
          </button>
          <span className="ml-auto text-[var(--text-faint)]" data-testid="framing-draft-mode">
            当前：{mode === "fill" ? "手调填充" : "完整显示"}
          </span>
        </div>
        <div className="flex flex-wrap items-start gap-4">
          <div
            ref={boxRef}
            data-testid="framing-preview"
            data-framing-mode={draft.mode}
            data-focus-x={draft.x.toFixed(3)}
            data-focus-y={draft.y.toFixed(3)}
            data-zoom={draft.zoom.toFixed(2)}
            onPointerDown={onPointerDown}
            onPointerMove={onPointerMove}
            onPointerUp={endDrag}
            onPointerCancel={endDrag}
            className="relative aspect-[4/5] w-[220px] max-w-full shrink-0 touch-none select-none overflow-hidden rounded-lg border border-[var(--border)] bg-[var(--bg-hover)]"
            style={{ cursor: mode === "fill" ? "grab" : "crosshair" }}
            title="在预览上拖动调整焦点（也可用右侧滑杆）"
          >
            <SafeImg
              src={thumbUrl(coverHash, 320)}
              alt=""
              data-testid="framing-preview-img"
              className="h-full w-full"
              draggable={false}
              style={framingStyle(draft)}
            />
            {mode === "fill" && (
              <span
                data-testid="framing-marker"
                aria-hidden="true"
                className="pointer-events-none absolute h-3 w-3 -translate-x-1/2 -translate-y-1/2 rounded-full border-2 border-white bg-black/45 shadow"
                style={{ left: `${draft.x * 100}%`, top: `${draft.y * 100}%` }}
              />
            )}
          </div>
          <div className="flex min-w-[220px] flex-1 flex-col gap-3 text-xs">
            <label className="flex flex-col gap-1">
              <span className="flex items-center justify-between gap-2">
                <span>水平焦点 X</span>
                <span className="tabular-nums text-[var(--text-muted)]">
                  {Math.round(draft.x * 100)}%
                </span>
              </span>
              <input
                type="range"
                min={0}
                max={100}
                step={1}
                value={Math.round(draft.x * 100)}
                data-testid="framing-x"
                aria-label="水平焦点"
                onChange={(e) => {
                  setMode("fill");
                  setX(clamp01(Number(e.target.value) / 100));
                }}
              />
            </label>
            <label className="flex flex-col gap-1">
              <span className="flex items-center justify-between gap-2">
                <span>垂直焦点 Y</span>
                <span className="tabular-nums text-[var(--text-muted)]">
                  {Math.round(draft.y * 100)}%
                </span>
              </span>
              <input
                type="range"
                min={0}
                max={100}
                step={1}
                value={Math.round(draft.y * 100)}
                data-testid="framing-y"
                aria-label="垂直焦点"
                onChange={(e) => {
                  setMode("fill");
                  setY(clamp01(Number(e.target.value) / 100));
                }}
              />
            </label>
            <label className="flex flex-col gap-1">
              <span className="flex items-center justify-between gap-2">
                <span>放大（均匀，不拉伸）</span>
                <span className="tabular-nums text-[var(--text-muted)]">
                  {draft.zoom.toFixed(2)}×
                </span>
              </span>
              <input
                type="range"
                min={FRAMING_ZOOM_MIN}
                max={FRAMING_ZOOM_MAX}
                step={0.05}
                value={draft.zoom}
                data-testid="framing-zoom"
                aria-label="放大倍数"
                onChange={(e) => {
                  setMode("fill");
                  setZoom(clampFramingZoom(Number(e.target.value)));
                }}
              />
            </label>
            <p className="text-[11px] leading-relaxed text-[var(--text-faint)]">
              {mode === "fill"
                ? `焦点位于图片 ${Math.round(draft.x * 100)}% / ${Math.round(
                    draft.y * 100,
                  )}%，放大 ${draft.zoom.toFixed(2)}×（范围 ${FRAMING_ZOOM_MIN}–${FRAMING_ZOOM_MAX}×）。`
                : "完整显示会保留整张图（4:5 框内留白），不会截掉头顶或头饰；未保存手调时，可靠单人封面会自动头部构图。"}
            </p>
            <div className="rounded-md border border-[var(--border)] bg-[var(--bg-elevated)] p-2 text-[11px] leading-relaxed text-[var(--text-muted)]">
              <div className="mb-1 flex items-center gap-1 font-medium text-[var(--text)]">
                <Move size={12} /> 拖动预览或使用滑杆
              </div>
              填充构图下拖动图片可移动焦点；放大上限 {FRAMING_ZOOM_MAX}×，仅均匀缩放。
            </div>
          </div>
        </div>
        {err && (
          <p role="alert" className="break-words text-xs text-[var(--danger)]">
            保存失败：{err}
          </p>
        )}
        <div className="flex flex-wrap items-center justify-end gap-2">
          <button
            type="button"
            data-testid="framing-dialog-reset"
            disabled={busy}
            onClick={resetDraft}
            className="mr-auto inline-flex items-center gap-1 rounded-md border border-[var(--border)] px-3 py-1.5 text-xs text-[var(--text-muted)] hover:bg-[var(--bg-hover)] disabled:opacity-50"
          >
            <RotateCcw size={12} /> 恢复默认
          </button>
          <button
            type="button"
            disabled={busy}
            onClick={onClose}
            className="rounded-md px-3 py-1.5 text-xs text-[var(--text-muted)] hover:bg-[var(--bg-hover)] disabled:opacity-50"
          >
            取消
          </button>
          <button
            type="button"
            data-testid="framing-save"
            disabled={busy}
            onClick={() => void save()}
            className="v3-accent-btn inline-flex items-center gap-1 rounded-md bg-[var(--accent-solid)] px-3 py-1.5 text-xs font-medium text-[color:var(--accent-fg,#fff)] hover:bg-[var(--accent-solid-hover)] disabled:opacity-50"
          >
            <Check size={12} /> {busy ? "保存中…" : "保存构图"}
          </button>
        </div>
      </div>
    </div>
  );
}

export function CoverFramingBar({
  name,
  coverHash,
}: {
  name: string;
  coverHash: string | null;
}) {
  const entry = useCoverFramingStore((s) => s.entries[name]);
  const autoResult = useCoverHeadStore(
    (s) => (coverHash ? (s.results[autoHeadKey(name, coverHash)]?.result ?? null) : null),
  );
  const [open, setOpen] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const resolved = resolveFraming(entry, coverHash, autoResult);
  const storedForOtherCover = Boolean(entry && coverHash && entry.coverHash !== coverHash);
  const hasStored = Boolean(entry);

  const reset = async () => {
    setErr(null);
    try {
      await useCoverFramingStore.getState().clear(name);
    } catch (e) {
      setErr(String(e));
    }
  };

  return (
    <>
      <div
        data-testid="cover-framing-bar"
        data-framing-mode={resolved.mode}
        data-focus-x={resolved.x.toFixed(3)}
        data-focus-y={resolved.y.toFixed(3)}
        data-zoom={resolved.zoom.toFixed(2)}
        className="mb-3 flex flex-wrap items-center gap-2 rounded-lg border border-[var(--border)] bg-[var(--bg-panel)] px-3 py-2 text-xs"
      >
        <span className="shrink-0 font-medium">封面构图</span>
        <span
          data-testid="cover-framing-status"
          className={`min-w-0 ${resolved.mode === "fill" ? "text-[var(--accent)]" : "text-[var(--text-muted)]"}`}
        >
          {framingStatusText(resolved, storedForOtherCover)}
        </span>
        <span className="ml-auto flex shrink-0 flex-wrap items-center gap-2">
          <button
            type="button"
            data-testid="cover-framing-open"
            disabled={!coverHash}
            onClick={() => setOpen(true)}
            className="inline-flex items-center gap-1 rounded-md border border-[var(--border)] px-2 py-1 text-[var(--text-muted)] hover:border-[var(--border-strong)] hover:bg-[var(--bg-hover)] hover:text-[var(--text)] disabled:opacity-50"
          >
            <Move size={12} /> 调整构图
          </button>
          <button
            type="button"
            data-testid="cover-framing-reset"
            disabled={!hasStored}
            onClick={() => void reset()}
            className="inline-flex items-center gap-1 rounded-md border border-[var(--border)] px-2 py-1 text-[var(--text-muted)] hover:border-[var(--border-strong)] hover:bg-[var(--bg-hover)] hover:text-[var(--text)] disabled:opacity-50"
          >
            <RotateCcw size={12} /> 复位
          </button>
        </span>
        {err && (
          <span role="alert" className="w-full text-[11px] text-[var(--danger)]">
            复位失败：{err}
          </span>
        )}
      </div>
      {open && coverHash && (
        <CoverFramingDialog
          name={name}
          coverHash={coverHash}
          onClose={() => setOpen(false)}
        />
      )}
    </>
  );
}
