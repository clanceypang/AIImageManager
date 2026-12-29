import { useEffect } from "react";
import { AlertTriangle, BookmarkCheck, Trash2, Users, X } from "lucide-react";
import type { AssetDto, CharacterDto, KeepRejectedItem } from "@/lib/ipc";
import { thumbUrl } from "@/lib/ipc";
import { displayName, fmtCount } from "@/lib/format";
import SafeImg from "@/components/SafeImg";
import CharacterPicker from "@/components/CharacterPicker";
import type { DeleteScope } from "./screeningLogic";

function useEscape(enabled: boolean, onClose: () => void) {
  useEffect(() => {
    if (!enabled) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || e.isComposing) return;
      e.preventDefault();
      e.stopPropagation();
      onClose();
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [enabled, onClose]);
}

/**
 * Confirmation for every delete entry point (docs/13 §2). Shows the exact
 * count and thumbnails of the frozen targets so the user confirms once.
 */
export function ScreeningDeleteDialog({
  ids,
  scope,
  assets,
  busy,
  onCancel,
  onConfirm,
}: {
  ids: number[];
  scope: DeleteScope;
  assets: AssetDto[];
  busy: boolean;
  onCancel: () => void;
  onConfirm: () => void;
}) {
  useEscape(!busy, onCancel);
  const count = ids.length;
  const summary =
    scope === "selected"
      ? `将已选的 ${fmtCount(count)} 张移入回收站`
      : "将当前这 1 张移入回收站";
  return (
    <div
      className="screen-dialog-backdrop"
      onClick={() => {
        if (!busy) onCancel();
      }}
    >
      <div
        role="dialog"
        aria-modal="true"
        aria-label="确认移入回收站"
        className="screen-dialog"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="screen-dialog-head">
          <AlertTriangle size={16} className="text-[var(--warning)]" />
          <h3 className="text-sm font-semibold">{summary}</h3>
        </div>
        <div className="screen-dialog-body">
          <p className="text-xs text-[var(--text-muted)]">
            以下 {fmtCount(count)} 张图片将被移入回收站：
          </p>
          <div className="screen-dialog-thumbs" data-testid="delete-thumbs">
            {ids.map((id) => {
              const asset = assets.find((a) => a.id === id);
              return (
                <div
                  key={id}
                  className="screen-dialog-thumb"
                  title={asset?.filename ?? `#${id}`}
                >
                  {asset?.content_hash ? (
                    <SafeImg
                      src={thumbUrl(asset.content_hash, 320)}
                      alt={asset.filename}
                      loading="lazy"
                    />
                  ) : (
                    <div className="flex h-full items-center justify-center text-[var(--text-faint)]">
                      <Users size={18} />
                    </div>
                  )}
                  <span>{asset?.filename ?? `#${id}`}</span>
                </div>
              );
            })}
          </div>
          <p className="mt-3 text-[11px] text-[var(--text-faint)]">
            取消不会移动任何文件。确认后在回收站可恢复；部分失败时未移动项会保留勾选并说明原因。
          </p>
        </div>
        <div className="screen-dialog-actions">
          <button
            type="button"
            onClick={onCancel}
            disabled={busy}
            className="rounded-md px-3 py-1.5 text-sm text-[var(--text-muted)] hover:bg-[var(--bg-hover)] disabled:opacity-50"
          >
            取消
          </button>
          <button
            type="button"
            onClick={onConfirm}
            disabled={busy || count === 0}
            className="flex items-center gap-1.5 rounded-md bg-[var(--danger)] px-3 py-1.5 text-sm font-medium text-white hover:opacity-90 disabled:opacity-50"
          >
            <Trash2 size={14} />
            {busy ? "处理中…" : `移入回收站（${fmtCount(count)} 张）`}
          </button>
        </div>
      </div>
    </div>
  );
}

/**
 * Unconfirmed pick-draft guard shown before switching character, switching
 * filter scope, or exiting the screening workbench (D1 / V3-01).
 */
export function ScreeningDraftGuardDialog({
  character,
  pickedCount,
  actionLabel,
  saving = false,
  onStay,
  onSaveAndContinue,
  onDiscardAndContinue,
}: {
  character: string;
  pickedCount: number;
  actionLabel: string;
  saving?: boolean;
  onStay: () => void;
  onSaveAndContinue?: () => void;
  onDiscardAndContinue: () => void;
}) {
  useEscape(!saving, onStay);
  return (
    <div
      className="screen-dialog-backdrop"
      onClick={() => {
        if (!saving) onStay();
      }}
    >
      <div
        role="dialog"
        aria-modal="true"
        aria-label="本轮挑选草稿尚未确认"
        data-testid="screening-draft-guard"
        className="screen-dialog"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="screen-dialog-head">
          <AlertTriangle size={16} className="text-[var(--warning)]" />
          <h3 className="text-sm font-semibold">本轮挑选草稿尚未确认</h3>
        </div>
        <div className="screen-dialog-body">
          <p className="text-xs text-[var(--text-muted)]">
            当前「{displayName(character)}」有{" "}
            <strong>{fmtCount(pickedCount)}</strong> 张未确认的挑选草稿。
          </p>
          <p className="mt-2 text-xs text-[var(--text-faint)]">
            可暂存断点稍后回到当前位置续筛，或放弃本轮草稿后再{actionLabel}；无论哪种选择，都不会把旧人物草稿带入新范围，也不会移动或删除任何原图。
          </p>
        </div>
        <div className="screen-dialog-actions">
          <button
            type="button"
            disabled={saving}
            onClick={onStay}
            className="v3-accent-btn rounded-md bg-[var(--accent-solid)] px-3 py-1.5 text-sm font-medium text-[color:var(--accent-fg,#fff)] hover:bg-[var(--accent-solid-hover)] disabled:opacity-50"
          >
            留在此处继续
          </button>
          {onSaveAndContinue && (
            <button
              type="button"
              data-testid="draft-guard-save"
              disabled={saving}
              onClick={onSaveAndContinue}
              className="rounded-md border border-[var(--accent)] bg-[var(--accent-soft)] px-3 py-1.5 text-sm font-medium text-[var(--accent)] hover:opacity-90 disabled:opacity-50"
            >
              {saving ? "正在暂存…" : `暂存断点并${actionLabel}`}
            </button>
          )}
          <button
            type="button"
            data-testid="draft-guard-discard"
            disabled={saving}
            onClick={onDiscardAndContinue}
            className="rounded-md border border-[var(--border)] px-3 py-1.5 text-sm text-[var(--text-muted)] hover:bg-[var(--bg-hover)] hover:text-[var(--text)] disabled:opacity-50"
          >
            放弃本轮并{actionLabel}
          </button>
        </div>
      </div>
    </div>
  );
}

/** Assign the current selection to an existing character or a new one. */
export function ScreeningAssignDialog({
  count,
  characters,
  current,
  target,
  onTargetChange,
  busy,
  onCancel,
  onConfirm,
}: {
  count: number;
  characters: CharacterDto[];
  current: string;
  target: string;
  onTargetChange: (value: string) => void;
  busy: boolean;
  onCancel: () => void;
  onConfirm: () => void;
}) {
  useEscape(!busy, onCancel);
  const options = characters.filter((c) => c.name !== current);
  const trimmed = target.trim();
  const isNew =
    trimmed.length > 0 && !characters.some((c) => c.name === trimmed);
  return (
    <div
      className="screen-dialog-backdrop"
      onClick={() => {
        if (!busy) onCancel();
      }}
    >
      <div
        role="dialog"
        aria-modal="true"
        aria-label="指派到人物"
        className="screen-dialog"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="screen-dialog-head">
          <h3 className="text-sm font-semibold">指派到人物</h3>
        </div>
        <div className="screen-dialog-body">
          <p className="text-xs text-[var(--text-muted)]">
            将已勾选的 {fmtCount(count)} 张图片指派到：
          </p>
          <div className="mt-2">
            <CharacterPicker
              chars={options}
              value={target}
              onChange={onTargetChange}
              onPick={onTargetChange}
              placeholder="搜索人物名 / 拼音 / 首字母，或输入新人物名…"
              allowCreate
              autoFocus
              disabled={busy}
              ariaLabel="选择目标人物"
            />
          </div>
          <p className="mt-2 text-xs text-[var(--text-faint)]">
            原人物：{displayName(current)}
            {trimmed
              ? ` · 目标：${trimmed}${isNew ? "（新建人物）" : ""}`
              : " · 请选择或输入目标人物"}
          </p>
          {trimmed && trimmed === current && (
            <p className="mt-1 text-xs text-[var(--danger)]">
              目标人物与原人物相同，图片不会被移动。
            </p>
          )}
          <p className="mt-2 text-[11px] text-[var(--text-faint)]">
            仅移动已勾选的图片；成功后未移动项（跳过或失败）会保留勾选并说明原因。
          </p>
        </div>
        <div className="screen-dialog-actions">
          <button
            type="button"
            onClick={onCancel}
            disabled={busy}
            className="rounded-md px-3 py-1.5 text-sm text-[var(--text-muted)] hover:bg-[var(--bg-hover)] disabled:opacity-50"
          >
            取消
          </button>
          <button
            type="button"
            onClick={onConfirm}
            disabled={busy || !trimmed}
            className="v3-accent-btn rounded-md bg-[var(--accent-solid)] px-3 py-1.5 text-sm font-medium text-[color:var(--accent-fg,#fff)] hover:bg-[var(--accent-solid-hover)] disabled:opacity-50"
          >
            {busy ? "处理中…" : `指派到「${trimmed || "…"}」`}
          </button>
        </div>
      </div>
    </div>
  );
}

/**
 * Review & confirm modal for ordinary keep ("普通保留", docs/22 V3-06).
 * Shows the exact real effective count, allows removing items from the draft
 * before confirming, disables confirm at 0 items, and preserves draft + retry
 * on write failure or content-changed rejection.
 */
export function ScreeningKeepReviewDialog({
  ids,
  assets,
  busy,
  error,
  rejected,
  onRemoveId,
  onRemoveRejected,
  onCancel,
  onConfirm,
}: {
  ids: number[];
  assets: AssetDto[];
  busy: boolean;
  error: string | null;
  rejected: KeepRejectedItem[];
  onRemoveId: (id: number) => void;
  onRemoveRejected: () => void;
  onCancel: () => void;
  onConfirm: () => void;
}) {
  useEscape(!busy, onCancel);
  const validItems = ids
    .map((id) => assets.find((a) => a.id === id))
    .filter((a): a is AssetDto => Boolean(a));
  const count = validItems.length;
  const rejectedMap = new Map(rejected.map((r) => [r.asset_id, r.message]));
  return (
    <div
      className="screen-dialog-backdrop"
      onClick={() => {
        if (!busy) onCancel();
      }}
    >
      <div
        role="dialog"
        aria-modal="true"
        aria-label="复核并确认普通保留"
        data-testid="screening-keep-review"
        className="screen-dialog"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="screen-dialog-head">
          <BookmarkCheck size={16} className="text-[var(--accent)]" />
          <h3 className="text-sm font-semibold">
            复核并确认普通保留（待确认 {fmtCount(count)} 张）
          </h3>
        </div>
        <div className="screen-dialog-body">
          <p className="text-xs text-[var(--text-muted)]">
            确认后仅记入普通保留，不会自动点亮爱心，也不会移动或删除任何原图。可在下方直接移出不需要的图片。
          </p>
          {error && (
            <div
              role="alert"
              className="mt-2 rounded-md border border-[var(--danger)]/50 bg-[var(--danger)]/10 px-2.5 py-2 text-xs text-[var(--danger)]"
            >
              <div>{error}</div>
              {rejected.length > 0 && (
                <div className="mt-1.5 flex items-center justify-between gap-2">
                  <span>共 {fmtCount(rejected.length)} 张失效或内容已变化</span>
                  <button
                    type="button"
                    className="rounded border border-[var(--danger)]/60 px-2 py-0.5 text-[11px] font-medium hover:bg-[var(--danger)] hover:text-white"
                    onClick={onRemoveRejected}
                  >
                    一键移出问题项
                  </button>
                </div>
              )}
            </div>
          )}
          {count === 0 ? (
            <div className="mt-3 rounded-md border border-dashed border-[var(--border)] px-3 py-6 text-center text-xs text-[var(--text-faint)]">
              当前待确认清单为 0 张，无法提交；可关闭弹窗继续挑选。
            </div>
          ) : (
            <div className="screen-dialog-thumbs" data-testid="keep-review-thumbs">
              {validItems.map((asset) => {
                const rejReason = rejectedMap.get(asset.id);
                return (
                  <div
                    key={asset.id}
                    className={`screen-dialog-thumb${rejReason ? " ring-2 ring-[var(--danger)]" : ""}`}
                    title={
                      rejReason
                        ? `${asset.filename}：${rejReason}`
                        : asset.filename
                    }
                  >
                    {asset.content_hash ? (
                      <SafeImg
                        src={thumbUrl(asset.content_hash, 320)}
                        alt={asset.filename}
                        loading="lazy"
                      />
                    ) : (
                      <div className="flex h-full items-center justify-center text-[var(--text-faint)]">
                        <Users size={18} />
                      </div>
                    )}
                    <button
                      type="button"
                      className="screen-dialog-thumb-rm"
                      aria-label={`从复核清单移出 ${asset.filename}`}
                      title="移出本轮挑选草稿"
                      disabled={busy}
                      onClick={() => onRemoveId(asset.id)}
                    >
                      <X size={11} />
                    </button>
                    <span>{asset.filename}</span>
                  </div>
                );
              })}
            </div>
          )}
        </div>
        <div className="screen-dialog-actions">
          <button
            type="button"
            onClick={onCancel}
            disabled={busy}
            className="rounded-md px-3 py-1.5 text-sm text-[var(--text-muted)] hover:bg-[var(--bg-hover)] disabled:opacity-50"
          >
            返回继续挑选
          </button>
          <button
            type="button"
            data-testid="keep-review-confirm-btn"
            onClick={onConfirm}
            disabled={busy || count === 0}
            className="v3-accent-btn flex items-center gap-1.5 rounded-md bg-[var(--accent-solid)] px-3 py-1.5 text-sm font-medium text-[color:var(--accent-fg,#fff)] hover:bg-[var(--accent-solid-hover)] disabled:cursor-not-allowed disabled:opacity-45"
          >
            <BookmarkCheck size={14} />
            {busy
              ? "写入中…"
              : error
                ? `重试确认（${fmtCount(count)} 张）`
                : `确认保留（${fmtCount(count)} 张）`}
          </button>
        </div>
      </div>
    </div>
  );
}
