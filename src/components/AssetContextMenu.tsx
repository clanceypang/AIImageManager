import { useEffect, useLayoutEffect, useRef, type ReactNode } from "react";

export type ContextMenuEntry =
  | { type: "separator"; key: string }
  | {
      type?: "item";
      key: string;
      label: string;
      icon?: ReactNode;
      danger?: boolean;
      disabled?: boolean;
      title?: string;
      onClick: () => void;
    };

/**
 * Shared floating right-click menu used across Gallery, Character detail,
 * AI Organize cards and Duplicates views. Clamps to the viewport and dismisses
 * on outside click, Escape, blur or resize.
 */
export default function AssetContextMenu({
  x,
  y,
  ariaLabel = "图片操作",
  items,
  onClose,
}: {
  x: number;
  y: number;
  ariaLabel?: string;
  items: ContextMenuEntry[];
  onClose: () => void;
}) {
  useEffect(() => {
    const onDown = (e: MouseEvent) => {
      const el = e.target as HTMLElement | null;
      if (
        el &&
        typeof el.closest === "function" &&
        el.closest("[data-asset-context-menu]")
      ) {
        return;
      }
      onClose();
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        onClose();
      }
    };
    window.addEventListener("mousedown", onDown);
    window.addEventListener("keydown", onKey, true);
    window.addEventListener("resize", onClose);
    window.addEventListener("blur", onClose);
    return () => {
      window.removeEventListener("mousedown", onDown);
      window.removeEventListener("keydown", onKey, true);
      window.removeEventListener("resize", onClose);
      window.removeEventListener("blur", onClose);
    };
  }, [onClose]);

  const menu = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const el = menu.current;
    if (!el) return;
    el.style.left = `${Math.max(6, Math.min(x, innerWidth - el.offsetWidth - 6))}px`;
    el.style.top = `${Math.max(6, Math.min(y, innerHeight - el.offsetHeight - 6))}px`;
  }, [x, y, items]);

  return (
    <div
      data-asset-context-menu="true"
      role="menu"
      aria-label={ariaLabel}
      ref={menu}
      onContextMenu={(e) => e.preventDefault()}
      onClick={(e) => e.stopPropagation()}
      className="fixed z-50 w-max min-w-[180px] max-w-[min(90vw,24rem)] max-h-[95vh] overflow-y-auto rounded-lg border border-[var(--border)] bg-[var(--bg-elevated)] p-1 shadow-[var(--shadow)]"
    >
      {items.map((entry) => {
        if (entry.type === "separator") {
          return (
            <hr
              key={entry.key}
              className="my-1 border-0 border-t border-[var(--border)]"
            />
          );
        }
        return (
          <button
            key={entry.key}
            type="button"
            role="menuitem"
            disabled={entry.disabled}
            title={entry.title}
            onClick={() => {
              onClose();
              entry.onClick();
            }}
            className={`flex w-full items-center gap-2 rounded-md px-2.5 py-1.5 text-left text-xs transition-colors disabled:cursor-not-allowed disabled:opacity-45 ${
              entry.danger
                ? "text-[var(--danger)] hover:bg-[var(--danger)]/15"
                : "text-[var(--text)] hover:bg-[var(--bg-hover)]"
            }`}
          >
            {entry.icon && <span className="shrink-0">{entry.icon}</span>}
            <span className="min-w-0 break-all">{entry.label}</span>
          </button>
        );
      })}
    </div>
  );
}
