/**
 * Standalone IPC wrapper for the character screening view (docs/13 §1–§2).
 *
 * Every call reuses an existing, guarded command from `@/lib/ipc`; nothing
 * new is registered in Rust. Keeping the wrappers in one feature-local module
 * lets the store be tested against a single mock and documents exactly which
 * backend capability each screening action depends on.
 *
 * Known backend gaps (reported, not worked around by touching files directly):
 * - `trash_assets` returns only an op id (or an error when nothing moved).
 *   Per-item outcomes are read back through `ops_op_items`; if that is
 *   unavailable the store falls back to re-listing the active character.
 * - `assets_set_favorite_many` is a single transaction with no per-item result;
 *   a failure is all-or-nothing.
 */
import {
  assetsList,
  assetsSetFavoriteMany,
  charactersCreate,
  getSetting,
  keepsConfirm,
  keepsRevoke,
  opsAssign,
  opsOpItems,
  revealAsset,
  revealInExplorer,
  screeningDraftClear,
  screeningDraftLoad,
  screeningDraftSave,
  screeningDraftsSummary,
  setSetting,
  trashAssets,
  trashRestore,
  type AssetDto,
  type AssetListResult,
  type AssignResult,
  type KeepAssetInput,
  type KeepConfirmResult,
  type KeepRevokeResult,
  type OpItemDto,
  type ScreeningDraftLoadResult,
  type ScreeningDraftSaveInput,
  type ScreeningDraftSaveResult,
  type ScreeningDraftSummaryDto,
} from "@/lib/ipc";

export interface ScreeningListParams {
  folder: string;
  favorite?: boolean | null;
  minRating?: number | null;
  limit: number;
  offset: number;
}

export async function listScreeningAssets(
  params: ScreeningListParams,
): Promise<AssetListResult> {
  return assetsList({
    folder: params.folder,
    favorite: params.favorite ?? null,
    minRating: params.minRating ?? null,
    limit: params.limit,
    offset: params.offset,
  });
}

/** Move the given assets into the recycle bin (returns the op id). */
export async function trashScreeningAssets(assetIds: number[]): Promise<string> {
  return trashAssets(assetIds);
}

/** Per-item journal rows for an operation (outcome + failure reason). */
export async function screeningTrashItems(opId: string): Promise<OpItemDto[]> {
  return opsOpItems(opId);
}

/** Restore a recycle batch (undo entry for the screening result banner). */
export async function restoreScreeningTrash(opId: string): Promise<number> {
  return trashRestore(opId);
}

/** Assign selected assets to a character; reports moved / skipped / failed ids. */
export async function assignScreeningAssets(
  assetIds: number[],
  targetChar: string,
): Promise<AssignResult> {
  return opsAssign(assetIds, targetChar);
}

/** Mark the given assets as favorite (idempotent, one transaction). */
export async function favoriteScreeningAssets(assetIds: number[]): Promise<void> {
  return assetsSetFavoriteMany(assetIds);
}

/** Confirm reviewed pick draft as ordinary keeps (decoupled from favorite). */
export async function confirmScreeningKeeps(
  items: KeepAssetInput[],
  scopeKey?: string | null,
  clientRequestId?: string | null,
): Promise<KeepConfirmResult> {
  return keepsConfirm(items, scopeKey, clientRequestId);
}

/** Explicitly revoke ordinary keeps without touching original files or favorite. */
export async function revokeScreeningKeeps(
  assetIds: number[],
): Promise<KeepRevokeResult> {
  return keepsRevoke(assetIds);
}

/** Save single-scope screening resume draft with optimistic version guard (V3-07). */
export async function saveScreeningDraft(
  input: ScreeningDraftSaveInput,
): Promise<ScreeningDraftSaveResult> {
  return screeningDraftSave(input);
}

/** Load & reconcile single-scope screening resume draft (V3-07). */
export async function loadScreeningDraft(
  scopeKey: string,
): Promise<ScreeningDraftLoadResult> {
  return screeningDraftLoad(scopeKey);
}

/** Clear single-scope screening resume draft (V3-07). */
export async function clearScreeningDraft(scopeKey: string): Promise<boolean> {
  return screeningDraftClear(scopeKey);
}

/** List saved screening drafts in the active library (V3-07). */
export async function listScreeningDrafts(): Promise<
  ScreeningDraftSummaryDto[]
> {
  return screeningDraftsSummary();
}

/** Reveal the exact asset by id + content hash inside the active library. */
export async function revealScreeningAsset(
  assetId: number,
  hash: string,
): Promise<void> {
  return revealAsset(assetId, hash);
}

/** Fallback when the asset has no content hash yet; path comes from the DTO. */
export async function revealScreeningPath(path: string): Promise<void> {
  return revealInExplorer(path);
}

/** Create a target character when assigning to a name that does not exist yet. */
export async function createScreeningCharacter(name: string): Promise<string> {
  return charactersCreate(name);
}

/** Settings key: press Space to toggle then advance (default on). */
export const SCREEN_SPACE_ADVANCE_KEY = "screen_space_advance";

/** Missing / any value other than "0" means enabled (default on). */
export async function readSpaceAdvance(): Promise<boolean> {
  const value = await getSetting(SCREEN_SPACE_ADVANCE_KEY);
  return value !== "0";
}

export async function writeSpaceAdvance(on: boolean): Promise<void> {
  await setSetting(SCREEN_SPACE_ADVANCE_KEY, on ? "1" : "0");
}

export type { AssetDto };
