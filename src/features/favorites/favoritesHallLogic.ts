import type { AssetDto } from "@/lib/ipc";

export type SlideshowMode = "sequential" | "random";

export const SLIDESHOW_SPEEDS = [2000, 4000, 6000, 8000] as const;
export type SlideshowSpeedMs = (typeof SLIDESHOW_SPEEDS)[number];

/** Strictly filter to actively favorited assets (favorite === 1); never mix ordinary-kept items. */
export function filterFavoriteOnly(items: readonly AssetDto[]): AssetDto[] {
  return items.filter((a) => a.favorite === 1);
}

/**
 * Resolve optional explicit artwork title.
 * Per V3-18: never fabricate a title from raw filenames; return null so the
 * title area auto-hides when no custom title is set.
 */
export function extractArtworkTitle(
  asset: AssetDto | null | undefined,
  customTitles?: Readonly<Record<number, string>>,
): string | null {
  if (!asset || !customTitles) return null;
  const raw = customTitles[asset.id];
  if (typeof raw !== "string") return null;
  const trimmed = raw.trim();
  return trimmed.length > 0 ? trimmed : null;
}

/**
 * Pick the next index for sequential or non-repeating random slideshow.
 * When count <= 1, always returns 0 (caller should also disable playback).
 */
export function pickNextSlideshowIndex(
  count: number,
  currentIndex: number,
  mode: SlideshowMode,
  rand: () => number = Math.random,
): number {
  if (count <= 1) return 0;
  const safeCur =
    currentIndex >= 0 && currentIndex < count ? currentIndex : 0;
  if (mode === "sequential") {
    return (safeCur + 1) % count;
  }
  const offset = Math.floor(Math.min(0.999999, Math.max(0, rand())) * (count - 1));
  return offset >= safeCur ? offset + 1 : offset;
}

/**
 * Compute the next active asset ID after removing an un-favorited item:
 * prefers the item taking the same slot, otherwise falls back to the previous
 * item, or null when the collection becomes empty.
 */
export function nextActiveIdAfterRemoval(
  items: readonly AssetDto[],
  removedId: number,
): number | null {
  const idx = items.findIndex((a) => a.id === removedId);
  if (idx < 0) return items[0]?.id ?? null;
  const remaining = items.filter((a) => a.id !== removedId);
  if (remaining.length === 0) return null;
  const nextIdx = Math.min(idx, remaining.length - 1);
  return remaining[nextIdx]?.id ?? null;
}

export type HallKeyAction =
  | "close"
  | "toggle_chrome"
  | "toggle_play"
  | "prev"
  | "next"
  | "toggle_favorite"
  | null;

/** Pure key-routing helper for Favorites Hall (V3-18 keyboard isolation). */
export function resolveHallKeyAction(input: {
  key: string;
  ctrlKey?: boolean;
  metaKey?: boolean;
  altKey?: boolean;
  typing?: boolean;
  itemCount: number;
}): HallKeyAction {
  if (input.key === "Escape") return "close";
  if (input.typing || input.ctrlKey || input.metaKey || input.altKey) {
    return null;
  }
  const lower = input.key.toLowerCase();
  if (lower === "h") return "toggle_chrome";
  if (input.key === " ") return input.itemCount > 1 ? "toggle_play" : null;
  if (input.key === "ArrowLeft") return input.itemCount > 1 ? "prev" : null;
  if (input.key === "ArrowRight") return input.itemCount > 1 ? "next" : null;
  if (lower === "f") return input.itemCount > 0 ? "toggle_favorite" : null;
  return null;
}

export interface SlideshowHost {
  setIntervalFn: (fn: () => void, ms: number) => number;
  clearIntervalFn: (id: number) => void;
  addBlurListener: (fn: () => void) => void;
  removeBlurListener: (fn: () => void) => void;
  addVisibilityListener: (fn: () => void) => void;
  removeVisibilityListener: (fn: () => void) => void;
  isHidden: () => boolean;
}

/**
 * Slideshow lifecycle controller guaranteeing zero leaked timers on pause,
 * window blur, document hidden, close, or component unmount (V3-18).
 */
export function createSlideshowController(
  host: SlideshowHost,
  onTick: () => void,
  onAutoStop: () => void,
) {
  let timerId: number | null = null;
  let listening = false;

  const stop = () => {
    if (timerId !== null) {
      host.clearIntervalFn(timerId);
      timerId = null;
    }
    if (listening) {
      host.removeBlurListener(handleBlur);
      host.removeVisibilityListener(handleVisibility);
      listening = false;
    }
  };

  const handleBlur = () => {
    stop();
    onAutoStop();
  };

  const handleVisibility = () => {
    if (host.isHidden()) {
      stop();
      onAutoStop();
    }
  };

  const start = (intervalMs: number) => {
    stop();
    timerId = host.setIntervalFn(onTick, intervalMs);
    host.addBlurListener(handleBlur);
    host.addVisibilityListener(handleVisibility);
    listening = true;
  };

  return {
    start,
    stop,
    dispose: stop,
    isRunning: () => timerId !== null,
  };
}
