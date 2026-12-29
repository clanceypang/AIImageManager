import { REVIEW_PAGE_SIZE } from "./incrementalList";
import type {
  OrganizeGroupDto,
  OrganizeItemDto,
  OrganizeKnownCard,
  OrganizeReferenceState,
  OrganizeReviewResult,
  OrganizeUnknownGroup,
} from "@/lib/ipc";

/**
 * Home cards for the smart-organize workbench (docs/13 §4–§5).
 *
 * The store keeps the live cards returned by `organize_review`, plus frozen
 * review snapshots. A snapshot fixes `roundId`, item ids, asset ids and the
 * default checks when the user opens a card, so results that arrive while the
 * user is reviewing can never join the current confirmation scope on their own.
 */

export type CardKind = "known" | "unknown" | "pending" | "uncertain";
export type CardTier = "suggested" | "review" | "locked";

export interface CardEntry {
  item: OrganizeItemDto;
  tier: CardTier;
  score: number | null;
  reason: string | null;
}

export interface CardSnapshot {
  key: string;
  kind: CardKind;
  title: string;
  /** Known-person char, or the suggested target for a locked pending group. */
  char: string | null;
  suggestedChar: string | null;
  /** Frozen round id; confirm/reject only use this snapshot. */
  roundId: number | null;
  entries: CardEntry[];
  itemIds: number[];
  assetIds: number[];
  checkedIds: number[];
  frozenAt: number;
}

export interface MergedUnknownGroup extends OrganizeUnknownGroup {
  sourceKeys: string[];
}

export interface CardQueueEntry {
  key: string;
  kind: CardKind;
  title: string;
  char: string | null;
  count: number;
  known?: OrganizeKnownCard;
  unknown?: OrganizeUnknownGroup;
  pending?: OrganizeGroupDto;
  uncertainItems?: OrganizeItemDto[];
  merged?: boolean;
  sourceKeys?: string[];
  orphan?: boolean;
  /** Known card already processed in this round with only unchecked remainder parked. */
  parked?: boolean;
}

export interface NormalizedReview {
  known: OrganizeKnownCard[];
  unknown: OrganizeUnknownGroup[];
  uncertain: OrganizeItemDto[];
}

export function knownCardKey(char: string): string {
  return `known:${char}`;
}

export function unknownGroupKey(key: string): string {
  return key.startsWith("unknown:") ? key : `unknown:${key}`;
}

export function pendingGroupKey(groupId: number): string {
  return `pending:${groupId}`;
}

/** High-confidence auto-precheck thresholds (matched with Rust organize.rs). */
export const KNOWN_RELIABLE_SCORE = 0.70;
export const KNOWN_RELIABLE_MARGIN = 0.08;
/** Minimum Top-1 cosine similarity to enter a known person's review card. */
export const KNOWN_REVIEW_MIN_SCORE = 0.45;

/** Default batch size for background organize AI identification & grouping. */
export const ORGANIZE_AI_BATCH_SIZE = 100;
/** Default per-stage image cap so huge libraries yield reviewable top matches quickly. */
export const DEFAULT_ORGANIZE_STAGE_LIMIT = 300;
export const ORGANIZE_STAGE_OPTIONS = [
  { value: 300, label: "每次 300 张（推荐）" },
  { value: 600, label: "每次 600 张" },
  { value: 0, label: "一次处理全部" },
] as const;

export const UNCERTAIN_CARD_KEY = "uncertain";

/**
 * Prefer the structured cards from the backend; derive an equivalent shape
 * from the legacy review groups when an older payload is returned.
 */
export function normalizeReview(review: OrganizeReviewResult | null | undefined): NormalizedReview {
  if (!review) return { known: [], unknown: [], uncertain: [] };
  const structured =
    Array.isArray(review.known) ||
    Array.isArray(review.unknown) ||
    Array.isArray(review.uncertain);
  if (structured) {
    return {
      known: review.known ?? [],
      unknown: review.unknown ?? [],
      uncertain: review.uncertain ?? [],
    };
  }
  const known = new Map<string, OrganizeKnownCard>();
  const unknown: OrganizeUnknownGroup[] = [];
  const uncertain: OrganizeItemDto[] = [];
  for (const group of review.groups ?? []) {
    if (group.suggested_char) {
      const char = group.suggested_char;
      for (const item of group.items) {
        const score = group.avg_score ?? item.candidates[0]?.score ?? null;
        if (score === null || !Number.isFinite(score) || score < KNOWN_REVIEW_MIN_SCORE) {
          uncertain.push(item);
          continue;
        }
        const card = known.get(char) ?? { char, suggested: [], review: [] };
        const second = item.candidates[1]?.score ?? null;
        const reliable =
          group.source !== "cluster" &&
          score >= KNOWN_RELIABLE_SCORE &&
          (second === null || score - second >= KNOWN_RELIABLE_MARGIN);
        const entry = {
          item,
          score,
          reason: reliable ? null : "候选分数偏低，建议核对",
        };
        if (reliable) card.suggested.push(entry);
        else card.review.push(entry);
        known.set(char, card);
      }
    } else if (group.source === "cluster") {
      unknown.push({
        key: group.key,
        items: group.items,
        similarity: group.min_score ?? group.avg_score ?? null,
      });
    } else {
      uncertain.push(...group.items);
    }
  }
  for (const it of review.manual ?? []) {
    if (!uncertain.some((u) => u.id === it.id)) uncertain.push(it);
  }
  return { known: [...known.values()], unknown, uncertain };
}

export function entriesForKnownCard(card: OrganizeKnownCard): CardEntry[] {
  return [
    ...card.suggested.map((c) => ({
      item: c.item,
      tier: "suggested" as const,
      score: c.score,
      reason: c.reason,
    })),
    ...card.review.map((c) => ({
      item: c.item,
      tier: "review" as const,
      score: c.score,
      reason: c.reason,
    })),
  ];
}

export function entriesForUnknownGroup(group: OrganizeUnknownGroup): CardEntry[] {
  return group.items.map((item) => ({
    item,
    tier: "review" as const,
    score: null,
    reason: group.similarity !== null
      ? `相似度 ${(group.similarity * 100).toFixed(0)}%`
      : null,
  }));
}

export function entriesForPendingGroup(group: OrganizeGroupDto): CardEntry[] {
  return group.items.map((item) => ({
    item,
    tier: "locked" as const,
    score: null,
    reason: "已锁定",
  }));
}

export function liveEntriesForQueueEntry(entry: CardQueueEntry): CardEntry[] {
  switch (entry.kind) {
    case "known":
      return entry.known ? entriesForKnownCard(entry.known) : [];
    case "unknown":
      return entry.unknown ? entriesForUnknownGroup(entry.unknown) : [];
    case "pending":
      return entry.pending ? entriesForPendingGroup(entry.pending) : [];
    case "uncertain":
      return (entry.uncertainItems ?? []).map((item) => ({
        item,
        tier: "review" as const,
        score: null,
        reason: null,
      }));
    default:
      return [];
  }
}

export function defaultCheckedIds(entries: CardEntry[]): number[] {
  return entries
    .filter((e) => e.tier === "suggested" || e.tier === "locked")
    .map((e) => e.item.id);
}

export interface BuildCardQueueInput {
  known: OrganizeKnownCard[];
  unknown: OrganizeUnknownGroup[];
  uncertain: OrganizeItemDto[];
  mergedUnknown: MergedUnknownGroup[];
  consumedUnknownItems: Record<string, number[]>;
  groups: OrganizeGroupDto[];
  snapshots: Record<string, CardSnapshot>;
  /** Known card keys already acted on (confirm / retarget / reject) in this round. */
  touchedCardKeys?: Record<string, boolean>;
}

export function isKnownCardParked(
  key: string,
  known: OrganizeKnownCard | undefined,
  snap: CardSnapshot | undefined,
  touchedCardKeys?: Record<string, boolean>,
): boolean {
  if (!touchedCardKeys?.[key]) return false;
  if (snap) {
    return snap.entries.length > 0 && snap.checkedIds.length === 0;
  }
  const suggestedLen = known?.suggested.length ?? 0;
  const reviewLen = known?.review.length ?? 0;
  return suggestedLen === 0 && reviewLen > 0;
}

function visibleUnknownGroup(
  group: OrganizeUnknownGroup,
  consumed: Record<string, number[]>,
  keyOverride?: string,
): OrganizeUnknownGroup | null {
  const taken = new Set(consumed[group.key] ?? []);
  const items = group.items.filter((it) => !taken.has(it.id));
  if (items.length === 0) return null;
  return { ...group, key: keyOverride ?? group.key, items };
}

export function buildCardQueue(input: BuildCardQueueInput): CardQueueEntry[] {
  const queue: CardQueueEntry[] = [];
  const frozenByItem = new Map<number, string>();
  for (const snap of Object.values(input.snapshots)) {
    if (snap.kind === "uncertain") continue;
    for (const id of snap.itemIds) frozenByItem.set(id, snap.key);
  }
  const filterFrozen = (
    key: string,
    items: OrganizeItemDto[],
  ): OrganizeItemDto[] =>
    input.snapshots[key]
      ? items
      : items.filter((it) => !frozenByItem.has(it.id));
  const knownEntries: CardQueueEntry[] = [];
  for (const card of input.known) {
    const key = knownCardKey(card.char);
    const suggested = filterFrozen(
      key,
      card.suggested.map((c) => c.item),
    );
    const suggestedIds = new Set(suggested.map((it) => it.id));
    const review = filterFrozen(
      key,
      card.review.map((c) => c.item),
    );
    const reviewIds = new Set(review.map((it) => it.id));
    const filtered: OrganizeKnownCard = {
      char: card.char,
      suggested: card.suggested.filter((c) => suggestedIds.has(c.item.id)),
      review: card.review.filter((c) => reviewIds.has(c.item.id)),
    };
    const count = filtered.suggested.length + filtered.review.length;
    if (count === 0) continue;
    const parked = isKnownCardParked(
      key,
      filtered,
      input.snapshots[key],
      input.touchedCardKeys,
    );
    knownEntries.push({
      key,
      kind: "known",
      title: card.char,
      char: card.char,
      count,
      known: filtered,
      parked,
    });
  }
  const bestKnownScore = (entry: CardQueueEntry): number => {
    const all = [
      ...(entry.known?.suggested ?? []),
      ...(entry.known?.review ?? []),
    ];
    let best = 0;
    for (const c of all) {
      if (typeof c.score === "number" && c.score > best) best = c.score;
    }
    return best;
  };
  const compareKnown = (a: CardQueueEntry, b: CardQueueEntry) => {
    const sugDiff =
      (b.known?.suggested.length ?? 0) - (a.known?.suggested.length ?? 0);
    if (sugDiff !== 0) return sugDiff;
    const scoreDiff = bestKnownScore(b) - bestKnownScore(a);
    if (Math.abs(scoreDiff) > 1e-6) return scoreDiff;
    return b.count - a.count;
  };
  const activeKnown = knownEntries.filter((e) => !e.parked).sort(compareKnown);
  const parkedKnown = knownEntries.filter((e) => e.parked).sort(compareKnown);
  queue.push(...activeKnown);

  const unknownEntries: CardQueueEntry[] = [];
  for (const group of input.unknown) {
    const visible = visibleUnknownGroup(group, input.consumedUnknownItems);
    if (!visible) continue;
    const key = unknownGroupKey(group.key);
    const items = filterFrozen(key, visible.items);
    if (items.length === 0) continue;
    unknownEntries.push({
      key,
      kind: "unknown",
      title: `未知人物组 · ${items.length} 张`,
      char: null,
      count: items.length,
      unknown: { ...visible, items },
    });
  }
  unknownEntries.sort((a, b) => {
    const simA = a.unknown?.similarity ?? -1;
    const simB = b.unknown?.similarity ?? -1;
    if (Math.abs(simB - simA) > 1e-6) return simB - simA;
    return b.count - a.count;
  });
  queue.push(...unknownEntries);
  for (const merged of input.mergedUnknown) {
    if (merged.items.length === 0) continue;
    const items = filterFrozen(merged.key, merged.items);
    if (items.length === 0) continue;
    queue.push({
      key: merged.key,
      kind: "unknown",
      title: `合并组 · ${items.length} 张`,
      char: null,
      count: items.length,
      unknown: { ...merged, items },
      merged: true,
      sourceKeys: merged.sourceKeys,
    });
  }
  for (const group of input.groups) {
    if (group.status !== "open" || group.items.length === 0) continue;
    const key = pendingGroupKey(group.id);
    const items = filterFrozen(key, group.items);
    if (items.length === 0) continue;
    queue.push({
      key,
      kind: "pending",
      title: group.label ? `待命名组：${group.label}` : `待命名组 #${group.id}`,
      char: group.target_char ?? null,
      count: items.length,
      pending: { ...group, items },
    });
  }
  // Reviewed-and-parked known cards sink after unprocessed/active cards.
  queue.push(...parkedKnown);
  // Keep frozen cards visible if a backend regroup changed their live key but
  // their items are still waiting for review.
  const present = new Set(queue.map((q) => q.key));
  for (const snap of Object.values(input.snapshots)) {
    if (present.has(snap.key)) continue;
    if (snap.kind !== "known" && snap.kind !== "unknown" && snap.kind !== "pending") continue;
    if (snap.entries.length === 0) continue;
    queue.push({
      key: snap.key,
      kind: snap.kind,
      title: snap.title,
      char: snap.char,
      count: snap.entries.length,
      orphan: true,
      parked:
        snap.kind === "known" &&
        isKnownCardParked(snap.key, undefined, snap, input.touchedCardKeys),
    });
  }
  if (input.uncertain.length > 0) {
    queue.push({
      key: UNCERTAIN_CARD_KEY,
      kind: "uncertain",
      title: "存疑图片（单列）",
      char: null,
      count: input.uncertain.length,
      uncertainItems: input.uncertain,
    });
  }
  return queue;
}

/** Live items of a queue entry, frozen snapshots excluded; used for the
 * "new results arrived" banner and the uncertain list. */
export function newEntriesForSnapshot(
  snapshot: CardSnapshot,
  liveEntries: CardEntry[],
): CardEntry[] {
  const known = new Set(snapshot.itemIds);
  return liveEntries.filter((e) => !known.has(e.item.id));
}

/**
 * Create a frozen review snapshot. The first page (REVIEW_PAGE_SIZE, 100)
 * keeps the reliable-suggestion default checks so items beyond the loaded
 * page are never silently added to the current selection/confirmation scope;
 * the user can explicitly select the whole range from the card toolbar.
 */
export function makeSnapshot(
  entry: CardQueueEntry,
  roundId: number | null,
  now: number,
): CardSnapshot {
  const entries = liveEntriesForQueueEntry(entry);
  const initiallyLoaded =
    entry.kind === "known"
      ? entries.slice(0, REVIEW_PAGE_SIZE)
      : entries;
  return {
    key: entry.key,
    kind: entry.kind,
    title: entry.title,
    char: entry.char,
    suggestedChar: entry.char,
    roundId,
    entries,
    itemIds: entries.map((e) => e.item.id),
    assetIds: entries.map((e) => e.item.asset_id),
    checkedIds: defaultCheckedIds(initiallyLoaded),
    frozenAt: now,
  };
}

/**
 * Drop snapshot entries whose item is no longer waiting in the matching pool
 * (review pool for known/unknown cards, open pending groups for locked cards).
 * Empty snapshots disappear.
 */
export function reconcileSnapshots(
  snapshots: Record<string, CardSnapshot>,
  live: {
    review: Set<number>;
    pending: Set<number>;
    /** Known-person card membership by char; when present a snapshot only
     * keeps items still offered for that same person (e.g. rejected matches
     * leave the card even if the image itself stays in the review pool). */
    knownByChar?: Record<string, Set<number>>;
    /** Items currently in unknown/uncertain pool (not claimed by a known card).
     * When an unknown item is later identified into a known person card (e.g.
     * after building a reference), it leaves the old unknown snapshot. */
    unknownPool?: Set<number>;
  },
): Record<string, CardSnapshot> {
  const out: Record<string, CardSnapshot> = {};
  for (const [key, snap] of Object.entries(snapshots)) {
    let pool = snap.kind === "pending" ? live.pending : live.review;
    if (snap.kind === "known" && snap.char && live.knownByChar) {
      pool = live.knownByChar[snap.char] ?? new Set<number>();
    } else if (snap.kind === "unknown" && live.unknownPool) {
      pool = live.unknownPool;
    }
    const entries = snap.entries.filter((e) => pool.has(e.item.id));
    if (entries.length === 0) continue;
    const ids = new Set(entries.map((e) => e.item.id));
    const checkedIds = snap.checkedIds.filter((id) => ids.has(id));
    out[key] = {
      ...snap,
      entries,
      itemIds: entries.map((e) => e.item.id),
      assetIds: entries.map((e) => e.item.asset_id),
      checkedIds,
    };
  }
  return out;
}

/** Item ids still present in the review pool and in open pending groups. */
export function collectLiveItemIds(input: {
  known: OrganizeKnownCard[];
  unknown: OrganizeUnknownGroup[];
  uncertain: OrganizeItemDto[];
  groups: OrganizeGroupDto[];
}): { review: Set<number>; pending: Set<number> } {
  const review = new Set<number>();
  const pending = new Set<number>();
  for (const card of input.known) {
    for (const c of card.suggested) review.add(c.item.id);
    for (const c of card.review) review.add(c.item.id);
  }
  for (const g of input.unknown) for (const it of g.items) review.add(it.id);
  for (const it of input.uncertain) review.add(it.id);
  for (const g of input.groups) {
    if (g.status === "open") for (const it of g.items) pending.add(it.id);
  }
  return { review, pending };
}

export function reconcileMergedGroups(
  merged: MergedUnknownGroup[],
  consumed: Record<string, number[]>,
  liveItemIds: Set<number>,
): {
  merged: MergedUnknownGroup[];
  consumed: Record<string, number[]>;
} {
  const keptMerged: MergedUnknownGroup[] = [];
  for (const group of merged) {
    const items = group.items.filter((it) => liveItemIds.has(it.id));
    if (items.length === 0) continue;
    keptMerged.push({ ...group, items });
  }
  const sourceKeys = new Set(keptMerged.flatMap((g) => g.sourceKeys));
  const keptConsumed: Record<string, number[]> = {};
  for (const [key, ids] of Object.entries(consumed)) {
    if (!sourceKeys.has(key)) continue;
    const alive = ids.filter((id) => liveItemIds.has(id));
    if (alive.length > 0) keptConsumed[key] = alive;
  }
  return { merged: keptMerged, consumed: keptConsumed };
}

export function planMergeUnknownGroups(
  selected: CardQueueEntry[],
  existingMerged: MergedUnknownGroup[],
): {
  merged: MergedUnknownGroup;
  consumedAdd: Record<string, number[]>;
  removedMergedKeys: string[];
} | null {
  const groups = selected.filter((e) => e.kind === "unknown");
  if (groups.length < 2) return null;
  const items = new Map<number, OrganizeItemDto>();
  const sourceKeySet = new Set<string>();
  const consumedAdd: Record<string, number[]> = {};
  const removedMergedKeys: string[] = [];
  for (const entry of groups) {
    if (entry.merged) {
      removedMergedKeys.push(entry.key);
      for (const key of entry.sourceKeys ?? []) sourceKeySet.add(key);
      const existing = existingMerged.find((g) => g.key === entry.key);
      if (existing) for (const key of existing.sourceKeys) sourceKeySet.add(key);
    } else if (entry.unknown) {
      sourceKeySet.add(entry.unknown.key);
      consumedAdd[entry.unknown.key] = entry.unknown.items.map((it) => it.id);
    }
    for (const e of liveEntriesForQueueEntry(entry)) {
      items.set(e.item.id, e.item);
    }
  }
  if (items.size === 0 || sourceKeySet.size < 2) return null;
  const sourceKeys = [...sourceKeySet].sort();
  const key = `merged:${sourceKeys.join("+")}`;
  return {
    merged: {
      key,
      items: [...items.values()],
      similarity: null,
      sourceKeys,
    },
    consumedAdd,
    removedMergedKeys,
  };
}

export interface PrimaryActionInput {
  hasRound: boolean;
  unnamedTotal: number;
  referenceState: OrganizeReferenceState;
  referenceUsable?: boolean;
  aiRunning: boolean;
  aiStopping: boolean;
  aiRemaining: number;
  busy: boolean;
}

export interface PrimaryActionInfo {
  kind: "stop" | "continue" | "start";
  label: string;
  hint: string;
  disabled: boolean;
}

export function primaryActionInfo(input: PrimaryActionInput): PrimaryActionInfo {
  if (input.aiRunning) {
    return {
      kind: "stop",
      label: input.aiStopping
        ? "正在停止…"
        : `停止整理处理（剩余 ${input.aiRemaining}）`,
      hint: "后台分批处理中，首批结果已可复核；停止只会结束剩余批次。",
      disabled: input.aiStopping,
    };
  }
  const usable =
    input.referenceUsable ?? input.referenceState !== "missing";
  if (input.hasRound) {
    return {
      kind: "continue",
      label: usable ? "继续整理" : "继续整理（仅分组）",
      hint: !usable
        ? "当前未构建可用人物参照，本次仅执行相似面孔分组；如需自动认人请前往「人物参照」构建。"
        : input.referenceState === "stale"
          ? "沿用现有旧参照继续整理（新加或变动抽样的人物暂未纳入最新参照）；只有确认的勾选项会移动。"
          : "继续处理未命名图片并复核结果；只有确认的勾选项会移动。",
      disabled: input.busy,
    };
  }
  if (input.unnamedTotal <= 0) {
    return {
      kind: "start",
      label: "开始整理",
      hint: "未命名目录暂无可整理图片。",
      disabled: true,
    };
  }
  return {
    kind: "start",
    label: `开始整理（${input.unnamedTotal} 张）`,
    hint: !usable
      ? "当前未构建可用人物参照，将跳过已知人物识图、直接完成相似面孔分组；如需自动认人请前往「人物参照」构建。"
      : input.referenceState === "stale"
        ? "将沿用现有旧参照执行识图与分组（新加或变动抽样的人物暂未纳入最新参照）；确认后才移动图片。"
        : "固定本轮未命名清单并在后台分批识图与分组；结果分批出来即可复核，确认后才移动图片。",
    disabled: input.busy,
  };
}
