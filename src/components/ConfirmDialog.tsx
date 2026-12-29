import { useEffect, useRef } from "react";
import { create } from "zustand";

export interface ConfirmOptions {
  title?: string;
  message: string;
  confirmLabel?: string;
  cancelLabel?: string;
  danger?: boolean;
}

interface PendingConfirm extends ConfirmOptions {
  resolve: (ok: boolean) => void;
}

interface ConfirmStore {
  mounted: boolean;
  pending: PendingConfirm | null;
}

const useConfirmStore = create<ConfirmStore>(() => ({
  mounted: false,
  pending: null,
}));

/**
 * Reliable async confirmation dialog that never breaks under
 * `tauri-plugin-dialog`'s async `window.confirm` polyfill (whose returned
 * Promise is always truthy if checked synchronously).
 */
// eslint-disable-next-line react-refresh/only-export-components
export function requestConfirm(
  messageOrOptions: string | ConfirmOptions,
): Promise<boolean> {
  const opts: ConfirmOptions =
    typeof messageOrOptions === "string"
      ? { message: messageOrOptions }
      : messageOrOptions;
  const state = useConfirmStore.getState();
  if (!state.mounted) {
    if (typeof window !== "undefined" && typeof window.confirm === "function") {
      return Promise.resolve(window.confirm(opts.message)).then(Boolean);
    }
    return Promise.resolve(false);
  }
  if (state.pending) {
    state.pending.resolve(false);
  }
  return new Promise<boolean>((resolve) => {
    useConfirmStore.setState({ pending: { ...opts, resolve } });
  });
}

export default function ConfirmDialogHost() {
  const pending = useConfirmStore((s) => s.pending);
  const cancelRef = useRef<HTMLButtonElement | null>(null);

  useEffect(() => {
    useConfirmStore.setState({ mounted: true });
    return () => {
      const cur = useConfirmStore.getState().pending;
      if (cur) cur.resolve(false);
      useConfirmStore.setState({ mounted: false, pending: null });
    };
  }, []);

  useEffect(() => {
    if (!pending) return;
    cancelRef.current?.focus();
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        const cur = useConfirmStore.getState().pending;
        if (cur) {
          useConfirmStore.setState({ pending: null });
          cur.resolve(false);
        }
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [pending]);

  if (!pending) return null;

  const finish = (ok: boolean) => {
    const cur = useConfirmStore.getState().pending;
    useConfirmStore.setState({ pending: null });
    cur?.resolve(ok);
  };

  return (
    <div
      className="fixed inset-0 z-[95] flex items-center justify-center bg-black/60 p-4"
      onClick={() => finish(false)}
    >
      <div
        role="alertdialog"
        aria-modal="true"
        aria-label={pending.title ?? "操作确认"}
        data-testid="confirm-dialog"
        data-confirm-dialog="true"
        onClick={(e) => e.stopPropagation()}
        className="w-full max-w-md rounded-xl border border-[var(--border)] bg-[var(--bg-panel)] p-4 shadow-[var(--shadow)]"
      >
        <h3 className="text-sm font-semibold text-[var(--text)]">
          {pending.title ?? "请确认操作"}
        </h3>
        <p className="mt-2 break-words text-xs leading-relaxed text-[var(--text-muted)]">
          {pending.message}
        </p>
        <div className="mt-4 flex flex-wrap justify-end gap-2">
          <button
            ref={cancelRef}
            type="button"
            data-testid="confirm-dialog-cancel"
            onClick={() => finish(false)}
            className="min-h-8 rounded-md border border-[var(--border)] px-3 py-1 text-xs text-[var(--text-muted)] hover:bg-[var(--bg-hover)] hover:text-[var(--text)]"
          >
            {pending.cancelLabel ?? "取消"}
          </button>
          <button
            type="button"
            data-testid="confirm-dialog-ok"
            onClick={() => finish(true)}
            className={`min-h-8 rounded-md px-3 py-1 text-xs font-medium text-white ${
              pending.danger
                ? "bg-[var(--danger)] hover:opacity-90"
                : "bg-[var(--accent-solid)] hover:bg-[var(--accent-solid-hover)]"
            }`}
          >
            {pending.confirmLabel ?? "确认"}
          </button>
        </div>
      </div>
    </div>
  );
}
