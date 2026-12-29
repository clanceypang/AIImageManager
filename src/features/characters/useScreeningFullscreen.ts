import { useEffect, useState } from "react";

/**
 * Desktop-fullscreen lifecycle for the screening overlay.
 *
 * Mirrors the existing Lightbox behaviour:
 * - enter via the Tauri window API (`setFullscreen(true)`), falling back to
 *   the DOM Fullscreen API when Tauri is unavailable;
 * - never exit a fullscreen state the user already had before opening;
 * - serialize enter/exit through one promise queue so rapid toggling (e.g.
 *   double-click to open, Esc, double-click again) cannot interleave;
 * - restore on deactivation and on unmount.
 *
 * The queue/state machine is exported separately so it can be unit tested
 * without a DOM or a Tauri runtime.
 */
export interface FullscreenDeps {
  isFullscreen: () => Promise<boolean>;
  setFullscreen: (on: boolean) => Promise<void>;
  requestDomFullscreen: () => Promise<void>;
  exitDomFullscreen: () => Promise<void>;
  isDomFullscreen: () => boolean;
}

export interface FullscreenController {
  /** Enter or leave desktop fullscreen. Repeated same-state calls are no-ops. */
  setActive(active: boolean): void;
  /** Restore fullscreen when the component unmounts (idempotent). */
  dispose(): void;
}

export function createFullscreenController(
  deps: FullscreenDeps,
): FullscreenController {
  let active = false;
  let enteredExit: (() => Promise<void>) | null = null;
  let queue: Promise<void> = Promise.resolve();

  const enqueue = (fn: () => Promise<void>) => {
    queue = queue.then(fn).catch(() => {});
  };

  const restore = () => {
    const exit = enteredExit;
    enteredExit = null;
    if (exit) enqueue(exit);
  };

  const enter = () => {
    enqueue(async () => {
      if (!active) return;
      try {
        const wasFullscreen = await deps.isFullscreen();
        if (!active || wasFullscreen) return;
        await deps.setFullscreen(true);
        if (!active) {
          // Deactivated while entering: undo our own entry.
          await deps.setFullscreen(false).catch(() => {});
          return;
        }
        enteredExit = () => deps.setFullscreen(false);
        return;
      } catch {
        if (!active) return;
        // Fall through to the DOM Fullscreen API.
      }
      try {
        if (deps.isDomFullscreen()) return;
        await deps.requestDomFullscreen();
        if (!active) {
          if (deps.isDomFullscreen()) {
            await deps.exitDomFullscreen().catch(() => {});
          }
          return;
        }
        enteredExit = () => deps.exitDomFullscreen();
      } catch {
        // No fullscreen API available: keep the in-app overlay only.
      }
    });
  };

  return {
    setActive(next) {
      if (next === active) return;
      active = next;
      if (next) enter();
      else restore();
    },
    dispose() {
      active = false;
      restore();
    },
  };
}

async function tauriWindow() {
  const { getCurrentWindow } = await import("@tauri-apps/api/window");
  return getCurrentWindow();
}

function defaultDeps(): FullscreenDeps {
  return {
    isFullscreen: async () => (await tauriWindow()).isFullscreen(),
    setFullscreen: async (on) => {
      const win = await tauriWindow();
      await win.setFullscreen(on);
    },
    requestDomFullscreen: async () => {
      if (
        typeof document === "undefined" ||
        typeof document.documentElement?.requestFullscreen !== "function"
      ) {
        throw new Error("requestFullscreen 不可用");
      }
      await document.documentElement.requestFullscreen();
    },
    exitDomFullscreen: async () => {
      if (typeof document !== "undefined" && document.fullscreenElement) {
        await document.exitFullscreen();
      }
    },
    isDomFullscreen: () =>
      typeof document !== "undefined" && Boolean(document.fullscreenElement),
  };
}

/** Keep the desktop window in fullscreen while `active` is true. */
export function useScreeningFullscreen(active: boolean): void {
  const [controller] = useState(() =>
    createFullscreenController(defaultDeps()),
  );
  useEffect(() => {
    controller.setActive(active);
  }, [controller, active]);
  useEffect(() => () => controller.dispose(), [controller]);
}
