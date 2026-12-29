import { invoke as tauriInvoke } from "@tauri-apps/api/core";
import { runGuarded } from "@/lib/taskGate";

function invoke<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  return runGuarded(command, () => tauriInvoke<T>(command, args));
}

/**
 * Typed bridge to the Rust command layer.
 *
 * Keep these bindings synchronized with the Rust command signatures.
 */

export async function getVersion(): Promise<string> {
  return invoke<string>("get_version");
}

export async function getSetting(key: string): Promise<string | null> {
  return invoke<string | null>("get_setting", { key });
}

export async function setSetting(key: string, value: string): Promise<void> {
  return invoke<void>("set_setting", { key, value });
}

/* ---------------- library (M1) ---------------- */

export interface AssetDto {
  id: number;
  rel_path: string;
  path: string;
  folder: string;
  filename: string;
  ext: string;
  size: number;
  mtime: number;
  width: number;
  height: number;
  content_hash: string | null;
  rating: number;
  favorite: number;
  /** Ordinary keep ("普通保留") flag (0/1), decoupled from `favorite` (D2). */
  kept?: number;
  /** True when the file content changed in place since keep confirmation. */
  keep_content_changed?: boolean;
}

export interface AssetListResult {
  items: AssetDto[];
  total: number;
}

export interface FolderDto {
  name: string;
  count: number;
}

export interface ScanStats {
  count: number;
  inserted?: number;
  claimed?: number;
  missing?: number;
  unchanged?: number;
  /** True when this scan committed a switch of the active library root. */
  switched?: boolean;
}

export async function scanLibrary(root: string): Promise<ScanStats> {
  const stats = await invoke<ScanStats>("scan_library", { root });
  if (typeof window !== "undefined") window.dispatchEvent(new Event("public-library-change"));
  return stats;
}

export async function assetsList(params: {
  folder?: string | null;
  tag?: string | null;
  search?: string | null;
  favorite?: boolean | null;
  kept?: boolean | null;
  collectionId?: number | null;
  minRating?: number | null;
  limit?: number;
  offset?: number;
}): Promise<AssetListResult> {
  return invoke<AssetListResult>("assets_list", {
    folder: params.folder ?? null,
    tag: params.tag ?? null,
    search: params.search ?? null,
    favorite: params.favorite ?? null,
    kept: params.kept ?? null,
    collectionId: params.collectionId ?? null,
    minRating: params.minRating ?? null,
    limit: params.limit ?? 200,
    offset: params.offset ?? 0,
  });
}

/* ---------------- ordinary keep ("普通保留", docs/22 V3-05/06) ---------------- */

export interface KeepAssetInput {
  asset_id: number;
  expected_hash?: string | null;
}

export interface KeepRejectedItem {
  asset_id: number;
  reason: "not_found" | "wrong_library" | "inactive" | "content_changed" | string;
  message: string;
}

export interface KeepConfirmResult {
  root_id: number;
  batch_id: string;
  requested: number;
  effective_total: number;
  newly_kept: number;
  already_kept: number;
  rejected: KeepRejectedItem[];
}

export interface KeepRevokeResult {
  root_id: number;
  requested: number;
  revoked: number;
  still_favorited_ids: number[];
}

export interface KeepSummaryDto {
  root_id: number;
  active_kept_count: number;
  active_favorite_count: number;
}

export async function keepsConfirm(
  items: KeepAssetInput[],
  scopeKey?: string | null,
  clientRequestId?: string | null,
): Promise<KeepConfirmResult> {
  return invoke<KeepConfirmResult>("keeps_confirm", {
    items,
    scopeKey: scopeKey ?? null,
    clientRequestId: clientRequestId ?? null,
  });
}

export async function keepsRevoke(
  assetIds: number[],
): Promise<KeepRevokeResult> {
  return invoke<KeepRevokeResult>("keeps_revoke", { assetIds });
}

export async function keepsSummary(): Promise<KeepSummaryDto> {
  return invoke<KeepSummaryDto>("keeps_summary");
}

/* ---------------- screening resume drafts (docs/22 V3-07) ---------------- */

export interface ScreeningDraftItemInput {
  asset_id: number;
  content_hash: string | null;
  rel_path: string;
  filename: string;
  size: number;
  mtime: number;
}

export interface ScreeningDraftSaveInput {
  scope_key: string;
  character_name: string;
  filter_scope: "all" | "favorite" | "rating4";
  expected_version: number | null;
  current: ScreeningDraftItemInput | null;
  anchor_asset_id: number | null;
  scroll_top: number;
  loaded_count: number;
  total_snapshot: number;
  items: ScreeningDraftItemInput[];
}

export interface ScreeningDraftSaveResult {
  root_id: number;
  scope_key: string;
  version: number;
  saved_count: number;
  updated_at: number;
}

export interface ScreeningDraftIssue {
  asset_id: number;
  filename: string;
  rel_path: string;
  kind: "relocated" | "moved_out_of_scope" | "content_changed" | "missing" | string;
  message: string;
}

export interface ScreeningDraftLoadResult {
  root_id: number;
  scope_key: string;
  found: boolean;
  version: number;
  valid_picked_ids: number[];
  resolved_current_id: number | null;
  resolved_current_index: number | null;
  recommended_limit: number;
  anchor_asset_id: number | null;
  scroll_top: number;
  updated_at: number | null;
  issues: ScreeningDraftIssue[];
}

export interface ScreeningDraftSummaryDto {
  root_id: number;
  scope_key: string;
  character_name: string;
  filter_scope: string;
  picked_count: number;
  updated_at: number;
}

export async function screeningDraftSave(
  input: ScreeningDraftSaveInput,
): Promise<ScreeningDraftSaveResult> {
  return invoke<ScreeningDraftSaveResult>("screening_draft_save", { input });
}

export async function screeningDraftLoad(
  scopeKey: string,
): Promise<ScreeningDraftLoadResult> {
  return invoke<ScreeningDraftLoadResult>("screening_draft_load", { scopeKey });
}

export async function screeningDraftClear(scopeKey: string): Promise<boolean> {
  return invoke<boolean>("screening_draft_clear", { scopeKey });
}

export async function screeningDraftsSummary(): Promise<
  ScreeningDraftSummaryDto[]
> {
  return invoke<ScreeningDraftSummaryDto[]>("screening_drafts_summary");
}

/* ---------------- tags (M3) ---------------- */

export interface TagDto {
  name: string;
  count: number;
}

export async function tagsList(): Promise<TagDto[]> {
  return invoke<TagDto[]>("tags_list");
}

export async function assetTagsGet(assetId: number): Promise<string[]> {
  return invoke<string[]>("asset_tags_get", { assetId });
}

export async function assetTagsSet(assetId: number, tags: string[]): Promise<void> {
  return invoke<void>("asset_tags_set", { assetId, tags });
}

/* ---------------- AI (M4) ---------------- */

export interface AiModelFileStatus {
  role: string;
  label: string;
  filename: string;
  exists: boolean;
  size: number;
}

export interface AiStatus {
  available: boolean;
  python: string | null;
  models: string | null;
  reason: string | null;
  model_version?: string;
  model_files?: AiModelFileStatus[];
  active_model_id?: string | null;
  active_model_name?: string | null;
  active_model_kind?: string | null;
  active_model_fingerprint?: string | null;
  active_model_dim?: number | null;
}

export interface RefDecodeFailure {
  id?: number | null;
  filename: string;
  code: string;
  reason: string;
}

export interface AiCandidate {
  char: string;
  score: number;
}

export interface AiItemError {
  code?: string;
  message?: string;
  detail?: string;
}

export interface AiIdentifyResult {
  id: number;
  face: boolean;
  candidates: AiCandidate[];
  /** ok | no_face | error (older saved results may omit this). */
  status?: string;
  /** Present when status == "error" (read/decode failure, not "no face"). */
  error?: AiItemError | string | null;
}

export interface AiClusterGroup {
  items: number[];
  size: number;
  similarity?: number | null;
}

export interface AiDecodeFailure {
  id?: number | null;
  code?: string;
  reason?: string;
}

export interface AiClusterRunData {
  groups: AiClusterGroup[];
  assets?: AiAssetMap;
  mode?: string;
  no_face?: number[];
  decode_failed?: AiDecodeFailure[];
  doubtful?: number[];
  invalid?: number[];
  threshold?: number;
  max_group_size?: number;
}

/** Lightweight asset snapshot attached to AI results for rendering. */
export interface AiAssetSnap {
  filename: string;
  folder: string;
  content_hash: string | null;
}

export type AiAssetMap = Record<string, AiAssetSnap>;

export async function aiStatus(): Promise<AiStatus> {
  return invoke<AiStatus>("ai_status");
}

export interface ReferencePerson {
  name: string;
  cover_hash?: string | null;
  library: number;
  same_sample: boolean | null;
  snapshot: { used: number; skipped: number | null; failed: number | null } | null;
}

export interface ReferenceStatus {
  people?: ReferencePerson[];
  sample_limit?: number;
  details_available?: boolean;
  state: "ready" | "missing" | "stale";
  action: "build" | "rebuild" | "update" | "none";
  message: string | null;
  usable?: boolean;
  total: number;
  affected: number;
  examples: string[];
  images: number;
  chars: number;
  skipped: number;
  created_at: number;
  planned_images?: number;
  classified_images?: number;
  manifest_model_version?: string | null;
  current_model_version?: string;
  reference_file_exists?: boolean;
  reference_file_size?: number;
  reference_format?: "incremental" | "legacy" | "none" | string;
  decode_failed_count?: number;
  decode_failed_examples?: RefDecodeFailure[];
}
export const aiReferenceStatus = (includePeople = false) =>
  invoke<ReferenceStatus>("ai_reference_status", { includePeople });
export const systemTextScale = () => invoke<number>("system_text_scale");

export interface ReferenceBuildResult {
  reused?: number;
  unchanged?: boolean;
  chars: number;
  images: number;
  skipped: number;
  decode_failed_count?: number;
  decode_failed_examples?: RefDecodeFailure[];
  warning?: string | null;
}

export async function aiBuildReference(): Promise<ReferenceBuildResult> {
  return invoke("ai_build_reference");
}

export async function aiIdentify(
  assetIds: number[],
  topK = 5,
  seriesId?: string,
): Promise<{ results: AiIdentifyResult[]; assets?: AiAssetMap }> {
  return invoke("ai_identify", { assetIds, topK, seriesId });
}

export async function aiCluster(
  assetIds: number[],
  minClusterSize = 2,
  options?: { mode?: "conservative" | "default" | null; minSimilarity?: number | null },
): Promise<AiClusterRunData> {
  return invoke("ai_cluster", {
    assetIds,
    minClusterSize,
    ...(options?.mode ? { mode: options.mode } : {}),
    ...(options?.minSimilarity != null
      ? { minSimilarity: options.minSimilarity }
      : {}),
  });
}

export async function aiLatestRuns(): Promise<{
  identify: { results: AiIdentifyResult[]; assets?: AiAssetMap } | null;
  cluster: AiClusterRunData | null;
  calibrate: AiCalibration | null;
}> {
  return invoke("ai_latest_runs");
}

export interface AiCalibration {
  total: number;
  chars: number;
  top1: number;
  top3: number;
  per_char: { char: string; n: number; threshold: number }[];
  curve: { threshold: number; coverage: number; precision: number }[];
  note?: string;
  /** Images that read/decoded failed (excluded from evaluation, not "no face"). */
  decode_failed?: AiDecodeFailure[];
  /** Images with no detected face (excluded from evaluation). */
  no_face?: number[];
  /** Active/target model metadata (added by model management). */
  model_id?: string;
  model_name?: string;
  model_kind?: string;
  model_fingerprint?: string;
  model_embed_dim?: number;
  read_only?: boolean;
  sample_source?: string;
  auto_apply?: boolean;
}

/* ---------------- AI model management (⑦) ---------------- */

export interface AiModelFileView {
  role: string;
  path: string;
  exists: boolean;
  size: number;
  sha256: string;
}

export interface AiModelReferenceSummary {
  state: string;
  usable: boolean;
  message: string | null;
  action?: string;
  images: number;
  chars: number;
  planned_images?: number;
  classified_images?: number;
  created_at: number;
  manifest_model_version?: string | null;
  current_model_version?: string;
  decode_failed_count?: number;
}

export interface AiModelView {
  id: string;
  name: string;
  kind: string;
  preprocess_version: string;
  embed_dim: number;
  fingerprint: string;
  fingerprint_short: string;
  builtin: boolean;
  source: "builtin" | "imported" | string;
  installed_at?: number | null;
  ready: boolean;
  active: boolean;
  total_size: number;
  version?: string | null;
  license?: string | null;
  notes?: string | null;
  url?: string | null;
  files: AiModelFileView[];
  reference: AiModelReferenceSummary;
  error?: string;
}

export interface AiSwitchState {
  state: string;
  phase?: string;
  target_id?: string | null;
  target_name?: string | null;
  from_id?: string | null;
  from_name?: string | null;
  done?: number;
  total?: number;
  percent?: number;
  started_at?: number;
  finished_at?: number;
  error?: string | null;
  reference_state?: string | null;
  model_fingerprint?: string | null;
  kind?: string | null;
}

export interface AiModelsInfo {
  models: AiModelView[];
  active_id: string;
  previous_id: string | null;
  previous: AiModelView | null;
  switch: AiSwitchState | null;
  supported_kinds: string[];
  supported_preprocess: string[];
}

export interface AiModelSwitchStatus {
  active_id: string;
  previous_id: string | null;
  switch: AiSwitchState | null;
  in_progress: boolean;
  building: boolean;
}

export async function aiModelsList(): Promise<AiModelsInfo> {
  return invoke<AiModelsInfo>("ai_models_list");
}

export async function aiModelImport(path: string): Promise<AiModelView> {
  return invoke<AiModelView>("ai_model_import", { path });
}

export async function aiModelDelete(modelId: string): Promise<{ removed: boolean; id: string }> {
  return invoke("ai_model_delete", { modelId });
}

export async function aiModelSwitch(modelId: string): Promise<{
  accepted: boolean;
  target_id: string;
  from_id: string;
}> {
  return invoke("ai_model_switch", { modelId });
}

export async function aiModelSwitchStatus(): Promise<AiModelSwitchStatus> {
  return invoke<AiModelSwitchStatus>("ai_model_switch_status");
}

export async function aiModelEvaluate(modelId?: string): Promise<AiCalibration> {
  return invoke<AiCalibration>("ai_model_evaluate", { modelId: modelId ?? null });
}

export interface AiRejectedPair {
  asset_id: number;
  suggested: string | null;
  content_hash: string | null;
  suggestion_key: string | null;
}

export interface AiFeedbackStats {
  total: number;
  accepted: number;
  corrected: number;
  rejected: number;
  rejected_pairs?: AiRejectedPair[];
}

export async function aiCalibrate(maxPerChar = 24): Promise<AiCalibration> {
  return invoke("ai_calibrate", { maxPerChar });
}

export async function aiFeedbackAdd(
  assetId: number,
  suggested: string | null,
  accepted: string | null,
  action: "accepted" | "corrected" | "rejected",
  score: number | null = null,
): Promise<void> {
  return invoke<void>("ai_feedback_add", {
    assetId,
    suggested,
    accepted,
    action,
    score,
  });
}

export async function aiFeedbackStats(): Promise<AiFeedbackStats> {
  return invoke("ai_feedback_stats");
}

/* ---------------- import (M5) ---------------- */

export interface ImportFile {
  source: string;
  filename: string;
  size: number;
  content_hash: string;
  duplicate: boolean;
  target_folder: string;
}

export interface ImportPreview {
  total: number;
  new: number;
  duplicate: number;
  files: ImportFile[];
}

export interface ImportResult {
  imported: number;
  skipped_dup: number;
  op_id: string;
  cancelled?: boolean;
  failed?: number;
}

export async function importPreview(
  source: string,
  targetChar?: string,
): Promise<ImportPreview> {
  return invoke("import_preview", { source, targetChar: targetChar ?? null });
}

export async function importRun(
  source: string,
  targetChar?: string,
  copy = false,
): Promise<ImportResult> {
  return invoke("import_run", {
    source,
    targetChar: targetChar ?? null,
    copy,
  });
}

export async function importUndo(opId: string): Promise<number> {
  return invoke("import_undo", { opId });
}

/* ---------------- smart collections (M3) ---------------- */

export interface CollectionDto {
  id: number;
  name: string;
  kind: string;
  rules_json: string;
  count: number;
  /** Active favorited (`favorite = 1`) count in the active library (V3-19). */
  favorite_count?: number;
}

export interface CollectionRules {
  folder?: string | null;
  tag?: string | null;
  min_rating?: number | null;
  favorite?: boolean | null;
  search?: string | null;
}

export async function collectionsList(): Promise<CollectionDto[]> {
  return invoke<CollectionDto[]>("collections_list");
}

export async function collectionsCreate(
  name: string,
  rulesJson: string,
): Promise<number> {
  return invoke<number>("collections_create", { name, rulesJson });
}

export async function collectionsCreateManual(name: string): Promise<number> {
  return invoke<number>("collections_create_manual", { name });
}

export async function collectionsRenameManual(
  collectionId: number,
  newName: string,
): Promise<void> {
  return invoke<void>("collections_rename_manual", { collectionId, newName });
}

export async function collectionsDelete(id: number): Promise<void> {
  return invoke<void>("collections_delete", { id });
}

export async function collectionsManualAddAssets(
  collectionId: number,
  assetIds: number[],
): Promise<number> {
  return invoke<number>("collections_manual_add_assets", {
    collectionId,
    assetIds,
  });
}

export async function collectionsManualRemoveAssets(
  collectionId: number,
  assetIds: number[],
): Promise<number> {
  return invoke<number>("collections_manual_remove_assets", {
    collectionId,
    assetIds,
  });
}

export async function collectionsForAsset(assetId: number): Promise<number[]> {
  return invoke<number[]>("collections_for_asset", { assetId });
}

export async function collectionsAssets(
  id: number,
  limit = 200,
  offset = 0,
): Promise<AssetListResult> {
  return invoke<AssetListResult>("collections_assets", { id, limit, offset });
}

export async function foldersList(): Promise<FolderDto[]> {
  return invoke<FolderDto[]>("folders_list");
}

export async function assetsSetRating(assetId: number, rating: number): Promise<void> {
  return invoke<void>("assets_set_rating", { assetId, rating });
}

export async function assetsSetRatingMany(
  assetIds: number[],
  rating: number,
): Promise<void> {
  return invoke<void>("assets_set_rating_many", { assetIds, rating });
}

export async function assetsSetFavoriteMany(assetIds: number[]): Promise<void> {
  return invoke<void>("assets_set_favorite_many", { assetIds });
}

export async function assetsToggleFavorite(assetId: number): Promise<number> {
  return invoke<number>("assets_toggle_favorite", { assetId });
}

export async function revealInExplorer(path: string): Promise<void> {
  return invoke<void>("reveal_in_explorer", { path });
}

export async function revealAsset(assetId: number, hash: string): Promise<void> {
  return invoke<void>("reveal_asset", { assetId, hash });
}

/* ---------------- ops (M2) ---------------- */

export interface CharDto {
  cover_hash?: string | null;
  name: string;
  count: number;
}

export interface AssignResult {
  op_id: string;
  moved: number;
  skipped: string[];
  failed?: string[];
  moved_ids?: number[];
  skipped_ids?: number[];
  failed_ids?: number[];
}

export async function charsList(): Promise<CharDto[]> {
  return invoke<CharDto[]>("chars_list");
}

export async function opsAssign(
  assetIds: number[],
  targetChar: string,
): Promise<AssignResult> {
  return invoke<AssignResult>("ops_assign", { assetIds, targetChar });
}

export async function opsUndo(opId: string): Promise<number> {
  return invoke<number>("ops_undo", { opId });
}

export async function opsRedo(opId: string): Promise<number> {
  return invoke<number>("ops_redo", { opId });
}

export interface OpsActionResult {
  op_id: string;
  kind: string;
  summary: string;
  reverted: number;
}

/** Undo the newest undoable step of the active library (validated backend-side). */
export async function opsUndoLatest(): Promise<OpsActionResult> {
  return invoke<OpsActionResult>("ops_undo_latest");
}

/** Redo the most recently undone step (strict reverse order). */
export async function opsRedoLatest(): Promise<OpsActionResult> {
  return invoke<OpsActionResult>("ops_redo_latest");
}

export interface OpLogDto {
  id: string;
  kind: string;
  summary: string;
  status: string;
  created_at: number;
  finished_at: number | null;
  undone_at: number | null;
  error: string | null;
  item_count: number;
  done_count: number;
  /** Monotonic undo order (newest undone = highest), drives redo stack. */
  undo_seq?: number | null;
  root_id?: number | null;
  /** Legacy record whose library ownership could not be proven (read-only). */
  root_unconfirmed?: boolean;
  /** A newer successful write invalidated this redo branch. */
  redo_invalidated?: boolean;
}

export interface OpItemDto {
  seq: number;
  asset_id: number | null;
  before_path: string;
  after_path: string;
  before_filename: string;
  after_filename: string;
  content_hash: string | null;
  result: string;
  error: string | null;
  actual_path: string | null;
}

export async function opsOpItems(opId: string): Promise<OpItemDto[]> {
  return invoke<OpItemDto[]>("ops_op_items", { opId });
}

export async function opsList(limit = 50): Promise<OpLogDto[]> {
  return invoke<OpLogDto[]>("ops_list", { limit });
}

/* ---------------- background jobs ---------------- */

export interface JobProgress {
  id: string;
  kind: string;
  phase: string;
  done: number;
  total: number;
  message: string | null;
  finished: boolean;
  cancelled: boolean;
  error: string | null;
}

export async function jobCancel(id: string): Promise<void> {
  return invoke<void>("job_cancel", { id });
}

export interface SetupState {
  has_root: boolean;
  read_only?: boolean;
  library_root: string | null;
  active_root_id?: number | null;
}

export async function setupState(): Promise<SetupState> {
  return invoke<SetupState>("setup_state");
}

/* ---------------- duplicates (M3) ---------------- */

export interface DupAsset {
  asset_id: number;
  filename: string;
  folder: string;
  width: number;
  height: number;
  size: number;
  content_hash: string | null;
  distance_bits: number | null;
  is_keeper: boolean;
  rel_path: string;
}

export interface DupGroup {
  id: number;
  run_id: number;
  keeper_asset_id: number | null;
  assets: DupAsset[];
  /** Group no longer matches the detection snapshot — re-detect first. */
  stale?: boolean;
  stale_reason?: string | null;
}

export interface DupDetectResult {
  run_id: number;
  kind: string;
  group_count: number;
  asset_count: number;
}

export interface DupProcessResult {
  op_id: string;
  recycled: number;
  skipped: number;
  messages?: string[];
}

export async function dupsDetect(
  kind: "exact" | "near",
  threshold?: number,
): Promise<DupDetectResult> {
  return invoke<DupDetectResult>("dups_detect", { kind, threshold: threshold ?? null });
}

export interface DupRunDto {
  id: number;
  kind: string;
  threshold: number;
  created_at: number;
}

export interface DupsListResult {
  run: DupRunDto | null;
  groups: DupGroup[];
}

export async function dupsList(): Promise<DupsListResult> {
  return invoke<DupsListResult>("dups_list");
}

export async function dupsSetIgnored(
  groupId: number,
  ignored: boolean,
): Promise<void> {
  return invoke<void>("dups_set_ignored", { groupId, ignored });
}

export async function dupsSetKeeper(groupId: number, assetId: number): Promise<void> {
  return invoke<void>("dups_set_keeper", { groupId, assetId });
}

export async function dupsProcess(groupIds: number[]): Promise<DupProcessResult> {
  return invoke<DupProcessResult>("dups_process", { groupIds });
}

/**
 * Build a `thumb://` URL for a cached thumbnail.
 *
 * On Windows the custom scheme is reached via `http://<scheme>.localhost/<path>`
 * (see `tauri::Builder::register_uri_scheme_protocol` docs). `320` = grid,
 * `1280` = lightbox preview.
 */
export function thumbUrl(hash: string, size: 320 | 1280): string {
  return `http://thumb.localhost/${hash}_${size}.jpg`;
}

/* ---------------- characters ---------------- */

export interface CharacterDto {
  name: string;
  count: number;
  display_name: string;
  source: string;
  author: string;
  rating: number;
  note: string;
  cover_hash: string | null;
  favorite_count: number;
}

export interface CharacterList {
  characters: CharacterDto[];
  unnamed: number;
}

export async function charactersList(): Promise<CharacterList> {
  return invoke<CharacterList>("characters_list");
}

export async function charactersDetail(name: string): Promise<CharacterDto | null> {
  return invoke<CharacterDto | null>("characters_detail", { name });
}

/** Automatic cover head framing geometry (supplement S1). */
export interface AutoFramingDto {
  x: number;
  y: number;
  zoom: number;
  head_box: [number, number, number, number];
  top_margin_ratio: number;
  bottom_margin_ratio: number;
  left_margin_ratio: number;
  right_margin_ratio: number;
}

export interface CoverHeadBoxResult {
  reliable: boolean;
  status: string;
  reason_code: string;
  reason: string;
  face_count: number;
  low_face_count: number;
  best_box: [number, number, number, number] | null;
  confidence: number | null;
  image_width: number;
  image_height: number;
  auto_portrait: AutoFramingDto | null;
  auto_square: AutoFramingDto | null;
  cached: boolean;
}

/**
 * Read-only geometry for automatic cover head framing. Resolves the cover
 * asset inside the active library on the backend and degrades to
 * `reliable: false` (contain) when no reliable single face is available.
 */
export async function coverHeadBox(
  name: string,
  coverHash: string,
): Promise<CoverHeadBoxResult> {
  return invoke<CoverHeadBoxResult>("cover_head_box", { name, coverHash });
}

export async function charactersUpdate(
  name: string,
  source: string,
  author: string,
  rating: number,
  note: string,
  displayName?: string | null,
): Promise<void> {
  return invoke<void>("characters_update", {
    name,
    source,
    author,
    rating,
    note,
    displayName: displayName ?? null,
  });
}

export async function charactersCreate(name: string): Promise<string> {
  return invoke<string>("characters_create", { name });
}

export async function charactersDelete(name: string): Promise<string> {
  return invoke<string>("characters_delete", { name });
}

export async function charactersSetCover(
  name: string,
  assetId: number,
): Promise<void> {
  return invoke<void>("characters_set_cover", { name, assetId });
}

export async function charactersRename(
  oldName: string,
  newName: string,
): Promise<string> {
  return invoke<string>("characters_rename", { oldName, newName });
}

export async function charactersMerge(
  from: string,
  to: string,
): Promise<string> {
  return invoke<string>("characters_merge", { from, to });
}

export async function charactersUndo(opId: string): Promise<number> {
  return invoke<number>("characters_undo", { opId });
}

/* ---------------- trash ---------------- */

export interface TrashItemDto {
  asset_id: number | null;
  /** Position inside the batch (`op_items.seq`), stable preview key with op_id. */
  seq: number;
  filename: string;
  original_folder: string;
  original_path: string;
  trash_path: string;
  size: number;
  content_hash: string | null;
}

export interface TrashBatchDto {
  op_id: string;
  created_at: number;
  count: number;
  total_size: number;
  items: TrashItemDto[];
}

export async function trashList(): Promise<TrashBatchDto[]> {
  return invoke<TrashBatchDto[]>("trash_list");
}

export async function trashRestore(opId: string): Promise<number> {
  return invoke<number>("trash_restore", { opId });
}

export async function trashPurge(opId: string): Promise<number> {
  return invoke<number>("trash_purge", { opId });
}

export async function trashEmpty(): Promise<number> {
  return invoke<number>("trash_empty");
}

export async function trashAssets(assetIds: number[]): Promise<string> {
  return invoke<string>("trash_assets", { assetIds });
}

/* ---------------- system / settings ---------------- */

export interface SystemInfo {
  version: string;
  data_dir: string;
  db_path: string;
  db_size: number;
  asset_count: number;
  thumb_count: number;
  thumb_size: number;
}

export async function systemInfo(): Promise<SystemInfo> {
  return invoke<SystemInfo>("system_info");
}

export async function cacheClear(): Promise<number> {
  return invoke<number>("cache_clear");
}

export async function dbBackup(): Promise<string> {
  return invoke<string>("db_backup");
}

/* ---------------- organize workbench (P1) ---------------- */

export interface OrganizeCounts {
  archived: number;
  pending_name: number;
  deferred: number;
  conflict: number;
  unprocessed: number;
}

export interface OrganizeRoundDto {
  id: number;
  root_id: number;
  title: string;
  status: string;
  created_at: number;
  updated_at: number;
  total: number;
  active: boolean;
}

export type OrganizeReferenceState = "ready" | "missing" | "stale";

export interface OrganizeState {
  round: OrganizeRoundDto | null;
  counts: OrganizeCounts;
  reviewed: number;
  new_since_start: number;
  docs_saved_at: number | null;
  docs_error: string | null;
  can_start: boolean;
  feedback_pending: number;
  ai_pending: number;
  /** Current unnamed images in the active library (realtime home count). */
  unnamed_total?: number;
  /** Reference library freshness for the active library. */
  reference_state?: OrganizeReferenceState;
  reference_message?: string | null;
  /** True when the existing reference can still be used for identification. */
  reference_usable?: boolean;
  /** Conservative unknown-person grouping still needs to be generated. */
  cluster_pending?: boolean;
}

export interface OrganizeItemDto {
  id: number;
  asset_id: number;
  content_hash: string;
  filename: string;
  folder: string;
  rel_path: string;
  orig_rel_path: string;
  state: string;
  locked: boolean;
  group_id: number | null;
  reason: string | null;
  actual_rel_path: string | null;
  archived_folder: string | null;
  feedback_state: string;
  feedback_error: string | null;
  thumb_hash: string;
  ai_state: string;
  face: boolean | null;
  /** Real read/decode failure reason (ai_state == "error"); not "no face". */
  ai_error?: string | null;
  candidates: AiCandidate[];
  rejected_candidates: string[];
}

export interface OrganizeListResult {
  items: OrganizeItemDto[];
  total: number;
}

export interface OrganizeReviewGroup {
  key: string;
  source: string;
  suggestion_key: string;
  suggested_char: string | null;
  avg_score: number | null;
  min_score: number | null;
  items: OrganizeItemDto[];
}

export interface OrganizeCardItem {
  item: OrganizeItemDto;
  score: number | null;
  reason: string | null;
}

export interface OrganizeKnownCard {
  char: string;
  /** Reliable candidates, pre-checked by default. */
  suggested: OrganizeCardItem[];
  /** Doubtful candidates, unchecked by default. */
  review: OrganizeCardItem[];
}

export interface OrganizeUnknownGroup {
  key: string;
  items: OrganizeItemDto[];
  similarity: number | null;
}

export interface OrganizeReviewResult {
  groups: OrganizeReviewGroup[];
  manual: OrganizeItemDto[];
  /** Cross-batch known-person cards (replaces groups for the home cards). */
  known?: OrganizeKnownCard[];
  /** Small conservative unknown-person clusters. */
  unknown?: OrganizeUnknownGroup[];
  /** Doubtful images listed separately. */
  uncertain?: OrganizeItemDto[];
}

export interface OrganizeGroupDto {
  id: number;
  label: string;
  target_char: string | null;
  status: string;
  origin: string;
  items: OrganizeItemDto[];
}

export interface OrganizeConfirmEntry {
  itemId: number;
  char: string;
  suggested?: string | null;
  score?: number | null;
  /** Optional frozen snapshot validators verified by the backend. */
  assetId?: number | null;
  contentHash?: string | null;
  state?: string | null;
}

export interface OrganizeItemResult {
  item_id: number;
  asset_id: number | null;
  filename: string;
  outcome: string;
  reason: string | null;
  feedback: string;
  op_id: string | null;
}

export interface OrganizeConfirmResult {
  op_id: string | null;
  results: OrganizeItemResult[];
  archived: number;
  conflicts: number;
  feedback_failed: number;
  docs_error: string | null;
  requested?: number;
  failed?: number;
  skipped?: number;
  partial?: boolean;
}

export interface OrganizeBatchResult {
  results: OrganizeItemResult[];
  docs_error: string | null;
}

export interface OrganizeAiResult {
  processed: number;
  remaining: number;
  cancelled: boolean;
  job_id: string;
  cluster_updated?: boolean;
  cluster_error?: string | null;
  identify_skipped?: boolean;
  identify_skipped_reason?: string | null;
}

export interface OrganizeFeedbackRetryResult {
  repaired: number;
  failed: number;
  errors: string[];
}

export interface OrganizeRestoreIssue {
  source: string;
  rel_path: string;
  content_hash: string;
  reason: string;
}

export interface OrganizeRestoreResult {
  matched: number;
  applied_groups: number;
  applied_members: number;
  applied_deferred: number;
  applied_rejected: number;
  ambiguous: OrganizeRestoreIssue[];
  unmatched: OrganizeRestoreIssue[];
  docs_error: string | null;
}

export async function organizeStart(): Promise<OrganizeState> {
  return invoke<OrganizeState>("organize_start");
}

export async function organizeState(roundId?: number | null): Promise<OrganizeState> {
  return invoke<OrganizeState>("organize_state", { roundId: roundId ?? null });
}

export async function organizeList(params: {
  roundId?: number | null;
  filter?: string | null;
  groupId?: number | null;
  search?: string | null;
  limit?: number;
  offset?: number;
}): Promise<OrganizeListResult> {
  return invoke<OrganizeListResult>("organize_list", {
    roundId: params.roundId ?? null,
    filter: params.filter ?? null,
    groupId: params.groupId ?? null,
    search: params.search ?? null,
    limit: params.limit ?? 200,
    offset: params.offset ?? 0,
  });
}

export async function organizeReview(
  roundId?: number | null,
  limit = 60,
): Promise<OrganizeReviewResult> {
  return invoke<OrganizeReviewResult>("organize_review", {
    roundId: roundId ?? null,
    limit,
  });
}

export async function organizeGroups(roundId?: number | null): Promise<OrganizeGroupDto[]> {
  return invoke<OrganizeGroupDto[]>("organize_groups", { roundId: roundId ?? null });
}

export async function organizeDefer(
  roundId: number | null | undefined,
  itemIds: number[],
): Promise<OrganizeBatchResult> {
  return invoke<OrganizeBatchResult>("organize_defer", {
    roundId: roundId ?? null,
    itemIds,
  });
}

export async function organizeUndefer(
  roundId: number | null | undefined,
  itemIds: number[],
): Promise<OrganizeBatchResult> {
  return invoke<OrganizeBatchResult>("organize_undefer", {
    roundId: roundId ?? null,
    itemIds,
  });
}

export async function organizeReject(
  roundId: number | null | undefined,
  entries: {
    itemId: number;
    suggestionChar?: string | null;
    suggestionKey?: string | null;
    score?: number | null;
    assetId?: number | null;
    contentHash?: string | null;
    state?: string | null;
  }[],
): Promise<OrganizeBatchResult> {
  return invoke<OrganizeBatchResult>("organize_reject", {
    roundId: roundId ?? null,
    entries,
  });
}

export async function organizeExclude(
  roundId: number | null | undefined,
  itemIds: number[],
  suggestionKey: string,
  action: "exclude" | "split" = "exclude",
): Promise<OrganizeBatchResult> {
  return invoke<OrganizeBatchResult>("organize_exclude", {
    roundId: roundId ?? null,
    itemIds,
    suggestionKey,
    action,
  });
}

export async function organizeGroupCreate(
  roundId: number | null | undefined,
  itemIds: number[],
  label?: string,
): Promise<OrganizeGroupDto> {
  return invoke<OrganizeGroupDto>("organize_group_create", {
    roundId: roundId ?? null,
    itemIds,
    label: label ?? null,
  });
}

export async function organizeGroupAdd(
  groupId: number,
  itemIds: number[],
): Promise<OrganizeGroupDto> {
  return invoke<OrganizeGroupDto>("organize_group_add", { groupId, itemIds });
}

export async function organizeGroupUnlock(groupId: number, itemId: number): Promise<void> {
  return invoke<void>("organize_group_unlock", { groupId, itemId });
}

export async function organizeGroupUpdate(
  groupId: number,
  label?: string | null,
  targetChar?: string | null,
): Promise<void> {
  return invoke<void>("organize_group_update", {
    groupId,
    label: label ?? null,
    targetChar: targetChar ?? null,
  });
}

export async function organizeGroupSuggestions(groupId: number): Promise<OrganizeItemDto[]> {
  return invoke<OrganizeItemDto[]>("organize_group_suggestions", { groupId });
}

export async function organizeGroupArchive(
  groupId: number,
  char: string,
): Promise<OrganizeConfirmResult> {
  return invoke<OrganizeConfirmResult>("organize_group_archive", { groupId, char });
}

export async function organizeConfirm(
  roundId: number | null | undefined,
  entries: OrganizeConfirmEntry[],
): Promise<OrganizeConfirmResult> {
  return invoke<OrganizeConfirmResult>("organize_confirm", {
    roundId: roundId ?? null,
    entries,
  });
}

export async function organizeRetryConflict(
  roundId: number | null | undefined,
  itemIds: number[] = [],
): Promise<OrganizeBatchResult> {
  return invoke<OrganizeBatchResult>("organize_retry_conflict", {
    roundId: roundId ?? null,
    itemIds,
  });
}

export async function organizeRetryFeedback(): Promise<OrganizeFeedbackRetryResult> {
  return invoke<OrganizeFeedbackRetryResult>("organize_retry_feedback");
}

export async function organizeRunAi(
  roundId?: number | null,
  batchSize = 40,
): Promise<OrganizeAiResult> {
  return invoke<OrganizeAiResult>("organize_run_ai", {
    roundId: roundId ?? null,
    batchSize,
  });
}

export async function organizeRetryDocs(): Promise<OrganizeState> {
  return invoke<OrganizeState>("organize_retry_docs");
}

export async function organizeRestoreDocs(): Promise<OrganizeRestoreResult> {
  return invoke<OrganizeRestoreResult>("organize_restore_docs");
}
