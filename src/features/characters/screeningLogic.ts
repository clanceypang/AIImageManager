/**
 * Pure selection / navigation helpers for the character screening view
 * (docs/13 §1–§2). Kept separate from the store so every rule can be tested
 * without React, IPC or the DOM.
 */

export interface IdLike {
  id: number;
}

export type DeleteScope = "selected" | "single";

export type CompareMode = "single" | "dual" | "quad";

export interface CompareSnapshot {
  mode: CompareMode;
  pinnedId: number | null;
  candidateId: number | null;
  quadStart: number;
}

export interface PickHistoryEntry {
  pickedIds: number[];
  anchorId: number | null;
  currentId: number | null;
  /** Optional compare-slot snapshot for full Ctrl+Z restoration after E replace (V3-12). */
  compare?: CompareSnapshot;
}

const DEFAULT_MAX_PICK_HISTORY = 100;

/** Toggle one id, preserving the order of the remaining selection. */
export function toggleId(ids: number[], id: number): number[] {
  return ids.includes(id) ? ids.filter((x) => x !== id) : [...ids, id];
}

/** Return true if two ordered id lists contain the exact same sequence. */
export function sameIds(a: number[], b: number[]): boolean {
  return a.length === b.length && a.every((id, i) => id === b[i]);
}

/** Append a pick-draft undo snapshot, bounded to `max` steps. */
export function pushPickHistory(
  history: PickHistoryEntry[],
  entry: PickHistoryEntry,
  max = DEFAULT_MAX_PICK_HISTORY,
): PickHistoryEntry[] {
  const next = [
    ...history,
    {
      pickedIds: [...entry.pickedIds],
      anchorId: entry.anchorId,
      currentId: entry.currentId,
      ...(entry.compare ? { compare: { ...entry.compare } } : {}),
    },
  ];
  return next.length > max ? next.slice(next.length - max) : next;
}

/** Pop the most recent pick-draft undo snapshot. */
export function popPickHistory(history: PickHistoryEntry[]): {
  entry: PickHistoryEntry | null;
  history: PickHistoryEntry[];
} {
  if (history.length === 0) return { entry: null, history };
  return {
    entry: history[history.length - 1],
    history: history.slice(0, -1),
  };
}

/**
 * Isolated delete-scope resolver (V3-03):
 * - Keyboard Delete / bottom trash button uses ONLY explicit `fileOpIds`
 *   (never `pickedIds` good-image drafts). Empty `fileOpIds` returns `null`.
 * - Right-click uses `deleteTargets(fileOpIds, contextId)` so right-clicking
 *   an image outside `fileOpIds` (even if it is in `pickedIds`) targets ONLY
 *   that single image.
 */
export function resolveIsolatedDeleteScope(
  fileOpIds: number[],
  contextId?: number,
): { ids: number[]; scope: DeleteScope } | null {
  if (contextId !== undefined) {
    return deleteTargets(fileOpIds, contextId);
  }
  if (fileOpIds.length === 0) return null;
  return { ids: [...fileOpIds], scope: "selected" };
}

/**
 * Return true when keyboard focus is on an element that owns its own key
 * handling (text inputs, selects, contentEditable, split separators, sliders).
 */
export function isShortcutOwnedByControl(
  el: Pick<HTMLElement, "tagName" | "isContentEditable" | "getAttribute"> | null,
): boolean {
  if (!el) return false;
  const tag = el.tagName;
  if (
    tag === "INPUT" ||
    tag === "TEXTAREA" ||
    tag === "SELECT" ||
    el.isContentEditable
  ) {
    return true;
  }
  const role = typeof el.getAttribute === "function" ? el.getAttribute("role") : null;
  return role === "separator" || role === "slider" || role === "combobox";
}

/**
 * Global App Ctrl+Z scope gate (V3-02): when the screening workbench is active,
 * plain Ctrl+Z belongs exclusively to the workbench pick-draft undo stack and
 * must never fall through to `undoLatestOp`.
 */
export function shouldDeferCtrlZToWorkbench(opts: {
  screeningActive: boolean;
  ctrlOrMeta: boolean;
  shiftKey: boolean;
  key: string;
}): boolean {
  return (
    opts.screeningActive &&
    opts.ctrlOrMeta &&
    !opts.shiftKey &&
    opts.key.toLowerCase() === "z"
  );
}

/**
 * Pure workbench keydown classifier (V3-02): respects IME, modals, inputs,
 * separators, Space repeat suppression, and Ctrl+Z exclusivity.
 */
export type WorkbenchKeyAction =
  | "none"
  | "prevent-only"
  | "undo-pick"
  | "select-all-picks"
  | "escape"
  | "step-prev"
  | "step-next"
  | "toggle-pick-current"
  | "delete"
  | "toggle-left-rail"
  | "toggle-right-rail"
  | "reset-layout"
  | "mode-single"
  | "mode-dual"
  | "mode-quad"
  | "compare-prev"
  | "compare-next"
  | "compare-replace";

export function classifyWorkbenchKey(opts: {
  key: string;
  code?: string;
  ctrlOrMeta: boolean;
  shiftKey: boolean;
  altKey: boolean;
  repeat: boolean;
  isComposing: boolean;
  defaultPrevented: boolean;
  modalOpen: boolean;
  ctxOpen: boolean;
  controlOwnsKey: boolean;
  interactiveNonTileButton: boolean;
}): WorkbenchKeyAction {
  if (opts.defaultPrevented || opts.isComposing || opts.modalOpen || opts.controlOwnsKey) {
    return "none";
  }
  if (opts.ctrlOrMeta && !opts.shiftKey && !opts.altKey) {
    const k = opts.key.toLowerCase();
    if (k === "z") return opts.repeat ? "prevent-only" : "undo-pick";
    if (k === "a") return opts.repeat ? "prevent-only" : "select-all-picks";
    return "none";
  }
  if (opts.ctrlOrMeta || opts.altKey) return "none";
  if (opts.key === "Escape") return "escape";
  if (opts.ctxOpen) return "none";
  if (opts.key === "ArrowLeft" || opts.key === "ArrowUp") return "step-prev";
  if (opts.key === "ArrowRight" || opts.key === "ArrowDown") return "step-next";
  if (!opts.shiftKey) {
    const lower = opts.key.toLowerCase();
    if (lower === "q") return opts.repeat ? "prevent-only" : "toggle-left-rail";
    if (lower === "w") return opts.repeat ? "prevent-only" : "toggle-right-rail";
    if (opts.key === "Home") return opts.repeat ? "prevent-only" : "reset-layout";
    if (opts.key === "1") return opts.repeat ? "prevent-only" : "mode-single";
    if (opts.key === "2") return opts.repeat ? "prevent-only" : "mode-dual";
    if (opts.key === "4") return opts.repeat ? "prevent-only" : "mode-quad";
    if (lower === "a") return "compare-prev";
    if (lower === "d") return "compare-next";
    if (lower === "e") return opts.repeat ? "prevent-only" : "compare-replace";
  }
  if (opts.key === " " || opts.code === "Space") {
    if (opts.interactiveNonTileButton) return "none";
    return opts.repeat ? "prevent-only" : "toggle-pick-current";
  }
  if (opts.key === "Delete") {
    return opts.repeat ? "prevent-only" : "delete";
  }
  return "none";
}

/**
 * Dual-image and quad-image slot resolution helpers (V3-12 / V3-13).
 * Strict uniqueness invariant: no two visible compare slots ever duplicate the same asset ID.
 */
export function resolveDualCandidate(
  assets: IdLike[],
  pinnedId: number | null,
  preferredId: number | null,
): number | null {
  if (assets.length < 2) return null;
  if (
    preferredId !== null &&
    preferredId !== pinnedId &&
    assets.some((a) => a.id === preferredId)
  ) {
    return preferredId;
  }
  const pinnedIdx =
    pinnedId !== null ? assets.findIndex((a) => a.id === pinnedId) : -1;
  if (pinnedIdx >= 0) {
    for (let i = pinnedIdx + 1; i < assets.length; i++) {
      if (assets[i].id !== pinnedId) return assets[i].id;
    }
    for (let i = pinnedIdx - 1; i >= 0; i--) {
      if (assets[i].id !== pinnedId) return assets[i].id;
    }
  }
  return assets.find((a) => a.id !== pinnedId)?.id ?? null;
}

export function stepDualCandidate(
  assets: IdLike[],
  pinnedId: number | null,
  candidateId: number | null,
  delta: -1 | 1,
): { nextId: number | null; needsLoadMore: boolean } {
  if (assets.length < 2) return { nextId: null, needsLoadMore: false };
  const startIdx =
    candidateId !== null
      ? assets.findIndex((a) => a.id === candidateId)
      : pinnedId !== null
        ? assets.findIndex((a) => a.id === pinnedId)
        : -1;
  let i = startIdx + delta;
  while (i >= 0 && i < assets.length) {
    if (assets[i].id !== pinnedId) {
      return { nextId: assets[i].id, needsLoadMore: false };
    }
    i += delta;
  }
  return { nextId: null, needsLoadMore: delta > 0 };
}

/**
 * Build up to 4 strictly unique slot IDs for quad compare (V3-13).
 * Slot 0 holds `pinnedId` (if present); slots 1..3 hold distinct candidates from
 * `quadStart` onward. When fewer than 4 unique images exist, unused slots are `null`.
 */
export function resolveQuadSlots(
  assets: IdLike[],
  quadStart: number,
  pinnedId: number | null,
): [number | null, number | null, number | null, number | null] {
  const slots: [number | null, number | null, number | null, number | null] = [
    null,
    null,
    null,
    null,
  ];
  if (assets.length === 0) return slots;
  const hasPinned =
    pinnedId !== null && assets.some((a) => a.id === pinnedId);
  const used = new Set<number>();
  let cursor = 0;
  if (hasPinned && pinnedId !== null) {
    slots[0] = pinnedId;
    used.add(pinnedId);
    cursor = 1;
  }
  const pool = assets.filter((a) => !used.has(a.id));
  const needed = 4 - cursor;
  if (pool.length === 0 || needed <= 0) return slots;
  const maxStart = Math.max(0, pool.length - needed);
  const start = Math.max(0, Math.min(Math.floor(quadStart), maxStart));
  for (let i = start; i < pool.length && cursor < 4; i++) {
    const id = pool[i].id;
    if (!used.has(id)) {
      used.add(id);
      slots[cursor++] = id;
    }
  }
  return slots;
}

/**
 * Three-pane screening layout preferences and narrow-window clamping (V3-10).
 */
export const SCREENING_LAYOUT_STORAGE_KEY = "aiimage.screening.layout.v1";
export const DEFAULT_LEFT_RAIL_WIDTH = 260;
export const DEFAULT_RIGHT_RAIL_WIDTH = 228;
export const MIN_LEFT_RAIL_WIDTH = 160;
export const MAX_LEFT_RAIL_WIDTH = 520;
export const MIN_RIGHT_RAIL_WIDTH = 160;
export const MAX_RIGHT_RAIL_WIDTH = 420;
export const MIN_CENTER_STAGE_WIDTH = 340;
export const SPLITTER_WIDTH = 8;

export interface ScreeningLayoutPrefs {
  leftOpen: boolean;
  rightOpen: boolean;
  leftWidth: number;
  rightWidth: number;
}

export const DEFAULT_SCREENING_LAYOUT: ScreeningLayoutPrefs = {
  leftOpen: true,
  rightOpen: true,
  leftWidth: DEFAULT_LEFT_RAIL_WIDTH,
  rightWidth: DEFAULT_RIGHT_RAIL_WIDTH,
};

function clampNum(val: number, min: number, max: number): number {
  if (!Number.isFinite(val)) return min;
  return Math.min(max, Math.max(min, val));
}

export function clampScreeningPaneWidths(opts: {
  containerWidth: number;
  leftWidth: number;
  rightWidth: number;
  leftOpen: boolean;
  rightOpen: boolean;
}): { left: number; right: number; center: number } {
  const cw = Math.max(0, opts.containerWidth);
  const splitters =
    (opts.leftOpen ? SPLITTER_WIDTH : 0) + (opts.rightOpen ? SPLITTER_WIDTH : 0);
  let left = opts.leftOpen
    ? clampNum(opts.leftWidth, MIN_LEFT_RAIL_WIDTH, MAX_LEFT_RAIL_WIDTH)
    : 0;
  let right = opts.rightOpen
    ? clampNum(opts.rightWidth, MIN_RIGHT_RAIL_WIDTH, MAX_RIGHT_RAIL_WIDTH)
    : 0;

  const budget = Math.max(0, cw - MIN_CENTER_STAGE_WIDTH - splitters);
  if (left + right > budget) {
    if (opts.leftOpen && opts.rightOpen) {
      const minSum = MIN_LEFT_RAIL_WIDTH + MIN_RIGHT_RAIL_WIDTH;
      if (budget <= minSum) {
        const half = Math.floor(budget / 2);
        left = Math.max(0, half);
        right = Math.max(0, budget - left);
      } else {
        const extraBudget = budget - minSum;
        const leftExtra = Math.max(0, left - MIN_LEFT_RAIL_WIDTH);
        const rightExtra = Math.max(0, right - MIN_RIGHT_RAIL_WIDTH);
        const extraSum = leftExtra + rightExtra;
        if (extraSum > 0) {
          const scale = extraBudget / extraSum;
          left = MIN_LEFT_RAIL_WIDTH + Math.floor(leftExtra * scale);
          right = MIN_RIGHT_RAIL_WIDTH + Math.floor(rightExtra * scale);
        } else {
          left = MIN_LEFT_RAIL_WIDTH;
          right = MIN_RIGHT_RAIL_WIDTH;
        }
      }
    } else if (opts.leftOpen) {
      left = Math.max(0, Math.min(left, budget));
    } else if (opts.rightOpen) {
      right = Math.max(0, Math.min(right, budget));
    }
  }

  const finalLeft = Math.round(left);
  const finalRight = Math.round(right);
  const center = Math.max(0, Math.round(cw - finalLeft - finalRight - splitters));
  return { left: finalLeft, right: finalRight, center };
}

export function readScreeningLayout(
  storage?: Pick<Storage, "getItem"> | null,
): ScreeningLayoutPrefs {
  try {
    const store =
      storage !== undefined
        ? storage
        : typeof window !== "undefined"
          ? window.localStorage
          : null;
    const raw = store?.getItem(SCREENING_LAYOUT_STORAGE_KEY);
    if (!raw) return { ...DEFAULT_SCREENING_LAYOUT };
    const parsed = JSON.parse(raw) as Partial<ScreeningLayoutPrefs>;
    return {
      leftOpen:
        typeof parsed.leftOpen === "boolean"
          ? parsed.leftOpen
          : DEFAULT_SCREENING_LAYOUT.leftOpen,
      rightOpen:
        typeof parsed.rightOpen === "boolean"
          ? parsed.rightOpen
          : DEFAULT_SCREENING_LAYOUT.rightOpen,
      leftWidth:
        typeof parsed.leftWidth === "number" && Number.isFinite(parsed.leftWidth)
          ? clampNum(parsed.leftWidth, MIN_LEFT_RAIL_WIDTH, MAX_LEFT_RAIL_WIDTH)
          : DEFAULT_SCREENING_LAYOUT.leftWidth,
      rightWidth:
        typeof parsed.rightWidth === "number" && Number.isFinite(parsed.rightWidth)
          ? clampNum(parsed.rightWidth, MIN_RIGHT_RAIL_WIDTH, MAX_RIGHT_RAIL_WIDTH)
          : DEFAULT_SCREENING_LAYOUT.rightWidth,
    };
  } catch {
    return { ...DEFAULT_SCREENING_LAYOUT };
  }
}

export function writeScreeningLayout(
  prefs: ScreeningLayoutPrefs,
  storage?: Pick<Storage, "setItem"> | null,
): void {
  try {
    const store =
      storage !== undefined
        ? storage
        : typeof window !== "undefined"
          ? window.localStorage
          : null;
    store?.setItem(
      SCREENING_LAYOUT_STORAGE_KEY,
      JSON.stringify({
        leftOpen: Boolean(prefs.leftOpen),
        rightOpen: Boolean(prefs.rightOpen),
        leftWidth: Math.round(
          clampNum(prefs.leftWidth, MIN_LEFT_RAIL_WIDTH, MAX_LEFT_RAIL_WIDTH),
        ),
        rightWidth: Math.round(
          clampNum(prefs.rightWidth, MIN_RIGHT_RAIL_WIDTH, MAX_RIGHT_RAIL_WIDTH),
        ),
      }),
    );
  } catch {
    /* localStorage unavailable */
  }
}

/**
 * Shift range: append every id in [anchor..target] that is not already
 * selected. Existing selection outside the range is preserved and overlaps
 * are counted once.
 */
export function addRange(selected: number[], range: number[]): number[] {
  const seen = new Set(selected);
  const out = [...selected];
  for (const id of range) {
    if (!seen.has(id)) {
      seen.add(id);
      out.push(id);
    }
  }
  return out;
}

/** Inclusive ids between two assets in the currently listed order. */
export function rangeIds(assets: IdLike[], fromId: number, toId: number): number[] {
  const a = assets.findIndex((x) => x.id === fromId);
  const b = assets.findIndex((x) => x.id === toId);
  if (a < 0 || b < 0) return [];
  const [lo, hi] = a < b ? [a, b] : [b, a];
  return assets.slice(lo, hi + 1).map((x) => x.id);
}

/**
 * Right-click delete scope: clicking an already selected image targets the
 * whole selection; clicking an unselected image targets only that image and
 * leaves the existing selection untouched.
 */
export function deleteTargets(
  selected: number[],
  contextId: number,
): { ids: number[]; scope: DeleteScope } {
  if (selected.includes(contextId)) {
    return { ids: [...selected], scope: "selected" };
  }
  return { ids: [contextId], scope: "single" };
}

/**
 * Current image after some assets were moved away: keep the current image if
 * it is still present, otherwise show the next remaining image (falling back
 * to the previous one at the end of the list).
 */
export function nextCurrentAfterRemoval(
  assets: IdLike[],
  currentId: number | null,
  removed: Set<number>,
): number | null {
  if (currentId !== null && !removed.has(currentId)) return currentId;
  if (assets.length === 0) return null;
  if (assets.every((a) => removed.has(a.id))) return null;
  const idx = currentId === null ? -1 : assets.findIndex((a) => a.id === currentId);
  if (idx >= 0) {
    for (let i = idx + 1; i < assets.length; i++) {
      if (!removed.has(assets[i].id)) return assets[i].id;
    }
    for (let i = idx - 1; i >= 0; i--) {
      if (!removed.has(assets[i].id)) return assets[i].id;
    }
  }
  return assets.find((a) => !removed.has(a.id))?.id ?? null;
}

/** Keep only ids that still exist, preserving selection order. */
export function keepPresent(selected: number[], assets: IdLike[]): number[] {
  const present = new Set(assets.map((a) => a.id));
  return selected.filter((id) => present.has(id));
}

/** Select every asset currently listed in the screening view. */
export function selectAllIds(assets: IdLike[]): number[] {
  return assets.map((a) => a.id);
}

/** Invert selection across the currently listed assets. */
export function invertIds(assets: IdLike[], selected: number[]): number[] {
  const sel = new Set(selected);
  return assets.filter((a) => !sel.has(a.id)).map((a) => a.id);
}
