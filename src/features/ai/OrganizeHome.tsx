import { useEffect, useMemo, useRef, useState } from "react";
import {
  Archive,
  Check,
  FolderOpen,
  ImageOff,
  Lock,
  Maximize2,
  RefreshCw,
  Sparkles,
  Trash2,
  Unlock,
  Users,
} from "lucide-react";
import {
  revealAsset,
  thumbUrl,
  trashAssets,
  type CharacterDto,
  type OrganizeItemDto,
} from "@/lib/ipc";
import { displayName, fmtCount } from "@/lib/format";
import SafeImg from "@/components/SafeImg";
import CharacterPicker from "@/components/CharacterPicker";
import TrashConfirmDialog, {
  type TrashConfirmItem,
} from "@/components/TrashConfirmDialog";
import CharacterAvatar from "@/components/CharacterAvatar";
import { requestConfirm } from "@/components/ConfirmDialog";
import GroupViewer, { type GroupImage } from "@/features/lightbox/GroupViewer";
import { useUiStore } from "@/stores/ui";
import {
  buildCardQueue,
  KNOWN_REVIEW_MIN_SCORE,
  liveEntriesForQueueEntry,
  newEntriesForSnapshot,
  type CardEntry,
  type CardQueueEntry,
  type CardSnapshot,
} from "./organizeCards";
import {
  REVIEW_PAGE_SIZE,
  UNKNOWN_GROUP_PAGE_SIZE,
} from "./incrementalList";
import { useIncrementalWindow } from "./useIncrementalWindow";
import IncrementalFooter from "./IncrementalFooter";
import { useOrganizeStore } from "./organizeStore";
import "./organize-cards.css";

function pickerChars(chars: CharacterDto[]) {
  return chars.map((c) => ({
    name: c.name,
    count: c.count,
    display_name: c.display_name,
    cover_hash: c.cover_hash,
  }));
}

function itemHash(item: OrganizeItemDto): string {
  return item.content_hash || item.thumb_hash;
}

function toGroupImages(entries: CardEntry[]): {
  images: GroupImage[];
  startByItemId: Map<number, number>;
} {
  const images: GroupImage[] = [];
  const startByItemId = new Map<number, number>();
  for (const e of entries) {
    const hash = itemHash(e.item);
    if (!hash) continue;
    startByItemId.set(e.item.id, images.length);
    images.push({
      id: e.item.asset_id,
      hash,
      title: e.item.filename,
      folder: e.item.folder,
    });
  }
  return { images, startByItemId };
}

function useZoom(entries: CardEntry[]) {
  const setZoom = useOrganizeStore((s) => s.setZoom);
  return (itemId: number) => {
    const { images, startByItemId } = toGroupImages(entries);
    if (images.length === 0) return;
    setZoom({ items: images, start: startByItemId.get(itemId) ?? 0 });
  };
}

function revealItem(item: OrganizeItemDto) {
  const hash = itemHash(item);
  if (!hash) return;
  void revealAsset(item.asset_id, hash).catch(() =>
    useUiStore.getState().setNotice("无法在文件夹中定位该图片"),
  );
}

function Tile({
  entry,
  checked,
  selectedItems,
  onCheck,
  onZoom,
  extra,
  showTier,
}: {
  entry: CardEntry;
  checked?: boolean;
  selectedItems?: TrashConfirmItem[];
  onCheck?: () => void;
  onZoom: () => void;
  extra?: React.ReactNode;
  showTier?: boolean;
}) {
  const it = entry.item;
  const hash = itemHash(it);
  const [pendingTrash, setPendingTrash] = useState<{
    items: TrashConfirmItem[];
    scope: "selected" | "single";
  } | null>(null);
  const [trashing, setTrashing] = useState(false);

  const openDirectZoom = (e: React.MouseEvent) => {
    e.preventDefault();
    e.stopPropagation();
    onZoom();
  };

  const handleTileClick = (e: React.MouseEvent<HTMLDivElement>) => {
    if (!onCheck) return;
    const target = e.target as HTMLElement | null;
    if (target?.closest("button, input, label, select, textarea, a")) return;
    onCheck();
  };

  const singleTrashItem: TrashConfirmItem = {
    id: it.asset_id,
    filename: it.filename,
    content_hash: hash || null,
  };
  const delScope: "selected" | "single" =
    checked && selectedItems && selectedItems.length > 0
      ? "selected"
      : "single";
  const delItems =
    delScope === "selected" && selectedItems
      ? selectedItems
      : [singleTrashItem];

  const handleConfirmTrash = async () => {
    if (!pendingTrash || trashing) return;
    const ids = Array.from(new Set(pendingTrash.items.map((x) => x.id)));
    if (ids.length === 0) return;
    setTrashing(true);
    try {
      await trashAssets(ids);
      setPendingTrash(null);
      useUiStore
        .getState()
        .setNotice(`已将 ${fmtCount(ids.length)} 张图片移入回收站`);
      void useOrganizeStore.getState().load();
    } catch (err) {
      useUiStore.getState().setNotice(`移入回收站失败：${String(err)}`);
    } finally {
      setTrashing(false);
    }
  };

  return (
    <div
      className={`org-tile ${onCheck ? "org-tile-selectable" : ""} ${checked ? "org-tile-on" : ""}`}
      data-organize-tile={it.id}
      data-asset-id={it.asset_id}
      onClick={handleTileClick}
      onContextMenu={openDirectZoom}
    >
      <div className="org-tile-head">
        {onCheck && (
          <label className="org-check" onClick={(e) => e.stopPropagation()}>
            <input
              type="checkbox"
              checked={!!checked}
              onChange={onCheck}
              aria-label={`选择图片 ${it.filename}`}
            />
          </label>
        )}
        <button
          type="button"
          className={`org-thumb ${onCheck ? "org-thumb-select" : ""}`}
          onClick={(e) => {
            e.stopPropagation();
            if (onCheck) onCheck();
            else onZoom();
          }}
          onContextMenu={openDirectZoom}
          title={
            onCheck
              ? `${it.filename} · 左键选中/取消 · 右键直接放大查看`
              : `${it.filename} · 左键或右键放大查看`
          }
          data-organize-thumb={it.id}
        >
          {hash ? (
            <SafeImg
              src={thumbUrl(hash, 320)}
              alt={it.filename}
              loading="lazy"
              className="h-full w-full object-contain"
            />
          ) : (
            <ImageOff size={18} />
          )}
        </button>
      </div>
      <div className="org-tile-body">
        <div className="org-tile-name" title={it.rel_path || it.filename}>
          {it.filename}
        </div>
        <div className="org-tile-meta">
          {showTier && entry.tier === "suggested" && (
            <span className="org-badge org-badge-ok">建议归入</span>
          )}
          {showTier && entry.tier === "review" && (
            <span className="org-badge org-badge-warn">需要核对</span>
          )}
          {displayName(it.folder)}
          {entry.score !== null && ` · 相似度 ${(entry.score * 100).toFixed(0)}%`}
        </div>
        {entry.reason && <div className="org-tile-reason">{entry.reason}</div>}
        <div className="org-tile-actions">
          {extra}
          <button
            type="button"
            className="org-btn org-btn-small"
            onClick={(e) => {
              e.stopPropagation();
              revealItem(it);
            }}
            title="在资源管理器中显示"
            aria-label={`在资源管理器中显示 ${it.filename}`}
          >
            <FolderOpen size={11} />
            定位
          </button>
          <button
            type="button"
            className="org-btn org-btn-small org-btn-danger"
            onClick={(e) => {
              e.stopPropagation();
              setPendingTrash({ items: delItems, scope: delScope });
            }}
            title={
              delScope === "selected"
                ? `将已选 ${fmtCount(delItems.length)} 张移入回收站`
                : "将当前图片移入回收站"
            }
            aria-label={`移入回收站 ${it.filename}`}
          >
            <Trash2 size={11} />
            回收
          </button>
        </div>
      </div>
      {pendingTrash && (
        <TrashConfirmDialog
          items={pendingTrash.items}
          scope={pendingTrash.scope}
          busy={trashing}
          onCancel={() => {
            if (!trashing) setPendingTrash(null);
          }}
          onConfirm={() => void handleConfirmTrash()}
        />
      )}
    </div>
  );
}

function NewResultsBanner({
  entry,
  snap,
}: {
  entry: CardQueueEntry;
  snap: CardSnapshot;
}) {
  const adoptNewItems = useOrganizeStore((s) => s.adoptNewItems);
  const add = newEntriesForSnapshot(snap, liveEntriesForQueueEntry(entry));
  if (add.length === 0) return null;
  return (
    <div className="org-new-banner" role="status">
      <span>复核期间新增 {add.length} 张结果，未自动加入当前确认范围。</span>
      <button
        type="button"
        onClick={() => adoptNewItems(snap.key)}
        className="org-btn org-btn-small"
      >
        查看并纳入
      </button>
    </div>
  );
}

function KnownCard({
  entry,
  snap,
}: {
  entry: CardQueueEntry;
  snap: CardSnapshot;
}) {
  const {
    chars,
    acting,
    toggleCardCheck,
    setCardChecked,
    confirmCard,
    rejectCardItems,
    retargetCardItems,
  } = useOrganizeStore();
  const loadedWindow = useIncrementalWindow(
    snap.entries.length,
    `${snap.key}:${snap.frozenAt}`,
    REVIEW_PAGE_SIZE,
  );
  const loadedCount = loadedWindow.loaded;
  const loadedEntries = useMemo(
    () => snap.entries.slice(0, loadedCount),
    [snap.entries, loadedCount],
  );
  const [viewer, setViewer] = useState<number | null>(null);
  const { images, startByItemId } = useMemo(
    () => toGroupImages(snap.entries),
    [snap.entries],
  );
  const onZoom = (id: number) => {
    const start = startByItemId.get(id);
    if (start !== undefined) setViewer(start);
  };
  const [retargetIds, setRetargetIds] = useState<number[] | null>(null);
  const [retargetChar, setRetargetChar] = useState("");
  const [viewerTrash, setViewerTrash] = useState<TrashConfirmItem | null>(null);
  const [trashingViewer, setTrashingViewer] = useState(false);
  const picker = pickerChars(chars);
  const char = snap.char ?? "";
  const totalSuggested = snap.entries.filter((e) => e.tier === "suggested").length;
  const totalReview = snap.entries.filter((e) => e.tier === "review").length;
  const suggested = loadedEntries.filter((e) => e.tier === "suggested");
  const review = loadedEntries.filter((e) => e.tier === "review");
  const checkedEntries = snap.entries.filter((e) =>
    snap.checkedIds.includes(e.item.id),
  );
  const uncheckedLoaded = loadedEntries.filter(
    (e) => !snap.checkedIds.includes(e.item.id),
  );
  const checkedIds = checkedEntries.map((e) => e.item.id);
  const uncheckedLoadedIds = uncheckedLoaded.map((e) => e.item.id);
  const loadedIds = loadedEntries.map((e) => e.item.id);
  const suggestedLoadedIds = suggested.map((e) => e.item.id);
  const rangeIds = snap.itemIds;

  const handleConfirmViewerTrash = async () => {
    if (!viewerTrash || trashingViewer) return;
    setTrashingViewer(true);
    try {
      await trashAssets([viewerTrash.id]);
      setViewerTrash(null);
      useUiStore.getState().setNotice("已将 1 张图片移入回收站");
      void useOrganizeStore.getState().load();
    } catch (err) {
      useUiStore.getState().setNotice(`移入回收站失败：${String(err)}`);
    } finally {
      setTrashingViewer(false);
    }
  };

  const skipRemainingInBatch = async () => {
    if (acting || uncheckedLoadedIds.length === 0) return;
    const ok = await requestConfirm({
      title: "确认略过已加载范围内其余候选",
      message: `将已加载的 ${loadedCount} 张中未勾选的 ${uncheckedLoadedIds.length} 张标记为「不是${displayName(char)}」？这些原图不会被删除或移动，将按规则回流到其他候选或未知人物分组。`,
      confirmLabel: "确认都不是",
    });
    if (!ok) return;
    await rejectCardItems(snap.key, uncheckedLoadedIds, { advanceIfParked: true });
  };

  const applyRetarget = async () => {
    const target = retargetChar.trim();
    if (!retargetIds || !target) return;
    if (
      !retargetIds.every((id) => rangeIds.includes(id)) ||
      !(await requestConfirm({
        title: "确认改归人物",
        message: `将从当前冻结范围已勾选的 ${retargetIds.length} 张原图（范围共 ${snap.entries.length} 张）改归「${target}」？`,
        confirmLabel: "确认移动",
      }))
    )
      return;
    const res = await retargetCardItems(snap.key, retargetIds, target);
    if (res) {
      setRetargetIds(null);
      setRetargetChar("");
    }
  };

  const checkedTrashItems: TrashConfirmItem[] = checkedEntries.map((ce) => ({
    id: ce.item.asset_id,
    filename: ce.item.filename,
    content_hash: itemHash(ce.item) || null,
  }));

  const invertLoaded = () => {
    const cur = new Set(snap.checkedIds);
    const toUncheck = loadedIds.filter((id) => cur.has(id));
    const toCheck = loadedIds.filter((id) => !cur.has(id));
    if (toUncheck.length > 0) setCardChecked(snap.key, toUncheck, false);
    if (toCheck.length > 0) setCardChecked(snap.key, toCheck, true);
  };

  const renderTile = (e: CardEntry) => (
    <Tile
      key={e.item.id}
      entry={e}
      checked={snap.checkedIds.includes(e.item.id)}
      selectedItems={checkedTrashItems}
      onCheck={() => toggleCardCheck(snap.key, e.item.id)}
      onZoom={() => onZoom(e.item.id)}
      showTier
      extra={
        <>
          <button
            type="button"
            className="org-btn org-btn-small"
            disabled={acting}
            onClick={() => void rejectCardItems(snap.key, [e.item.id])}
            title="明确拒绝该图片与该人物的匹配，后续不再重复推荐同一人物"
          >
            不是这个人
          </button>
          <button
            type="button"
            className="org-btn org-btn-small"
            disabled={acting}
            onClick={() => {
              setRetargetIds([e.item.id]);
              setRetargetChar("");
            }}
            title="改到其他人（默认只影响这一张）"
          >
            改到其他人
          </button>
        </>
      }
    />
  );

  return (
    <section className="org-card" data-card-kind="known" data-card-char={char}>
      <header className="org-card-head">
        <div className="min-w-0">
          <h3 className="org-card-title">
            <CharacterAvatar name={char} hash={chars.find((c) => c.name === char)?.cover_hash} />
            {displayName(char)}
            {entry.parked && (
              <span className="org-badge">已看·剩 {fmtCount(snap.entries.length)} 张</span>
            )}
          </h3>
          <p className="org-task-line">
            当前任务：核对「{displayName(char)}」的候选图片；确认后只将已勾选的{" "}
            {checkedEntries.length} 张（当前冻结范围共 {snap.entries.length} 张）移入「
            {displayName(char)}」，其余留待处理。
          </p>
        </div>
        <div className="org-card-total" data-card-summary>
          未命名待处理共 {fmtCount(snap.entries.length)} 张（建议归入 {fmtCount(totalSuggested)} · 需核对{" "}
          {fmtCount(totalReview)}）· 已加载 {fmtCount(loadedCount)} / {fmtCount(snap.entries.length)} 张
        </div>
      </header>

      <NewResultsBanner entry={entry} snap={snap} />

      <div
        className="org-toolbar"
        data-review-loaded={loadedCount}
        data-review-total={snap.entries.length}
      >
        <strong>
          范围共 {fmtCount(snap.entries.length)} 张 · 已加载 {fmtCount(loadedCount)} 张 · 已勾选{" "}
          {fmtCount(checkedEntries.length)} 张
        </strong>
        <button className="org-btn" disabled={!images.length} onClick={() => setViewer(0)}>
          <Maximize2 size={14} /> 逐张看大图
        </button>
        <span className="org-hint">
          左键点图选中/取消 · 右键直接放大查看 · 大图支持方向键翻图与空格勾选（可连续浏览整个范围）
        </span>
      </div>
      {viewer !== null && images.length > 0 && (
        <GroupViewer
          items={images}
          start={viewer}
          onClose={() => setViewer(null)}
          onIndexChange={(_index, image) => {
            const entryIndex = snap.entries.findIndex(
              (e) => e.item.asset_id === image.id,
            );
            if (entryIndex >= 0) loadedWindow.ensureIndex(entryIndex);
          }}
          review={{
            label: `${displayName(char)} · 已选 ${checkedIds.length} / ${snap.entries.length} 张`,
            checked: (id) => checkedEntries.some((e) => e.item.asset_id === id),
            toggle: (id) => {
              const hit = snap.entries.find((e) => e.item.asset_id === id);
              if (hit && !acting) toggleCardCheck(snap.key, hit.item.id);
            },
          }}
          extraActions={(assetId) => {
            const hit = snap.entries.find((e) => e.item.asset_id === assetId);
            if (!hit) return null;
            return (
              <>
                <button
                  type="button"
                  disabled={acting}
                  onClick={() => void rejectCardItems(snap.key, [hit.item.id])}
                >
                  不是这个人
                </button>
                <button type="button" onClick={() => revealItem(hit.item)}>
                  定位文件
                </button>
                <button
                  type="button"
                  disabled={acting}
                  onClick={() =>
                    setViewerTrash({
                      id: hit.item.asset_id,
                      filename: hit.item.filename,
                      content_hash: itemHash(hit.item) || null,
                    })
                  }
                >
                  移入回收站
                </button>
              </>
            );
          }}
        />
      )}
      {viewerTrash && (
        <TrashConfirmDialog
          items={[viewerTrash]}
          scope="single"
          busy={trashingViewer}
          onCancel={() => {
            if (!trashingViewer) setViewerTrash(null);
          }}
          onConfirm={() => void handleConfirmViewerTrash()}
        />
      )}
      <div className="org-toolbar">
        <span className="org-checked-count">
          已勾选 <strong>{checkedEntries.length}</strong> 张 / 范围共{" "}
          {snap.entries.length} 张（已加载 {loadedCount} 张）
        </span>
        <button
          type="button"
          className="org-btn org-btn-small"
          disabled={acting || suggestedLoadedIds.length === 0}
          onClick={() => setCardChecked(snap.key, suggestedLoadedIds, true)}
          data-select-suggested-loaded
        >
          全选建议（已加载 {suggestedLoadedIds.length} 张）
        </button>
        <button
          type="button"
          className="org-btn org-btn-small"
          disabled={acting || loadedIds.length === 0}
          onClick={() => setCardChecked(snap.key, loadedIds, true)}
          data-select-loaded
        >
          全选已加载（{loadedCount} 张）
        </button>
        <button
          type="button"
          className="org-btn org-btn-small"
          disabled={acting || snap.itemIds.length === 0}
          onClick={() => setCardChecked(snap.key, rangeIds, true)}
          data-select-range
          title="明确勾选当前冻结范围内的全部已加载和未加载图片"
        >
          全选整个范围（共 {snap.entries.length} 张）
        </button>
        <button
          type="button"
          className="org-btn org-btn-small"
          disabled={acting || loadedIds.length === 0}
          onClick={invertLoaded}
        >
          反选已加载（{loadedCount} 张）
        </button>
        <button
          type="button"
          className="org-btn org-btn-small"
          disabled={acting || checkedEntries.length === 0}
          onClick={() => setCardChecked(snap.key, rangeIds, false)}
        >
          取消勾选（已选 {checkedEntries.length}）
        </button>
        <button
          type="button"
          className="org-btn org-btn-small"
          disabled={acting || checkedEntries.length === 0}
          onClick={() => void rejectCardItems(snap.key, checkedIds)}
          title="拒绝所选图片与该人物的匹配，后续不再重复推荐同一人物"
        >
          不是这个人（所选 {checkedEntries.length}）
        </button>
        <button
          type="button"
          className="org-btn org-btn-small"
          disabled={acting || uncheckedLoadedIds.length === 0}
          onClick={() => void skipRemainingInBatch()}
          data-skip-remaining={snap.key}
          title="仅将已加载范围内未勾选的其余图片一键标为不是此人并按规则回流"
        >
          其余都不是（已加载内未勾选 {uncheckedLoadedIds.length}）
        </button>
        <button
          type="button"
          className="org-btn org-btn-small"
          disabled={acting || checkedEntries.length === 0}
          onClick={() => {
            setRetargetIds(checkedIds);
            setRetargetChar("");
          }}
          title="将所选图片改归其他人物（移动前会明确确认）"
        >
          改到其他人（所选 {checkedEntries.length}）
        </button>
        <button
          type="button"
          className="org-btn org-btn-primary"
          disabled={acting || checkedEntries.length === 0 || !char}
          onClick={() => {
            void requestConfirm({
              title: "确认归入人物",
              message: `将已勾选的 ${checkedEntries.length} 张原图（冻结范围共 ${snap.entries.length} 张，已加载 ${loadedCount} 张）移动到「${char}」？未勾选的图片不会移动。`,
              confirmLabel: "确认移动",
            }).then((ok) => {
              if (ok) void confirmCard(snap.key);
            });
          }}
          data-confirm-card={snap.key}
        >
          <Check size={14} />
          将已勾选的 {checkedEntries.length} 张归入{displayName(char)}
        </button>
      </div>

      {retargetIds && retargetIds.every((id) => rangeIds.includes(id)) && (
        <div className="org-retarget-bar" data-retarget-bar>
          <span>将所选的 {retargetIds.length} 张改归：</span>
          <CharacterPicker
            chars={picker}
            value={retargetChar}
            onChange={setRetargetChar}
            disabled={acting}
            allowCreate
            className="w-48"
            placeholder="搜索或新建人物"
            ariaLabel="改归目标人物"
          />
          <button
            type="button"
            className="org-btn org-btn-primary org-btn-small"
            disabled={acting || !retargetChar.trim()}
            onClick={() => void applyRetarget()}
          >
            确认改归
          </button>
          <button
            type="button"
            className="org-btn org-btn-small"
            disabled={acting}
            onClick={() => {
              setRetargetIds(null);
              setRetargetChar("");
            }}
          >
            取消
          </button>
          <span className="org-hint">
            默认只影响这一张；勾选多张后再点上方「改到其他人（所选）」可一起改。
          </span>
        </div>
      )}

      {suggested.length > 0 && (
        <div className="org-section" data-card-section="suggested">
          <h4 className="org-section-title">
            建议归入
            <span className="org-section-sub">
              {totalSuggested === suggested.length
                ? `${suggested.length} 张可靠候选，已默认勾选`
                : `已加载 ${suggested.length} / 范围共 ${totalSuggested} 张可靠候选（加载后续页时不自动勾选）`}
            </span>
          </h4>
          <div className="org-grid">{suggested.map(renderTile)}</div>
        </div>
      )}
      {review.length > 0 && (
        <div className="org-section" data-card-section="review">
          <h4 className="org-section-title">
            需要核对
            <span className="org-section-sub">
              {totalReview === review.length
                ? `${review.length} 张存疑候选，默认不勾选`
                : `已加载 ${review.length} / 范围共 ${totalReview} 张存疑候选，默认不勾选`}
            </span>
          </h4>
          <div className="org-grid">{review.map(renderTile)}</div>
        </div>
      )}
      {snap.entries.length === 0 && (
        <div className="org-empty-inline">这张人物卡已经没有待处理图片。</div>
      )}
      {snap.entries.length > REVIEW_PAGE_SIZE && (
        <IncrementalFooter
          loaded={loadedCount}
          total={snap.entries.length}
          hasMore={loadedWindow.hasMore}
          sentinelRef={loadedWindow.sentinelRef}
          onLoadMore={loadedWindow.loadMore}
        />
      )}
    </section>
  );
}

function UnknownCard({
  entry,
  snap,
  mergeChecked,
  onToggleMerge,
}: {
  entry: CardQueueEntry;
  snap: CardSnapshot;
  mergeChecked: boolean;
  onToggleMerge: () => void;
}) {
  const {
    chars,
    acting,
    toggleCardCheck,
    setCardChecked,
    confirmCard,
    lockUnknownCard,
  } = useOrganizeStore();
  const [viewer, setViewer] = useState<number | null>(null);
  const [viewerTrash, setViewerTrash] = useState<TrashConfirmItem | null>(null);
  const [trashingViewer, setTrashingViewer] = useState(false);
  const { images, startByItemId } = toGroupImages(snap.entries);
  const onZoom = (id: number) => {
    const start = startByItemId.get(id);
    if (start !== undefined) setViewer(start);
  };
  const [chosen, setChosen] = useState("");
  const picker = pickerChars(chars);
  const checkedEntries = snap.entries.filter((e) =>
    snap.checkedIds.includes(e.item.id),
  );
  const similarity = entry.unknown?.similarity ?? null;
  const handleConfirmViewerTrash = async () => {
    if (!viewerTrash || trashingViewer) return;
    setTrashingViewer(true);
    try {
      await trashAssets([viewerTrash.id]);
      setViewerTrash(null);
      useUiStore.getState().setNotice("已将 1 张图片移入回收站");
      void useOrganizeStore.getState().load();
    } catch (err) {
      useUiStore.getState().setNotice(`移入回收站失败：${String(err)}`);
    } finally {
      setTrashingViewer(false);
    }
  };
  return (
    <section className="org-card" data-card-kind="unknown" data-card-key={snap.key}>
      <header className="org-card-head">
        <div className="min-w-0">
          <h3 className="org-card-title">
            <Users size={16} />
            {entry.merged ? "合并后的未知人物组" : "未知人物组"}
            {entry.merged && <span className="org-badge org-badge-info">已手动合并</span>}
            {similarity !== null && (
              <span className="org-badge">
                最低相似度 {(similarity * 100).toFixed(0)}%
              </span>
            )}
          </h3>
          <p className="org-task-line">
            当前任务：核对这组图片是否同一人物。默认不预勾；只有勾选并确认的图片才会移动（已勾选{" "}
            {checkedEntries.length} 张）。
          </p>
        </div>
        <div className="flex items-center gap-2">
          <label className="org-merge-check" title="勾选多个未知组后可手动合并">
            <input
              type="checkbox"
              checked={mergeChecked}
              onChange={onToggleMerge}
              aria-label="选择本组用于合并"
              data-merge-select={snap.key}
            />
            选入合并
          </label>
          <span className="org-card-total">未命名待处理 {fmtCount(snap.entries.length)} 张</span>
        </div>
      </header>

      <NewResultsBanner entry={entry} snap={snap} />

      <div className="org-toolbar">
        <span className="org-checked-count">
          已勾选 <strong>{checkedEntries.length}</strong> 张 / 共{" "}
          {snap.entries.length} 张
        </span>
        <button
          type="button"
          className="org-btn org-btn-small"
          disabled={!images.length}
          onClick={() => setViewer(0)}
        >
          <Maximize2 size={12} />
          逐张看大图
        </button>
        <button
          type="button"
          className="org-btn org-btn-small"
          disabled={acting}
          onClick={() => setCardChecked(snap.key, snap.itemIds, true)}
          data-select-group="all"
        >
          全选本组
        </button>
        <button
          type="button"
          className="org-btn org-btn-small"
          disabled={acting || snap.itemIds.length === 0}
          onClick={() => {
            const cur = new Set(snap.checkedIds);
            const toUncheck = snap.itemIds.filter((id) => cur.has(id));
            const toCheck = snap.itemIds.filter((id) => !cur.has(id));
            if (toUncheck.length > 0) setCardChecked(snap.key, toUncheck, false);
            if (toCheck.length > 0) setCardChecked(snap.key, toCheck, true);
          }}
        >
          反选
        </button>
        <button
          type="button"
          className="org-btn org-btn-small"
          disabled={acting || checkedEntries.length === 0}
          onClick={() => setCardChecked(snap.key, snap.itemIds, false)}
        >
          取消勾选
        </button>
        <button
          type="button"
          className="org-btn org-btn-small"
          disabled={acting || snap.entries.length === 0}
          onClick={() => void lockUnknownCard(snap.key)}
          title="暂时无法命名时锁定为待命名组；后续新图需你确认后才会加入"
          data-lock-card={snap.key}
        >
          <Lock size={12} />
          锁定为待命名组（{snap.entries.length} 张）
        </button>
        <CharacterPicker
          chars={picker}
          value={chosen}
          onChange={setChosen}
          disabled={acting}
          allowCreate
          className="org-picker"
          placeholder="统一指派到已有或新建人物"
          ariaLabel="为未知人物组选择目标人物"
        />
        <button
          type="button"
          className="org-btn org-btn-primary"
          disabled={acting || checkedEntries.length === 0 || !chosen.trim()}
          onClick={() => {
            const target = chosen.trim();
            if (!target) return;
            void requestConfirm({
              title: "确认归入人物",
              message: `将已勾选的 ${checkedEntries.length} 张原图移动到「${target}」？`,
              confirmLabel: "确认移动",
            }).then((ok) => {
              if (ok) void confirmCard(snap.key, target);
            });
          }}
          data-confirm-card={snap.key}
        >
          <Check size={14} />
          将已勾选的 {checkedEntries.length} 张归入
          {chosen.trim() ? displayName(chosen.trim()) : "所选人物"}
        </button>
      </div>

      {viewer !== null && images.length > 0 && (
        <GroupViewer
          items={images}
          start={viewer}
          onClose={() => setViewer(null)}
          review={{
            label: `${entry.merged ? "合并组" : "未知人物组"} · 已选 ${checkedEntries.length} / ${snap.entries.length} 张`,
            checked: (id) => checkedEntries.some((e) => e.item.asset_id === id),
            toggle: (id) => {
              const hit = snap.entries.find((e) => e.item.asset_id === id);
              if (hit && !acting) toggleCardCheck(snap.key, hit.item.id);
            },
          }}
          extraActions={(assetId) => {
            const hit = snap.entries.find((e) => e.item.asset_id === assetId);
            if (!hit) return null;
            return (
              <>
                <button type="button" onClick={() => revealItem(hit.item)}>
                  定位文件
                </button>
                <button
                  type="button"
                  disabled={acting}
                  onClick={() =>
                    setViewerTrash({
                      id: hit.item.asset_id,
                      filename: hit.item.filename,
                      content_hash: itemHash(hit.item) || null,
                    })
                  }
                >
                  移入回收站
                </button>
              </>
            );
          }}
        />
      )}
      {viewerTrash && (
        <TrashConfirmDialog
          items={[viewerTrash]}
          scope="single"
          busy={trashingViewer}
          onCancel={() => {
            if (!trashingViewer) setViewerTrash(null);
          }}
          onConfirm={() => void handleConfirmViewerTrash()}
        />
      )}

      <div className="org-section">
        <div className="org-grid">
          {snap.entries.map((e) => (
            <Tile
              key={e.item.id}
              entry={e}
              checked={snap.checkedIds.includes(e.item.id)}
              selectedItems={checkedEntries.map((ce) => ({
                id: ce.item.asset_id,
                filename: ce.item.filename,
                content_hash: itemHash(ce.item) || null,
              }))}
              onCheck={() => toggleCardCheck(snap.key, e.item.id)}
              onZoom={() => onZoom(e.item.id)}
              extra={
                <span className="org-hint">
                  左键点图选中/取消 · 右键直接放大查看
                </span>
              }
            />
          ))}
        </div>
      </div>
    </section>
  );
}

function PendingCard({
  entry,
  snap,
}: {
  entry: CardQueueEntry;
  snap: CardSnapshot;
}) {
  const {
    chars,
    acting,
    suggestions,
    toggleCardCheck,
    setCardChecked,
    confirmCard,
    unlockMember,
    updateGroup,
    addGroupMembers,
    loadSuggestions,
  } = useOrganizeStore();
  const [viewer, setViewer] = useState<number | null>(null);
  const [viewerTrash, setViewerTrash] = useState<TrashConfirmItem | null>(null);
  const [trashingViewer, setTrashingViewer] = useState(false);
  const { images, startByItemId } = toGroupImages(snap.entries);
  const onZoom = (id: number) => {
    const start = startByItemId.get(id);
    if (start !== undefined) setViewer(start);
  };
  const groupId = entry.pending?.id ?? Number(snap.key.split(":")[1]);
  const [label, setLabel] = useState(entry.pending?.label ?? "");
  const [chosen, setChosen] = useState(snap.char ?? "");
  const [suggestSel, setSuggestSel] = useState<number[]>([]);
  const picker = pickerChars(chars);
  const checkedEntries = snap.entries.filter((e) =>
    snap.checkedIds.includes(e.item.id),
  );
  const groupSuggestions = suggestions[groupId];
  const handleConfirmViewerTrash = async () => {
    if (!viewerTrash || trashingViewer) return;
    setTrashingViewer(true);
    try {
      await trashAssets([viewerTrash.id]);
      setViewerTrash(null);
      useUiStore.getState().setNotice("已将 1 张图片移入回收站");
      void useOrganizeStore.getState().load();
    } catch (err) {
      useUiStore.getState().setNotice(`移入回收站失败：${String(err)}`);
    } finally {
      setTrashingViewer(false);
    }
  };

  useEffect(() => {
    setLabel(entry.pending?.label ?? "");
  }, [entry.pending?.label]);

  useEffect(() => {
    if (Number.isFinite(groupId)) void loadSuggestions(groupId);
  }, [groupId, loadSuggestions]);

  const commitLabel = () => {
    if (!Number.isFinite(groupId)) return;
    const next = label.trim();
    if (next !== (entry.pending?.label ?? "")) {
      void updateGroup(groupId, next, null);
    }
  };

  return (
    <section className="org-card" data-card-kind="pending" data-card-key={snap.key}>
      <header className="org-card-head">
        <div className="min-w-0">
          <h3 className="org-card-title">
            <Lock size={16} className="text-[var(--warning)]" />
            {entry.pending?.label || `待命名组 #${groupId}`}
            <span className="org-badge org-badge-warn">已锁定</span>
          </h3>
          <p className="org-task-line">
            当前任务：给已锁定的待命名组命名归档。确认后只移走已勾选的{" "}
            {checkedEntries.length} 张，其余保留；后续新图只有你确认后才会加入。
          </p>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <input
            value={label}
            onChange={(e) => setLabel(e.target.value)}
            onBlur={commitLabel}
            onKeyDown={(e) => {
              if (e.key === "Enter") commitLabel();
            }}
            placeholder={`待命名组 #${groupId}（可填临时标签）`}
            aria-label="待命名组标签"
            className="org-label-input"
          />
          <span className="org-card-total">{fmtCount(snap.entries.length)} 张已锁定</span>
        </div>
      </header>

      <NewResultsBanner entry={entry} snap={snap} />

      <div className="org-toolbar">
        <span className="org-checked-count">
          已勾选 <strong>{checkedEntries.length}</strong> 张
        </span>
        <button
          type="button"
          className="org-btn org-btn-small"
          disabled={acting}
          onClick={() => setCardChecked(snap.key, snap.itemIds, true)}
        >
          全选本组
        </button>
        <button
          type="button"
          className="org-btn org-btn-small"
          disabled={acting || snap.itemIds.length === 0}
          onClick={() => {
            const cur = new Set(snap.checkedIds);
            const toUncheck = snap.itemIds.filter((id) => cur.has(id));
            const toCheck = snap.itemIds.filter((id) => !cur.has(id));
            if (toUncheck.length > 0) setCardChecked(snap.key, toUncheck, false);
            if (toCheck.length > 0) setCardChecked(snap.key, toCheck, true);
          }}
        >
          反选
        </button>
        <button
          type="button"
          className="org-btn org-btn-small"
          disabled={acting || checkedEntries.length === 0}
          onClick={() => setCardChecked(snap.key, snap.itemIds, false)}
        >
          取消勾选
        </button>
        <CharacterPicker
          chars={picker}
          value={chosen}
          onChange={setChosen}
          disabled={acting}
          allowCreate
          className="org-picker"
          placeholder="搜索或新建人物名"
          ariaLabel={`为待命名组 ${groupId} 选择人物`}
        />
        <button
          type="button"
          className="org-btn org-btn-primary"
          disabled={acting || checkedEntries.length === 0 || !chosen.trim()}
          onClick={() => {
            const target = chosen.trim();
            if (!target) return;
            void requestConfirm({
              title: "确认归入人物",
              message: `将已勾选的 ${checkedEntries.length} 张原图移动到「${target}」？`,
              confirmLabel: "确认移动",
            }).then((ok) => {
              if (ok) void confirmCard(snap.key, target);
            });
          }}
          data-confirm-card={snap.key}
        >
          <Archive size={14} />
          将已勾选的 {checkedEntries.length} 张归入
          {chosen.trim() ? displayName(chosen.trim()) : "所选人物"}
        </button>
      </div>

      {viewer !== null && images.length > 0 && (
        <GroupViewer
          items={images}
          start={viewer}
          onClose={() => setViewer(null)}
          review={{
            label: `${entry.pending?.label || `待命名组 #${groupId}`} · 已选 ${checkedEntries.length} / ${snap.entries.length} 张`,
            checked: (id) => checkedEntries.some((e) => e.item.asset_id === id),
            toggle: (id) => {
              const hit = snap.entries.find((e) => e.item.asset_id === id);
              if (hit && !acting) toggleCardCheck(snap.key, hit.item.id);
            },
          }}
          extraActions={(assetId) => {
            const hit = snap.entries.find((e) => e.item.asset_id === assetId);
            if (!hit) return null;
            return (
              <>
                <button type="button" onClick={() => revealItem(hit.item)}>
                  定位文件
                </button>
                <button
                  type="button"
                  disabled={acting}
                  onClick={() =>
                    setViewerTrash({
                      id: hit.item.asset_id,
                      filename: hit.item.filename,
                      content_hash: itemHash(hit.item) || null,
                    })
                  }
                >
                  移入回收站
                </button>
              </>
            );
          }}
        />
      )}
      {viewerTrash && (
        <TrashConfirmDialog
          items={[viewerTrash]}
          scope="single"
          busy={trashingViewer}
          onCancel={() => {
            if (!trashingViewer) setViewerTrash(null);
          }}
          onConfirm={() => void handleConfirmViewerTrash()}
        />
      )}

      <div className="org-section">
        <div className="org-grid">
          {snap.entries.map((e) => (
            <Tile
              key={e.item.id}
              entry={e}
              checked={snap.checkedIds.includes(e.item.id)}
              selectedItems={checkedEntries.map((ce) => ({
                id: ce.item.asset_id,
                filename: ce.item.filename,
                content_hash: itemHash(ce.item) || null,
              }))}
              onCheck={() => toggleCardCheck(snap.key, e.item.id)}
              onZoom={() => onZoom(e.item.id)}
              extra={
                <button
                  type="button"
                  className="org-btn org-btn-small"
                  disabled={acting}
                  onClick={() => void unlockMember(groupId, e.item.id)}
                  title="移出待命名组，回到待审"
                >
                  <Unlock size={11} />
                  移出锁定
                </button>
              }
            />
          ))}
        </div>
      </div>

      <div className="org-suggestions">
        <div className="flex flex-wrap items-center gap-2">
          <button
            type="button"
            className="org-btn org-btn-small"
            disabled={acting}
            onClick={() => void loadSuggestions(groupId)}
            data-load-suggestions={groupId}
          >
            <Sparkles size={12} />
            AI 建议补入
          </button>
          <span className="org-hint">
            AI 只读建议，不会修改已锁定组；需你确认后才会加入。
          </span>
          {suggestSel.length > 0 && (
            <button
              type="button"
              className="org-btn org-btn-primary org-btn-small"
              disabled={acting}
              onClick={async () => {
                const ok = await addGroupMembers(groupId, suggestSel);
                if (ok) setSuggestSel([]);
              }}
              data-confirm-suggestions
            >
              同意加入所选（{suggestSel.length}）
            </button>
          )}
        </div>
        {groupSuggestions && (
          <div className="org-suggestion-grid">
            {groupSuggestions.length === 0 ? (
              <span className="org-hint">暂无新的 AI 建议。</span>
            ) : (
              groupSuggestions.map((it) => {
                const on = suggestSel.includes(it.id);
                return (
                  <label
                    key={it.id}
                    className={`org-suggestion-item ${on ? "org-tile-on" : ""}`}
                  >
                    <input
                      type="checkbox"
                      checked={on}
                      onChange={() =>
                        setSuggestSel((cur) =>
                          cur.includes(it.id)
                            ? cur.filter((x) => x !== it.id)
                            : [...cur, it.id],
                        )
                      }
                      aria-label={`选择补入图片 ${it.filename}`}
                    />
                    <span className="truncate" title={it.filename}>
                      {it.filename}
                    </span>
                  </label>
                );
              })
            )}
          </div>
        )}
      </div>
    </section>
  );
}

function uncertainReason(item: OrganizeItemDto): string {
  switch (item.ai_state) {
    case "none":
      return "尚未 AI 识图";
    case "no_face":
      return "未检测到人脸";
    case "error":
      return item.ai_error
        ? `读取/解码失败：${item.ai_error}`
        : "读取/解码失败，未能完成识图";
    case "stale":
      return "AI 结果已过期";
    case "ok":
      if (item.candidates.length > 0) {
        const topScore = item.candidates[0]?.score;
        if (
          typeof topScore === "number" &&
          Number.isFinite(topScore) &&
          topScore < KNOWN_REVIEW_MIN_SCORE
        ) {
          return `与已知人物最高相似度 ${(topScore * 100).toFixed(0)}%，低于 ${(KNOWN_REVIEW_MIN_SCORE * 100).toFixed(0)}% 核对门槛，已归入未知范围`;
        }
        return "候选接近或依据不足，需人工核对";
      }
      return item.rejected_candidates.length > 0
        ? "候选已全部被拒绝"
        : "未返回候选人物（并非已拒绝，需人工核对或重新识图）";
    default:
      return item.ai_error ?? item.reason ?? "存疑";
  }
}

function UncertainCard({ entry }: { entry: CardQueueEntry }) {
  const { acting, deferItems } = useOrganizeStore();
  const items = entry.uncertainItems ?? [];
  const entries: CardEntry[] = items.map((item) => ({
    item,
    tier: "review",
    score: null,
    reason: uncertainReason(item),
  }));
  const onZoom = useZoom(entries);
  return (
    <section className="org-card" data-card-kind="uncertain">
      <header className="org-card-head">
        <div className="min-w-0">
          <h3 className="org-card-title">
            <Users size={16} />
            存疑图片（单列）
          </h3>
          <p className="org-task-line">
            以下 {items.length} 张暂无法可靠归组，单列供放大查看；不会自动移动，也不会自动勾选。
          </p>
        </div>
        <div className="org-card-total">{fmtCount(items.length)} 张</div>
      </header>
      <div className="org-section">
        <div className="org-grid">
          {entries.map((e) => (
            <Tile
              key={e.item.id}
              entry={e}
              onZoom={() => onZoom(e.item.id)}
              extra={
                <button
                  type="button"
                  className="org-btn org-btn-small"
                  disabled={acting}
                  onClick={() => void deferItems([e.item.id])}
                  title="暂缓处理，稍后可在「暂缓」中恢复"
                >
                  暂缓
                </button>
              }
            />
          ))}
        </div>
        <p className="org-hint mt-2">
          需要手动指派时，可到「全部清单」选择人物归档，或点击缩略图放大核对。
        </p>
      </div>
    </section>
  );
}

function queueLabel(q: CardQueueEntry): string {
  if (q.kind === "known") return displayName(q.char ?? "");
  if (q.kind === "unknown") {
    return q.merged ? "合并未知组" : "未知人物组";
  }
  if (q.kind === "pending") {
    return q.pending?.label || `待命名 #${q.pending?.id ?? ""}`;
  }
  return "存疑图片";
}

function queueCountText(q: CardQueueEntry): string {
  if (q.kind === "known" && q.parked) {
    return `已看·剩 ${fmtCount(q.count)} 张`;
  }
  if (q.kind === "pending") {
    return `已锁 ${fmtCount(q.count)}`;
  }
  return `待处理 ${fmtCount(q.count)}`;
}

function queueTitle(q: CardQueueEntry): string {
  if (q.kind === "known") {
    const name = displayName(q.char ?? "");
    if (q.parked) {
      return `${name}：已审过，未命名待处理剩 ${fmtCount(q.count)} 张（已搁置，点击可随时切回）`;
    }
    const sug = q.known?.suggested.length ?? 0;
    const rev = q.known?.review.length ?? 0;
    return `${name}：未命名待处理共 ${fmtCount(q.count)} 张（建议归入 ${fmtCount(sug)} · 需核对 ${fmtCount(rev)}）`;
  }
  return `${q.title}（未命名待处理 ${fmtCount(q.count)} 张）`;
}

export default function OrganizeHome() {
  const store = useOrganizeStore();
  const queue = buildCardQueue({
    known: store.knownCards,
    unknown: store.unknownGroups,
    uncertain: store.uncertain,
    mergedUnknown: store.mergedUnknown,
    consumedUnknownItems: store.consumedUnknownItems,
    groups: store.groups,
    snapshots: store.snapshots,
    touchedCardKeys: store.touchedCardKeys,
  });
  const activeKey =
    store.activeCardKey && queue.some((q) => q.key === store.activeCardKey)
      ? store.activeCardKey
      : queue[0]?.key ?? null;
  const activeEntry = queue.find((q) => q.key === activeKey) ?? queue[0] ?? null;
  const [mergeSel, setMergeSel] = useState<string[]>([]);
  const validMergeSel = mergeSel.filter((k) =>
    queue.some((q) => q.key === k && q.kind === "unknown"),
  );
  const unknownEntries = useMemo(
    () => queue.filter((q) => q.kind === "unknown"),
    [queue],
  );
  const unknownQueueCount = unknownEntries.length;
  const unknownWindow = useIncrementalWindow(
    unknownEntries.length,
    `unknown:${store.state?.round?.id ?? ""}:${store.state?.round?.updated_at ?? ""}`,
    UNKNOWN_GROUP_PAGE_SIZE,
  );
  const activeUnknownIndex = unknownEntries.findIndex(
    (q) => q.key === activeKey,
  );
  const unknownRefs = useRef<Record<string, HTMLDivElement | null>>({});
  const lastScrolledUnknown = useRef<string | null>(null);

  useEffect(() => {
    if (!activeKey) return;
    const entry = queue.find((q) => q.key === activeKey);
    if (
      store.activeCardKey !== activeKey ||
      (entry && entry.kind !== "uncertain" && !store.snapshots[activeKey])
    ) {
      store.openCard(activeKey);
    }
  }, [activeKey, store, queue]);

  // Keep the active unknown group inside the continuously loaded group window.
  const ensureUnknownIndex = unknownWindow.ensureIndex;
  useEffect(() => {
    if (activeEntry?.kind !== "unknown" || activeUnknownIndex < 0) return;
    ensureUnknownIndex(activeUnknownIndex);
  }, [activeEntry?.kind, activeUnknownIndex, ensureUnknownIndex]);

  const visibleUnknownCount = Math.min(
    unknownEntries.length,
    Math.max(
      unknownWindow.loaded,
      activeEntry?.kind === "unknown" && activeUnknownIndex >= 0
        ? activeUnknownIndex + 1
        : 0,
    ),
  );
  const visibleUnknown = unknownEntries.slice(0, visibleUnknownCount);
  const visibleUnknownKeys = visibleUnknown.map((q) => q.key).join("|");

  // Freeze/ensure snapshots for every visible group card (single-group scope).
  useEffect(() => {
    if (activeEntry?.kind !== "unknown") return;
    for (const key of visibleUnknownKeys.split("|")) {
      if (key && !store.snapshots[key]) store.ensureSnapshot(key);
    }
  }, [activeEntry?.kind, visibleUnknownKeys, store]);

  // Scroll the clicked group card into view inside the continuous list.
  useEffect(() => {
    if (activeEntry?.kind !== "unknown" || !activeKey) return;
    if (lastScrolledUnknown.current === activeKey) return;
    lastScrolledUnknown.current = activeKey;
    unknownRefs.current[activeKey]?.scrollIntoView({ block: "nearest" });
  }, [activeEntry?.kind, activeKey, store.snapshots, visibleUnknownKeys]);

  if (queue.length === 0) {
    return (
      <div className="org-empty-state" data-organize-cards-empty>
        <Users size={28} className="text-[var(--text-faint)]" />
        {store.aiRunning ? (
          <p>
            AI 正在后台分批处理（剩余 {fmtCount(store.aiRemaining)}），首批结果出来后会自动出现在这里，可先复核已有内容。
          </p>
        ) : store.aiRemaining > 0 || store.clusterPending ? (
          <p>
            还有待处理任务（未识图 {fmtCount(store.aiRemaining)} 张
            {store.clusterPending ? "，待生成未知人物分组" : ""}）。点击顶部「继续整理」开始后台处理，结果会分批出现。
          </p>
        ) : (
          <p>
            当前没有待处理的人物卡。可在「暂缓」「冲突」「全部清单」中查看其他图片，或到「识图工具」中按需识别已有角色、对未知角色分组或评估识别准确度。
          </p>
        )}
      </div>
    );
  }

  const entry = activeEntry ?? queue[0];
  const snap =
    entry.kind === "uncertain" ? null : store.snapshots[entry.key] ?? null;
  const toggleMergeFor = (key: string) =>
    setMergeSel((cur) =>
      cur.includes(key) ? cur.filter((k) => k !== key) : [...cur, key],
    );

  return (
    <div className="org-home" data-organize-home>
      <div className="org-queue-wrap">
        <div className="org-queue" role="tablist" aria-label="人物卡队列">
          {queue.map((q) => {
            const snapQ =
              q.kind === "uncertain" ? null : store.snapshots[q.key] ?? null;
            const newCount =
              snapQ && !q.orphan
                ? newEntriesForSnapshot(snapQ, liveEntriesForQueueEntry(q)).length
                : 0;
            return (
              <button
                key={q.key}
                type="button"
                role="tab"
                aria-selected={q.key === activeKey}
                data-card-key={q.key}
                data-card-kind={q.kind}
                data-card-parked={q.parked ? "true" : undefined}
                onClick={() => store.openCard(q.key)}
                className={`org-queue-pill ${q.key === activeKey ? "org-queue-pill-on" : ""} ${q.parked ? "org-queue-pill-parked" : ""}`}
                title={queueTitle(q)}
              >
                {q.char && <CharacterAvatar name={q.char} hash={store.chars.find((c) => c.name === q.char)?.cover_hash} />}
                <span className="truncate">{queueLabel(q)}</span>
                <span className="org-queue-count">{queueCountText(q)}</span>
                {newCount > 0 && (
                  <span
                    className="org-queue-new"
                    title={`新到 ${newCount} 张，尚未加入当前确认`}
                  >
                    +{newCount}
                  </span>
                )}
              </button>
            );
          })}
        </div>
        {(unknownQueueCount >= 2 || validMergeSel.length > 0) && (
          <div className="org-merge-bar">
            <span>
              {validMergeSel.length > 0
                ? `已选 ${validMergeSel.length} 个未知组用于合并`
                : "有多个未知组时可手动合并："}
            </span>
            <button
              type="button"
              className="org-btn org-btn-primary org-btn-small"
              disabled={validMergeSel.length < 2}
              onClick={() => {
                const key = store.mergeUnknownGroups(validMergeSel);
                setMergeSel([]);
                if (key) store.openCard(key);
              }}
              data-merge-groups
            >
              合并所选组（{validMergeSel.length}）
            </button>
            {validMergeSel.length > 0 && (
              <button
                type="button"
                className="org-btn org-btn-small"
                onClick={() => setMergeSel([])}
              >
                清空选择
              </button>
            )}
            <span className="org-hint">
              在未知组右上角勾选「选入合并」，再点此合并。
            </span>
          </div>
        )}
      </div>

      {entry.kind === "uncertain" ? (
        <UncertainCard entry={entry} />
      ) : entry.kind === "unknown" ? (
        <div
          className="flex flex-col gap-4"
          data-unknown-browser
          data-loaded-groups={visibleUnknown.length}
          data-total-groups={unknownEntries.length}
        >
          {visibleUnknown.map((q) => {
            const groupSnap = store.snapshots[q.key] ?? null;
            const isActive = q.key === entry.key;
            return (
              <div
                key={q.key}
                ref={(el) => {
                  unknownRefs.current[q.key] = el;
                }}
                data-unknown-browser-card={q.key}
                data-active-group={isActive ? "true" : undefined}
                className={
                  isActive
                    ? "rounded-xl ring-1 ring-[var(--accent)]/40"
                    : undefined
                }
              >
                {groupSnap ? (
                  <UnknownCard
                    entry={q}
                    snap={groupSnap}
                    mergeChecked={validMergeSel.includes(q.key)}
                    onToggleMerge={() => toggleMergeFor(q.key)}
                  />
                ) : (
                  <div className="org-card org-card-loading">
                    <RefreshCw size={16} className="animate-spin" />
                    正在准备未知人物组…
                  </div>
                )}
              </div>
            );
          })}
          {unknownEntries.length > UNKNOWN_GROUP_PAGE_SIZE && (
            <IncrementalFooter
              loaded={visibleUnknown.length}
              total={unknownEntries.length}
              hasMore={visibleUnknown.length < unknownEntries.length}
              sentinelRef={unknownWindow.sentinelRef}
              onLoadMore={() =>
                unknownWindow.ensureCount(
                  visibleUnknown.length + UNKNOWN_GROUP_PAGE_SIZE,
                )
              }
              unit="组"
            />
          )}
        </div>
      ) : !snap ? (
        <div className="org-card org-card-loading">
          <RefreshCw size={16} className="animate-spin" />
          正在准备人物卡…
        </div>
      ) : entry.kind === "known" ? (
        <KnownCard key={entry.key} entry={entry} snap={snap} />
      ) : (
        <PendingCard key={entry.key} entry={entry} snap={snap} />
      )}
    </div>
  );
}
