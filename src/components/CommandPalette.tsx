import { useEffect, useMemo, useRef, useState } from "react";
import { CornerDownLeft, Search } from "lucide-react";

export interface Command {
  id: string;
  label: string;
  hint?: string;
  keywords?: string;
  run: () => void;
}

/**
 * Ctrl+K command palette. Arrow keys move, Enter runs, Esc closes.
 */
export default function CommandPalette({
  commands,
  onClose,
}: {
  commands: Command[];
  onClose: () => void;
}) {
  const [q, setQ] = useState("");
  const [idx, setIdx] = useState(0);
  const inputRef = useRef<HTMLInputElement>(null);

  const filtered = useMemo(() => {
    const needle = q.trim().toLowerCase();
    if (!needle) return commands;
    return commands.filter((c) =>
      `${c.label} ${c.keywords ?? ""}`.toLowerCase().includes(needle),
    );
  }, [commands, q]);

  useEffect(() => {
    inputRef.current?.focus();
  }, []);

  useEffect(() => {
    setIdx(0);
  }, [q]);

  const run = (c: Command | undefined) => {
    if (!c) return;
    onClose();
    // Defer so the palette unmounts before the action opens a dialog.
    setTimeout(() => c.run(), 0);
  };

  return (
    <div
      role="dialog"
      aria-modal="true"
      aria-label="命令面板"
      data-command-palette="true"
      className="fixed inset-0 z-[60] flex items-start justify-center bg-black/50 pt-[14vh]"
      onClick={onClose}
    >
      <div
        className="w-[560px] overflow-hidden rounded-xl border border-[var(--border)] bg-[var(--bg-panel)] shadow-[var(--shadow)]"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="flex items-center gap-2 border-b border-[var(--border)] px-3.5 py-3">
          <Search size={15} className="text-[var(--text-faint)]" />
          <input
            ref={inputRef}
            value={q}
            onChange={(e) => setQ(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Escape") {
                e.preventDefault();
                e.stopPropagation();
                onClose();
                return;
              }
              if (e.nativeEvent.isComposing) return; // let the IME pick candidates
              if (e.key === "ArrowDown") {
                e.preventDefault();
                setIdx((i) => Math.min(i + 1, filtered.length - 1));
              } else if (e.key === "ArrowUp") {
                e.preventDefault();
                setIdx((i) => Math.max(i - 1, 0));
              } else if (e.key === "Enter") {
                e.preventDefault();
                run(filtered[idx]);
              }
            }}
            placeholder="输入命令，例如：图库 / 查重 / 设置"
            className="flex-1 bg-transparent text-sm text-[var(--text)] placeholder:text-[var(--text-faint)]"
          />
          <kbd className="rounded border border-[var(--border)] px-1.5 py-0.5 text-[10px] text-[var(--text-faint)]">
            Esc
          </kbd>
        </div>

        <div className="max-h-[46vh] overflow-auto py-1">
          {filtered.length === 0 ? (
            <p className="px-4 py-6 text-center text-sm text-[var(--text-faint)]">
              没有匹配的命令
            </p>
          ) : (
            filtered.map((c, i) => (
              <button
                key={c.id}
                onMouseEnter={() => setIdx(i)}
                onClick={() => run(c)}
                className={`flex w-full items-center gap-2 px-3.5 py-2 text-left text-sm ${
                  i === idx
                    ? "bg-[var(--accent-soft)] text-[var(--accent)]"
                    : "text-[var(--text-muted)]"
                }`}
              >
                <span className="flex-1 truncate" title={c.label}>
                  {c.label}
                </span>
                {c.hint && (
                  <span className="text-[11px] text-[var(--text-faint)]">
                    {c.hint}
                  </span>
                )}
                {i === idx && <CornerDownLeft size={13} className="opacity-70" />}
              </button>
            ))
          )}
        </div>
      </div>
    </div>
  );
}
