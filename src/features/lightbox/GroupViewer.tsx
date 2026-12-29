import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { revealAsset, type AssetDto } from "@/lib/ipc";
import Lightbox from "./Lightbox";

export type GroupImage = {
  id: number;
  hash: string;
  title: string;
  folder?: string;
};

const noop = () => {};

function clampIndex(value: number, length: number): number {
  if (length <= 0) return 0;
  if (!Number.isFinite(value)) return 0;
  return Math.min(length - 1, Math.max(0, Math.trunc(value)));
}

function toAssetDto(image: GroupImage): AssetDto {
  return {
    id: image.id,
    rel_path: "",
    path: "",
    folder: image.folder ?? "",
    filename: image.title,
    ext: "",
    size: 0,
    mtime: 0,
    width: 0,
    height: 0,
    content_hash: image.hash,
    rating: 0,
    favorite: 0,
  };
}

export default function GroupViewer({
  items,
  start,
  onClose,
  review,
  actions,
  extraActions,
  onIndexChange,
}: {
  actions?: (assetId: number) => React.ReactNode;
  extraActions?: (assetId: number) => React.ReactNode;
  /** Fired when browsing reaches another image (used to grow loaded windows). */
  onIndexChange?: (index: number, image: GroupImage) => void;
  review?: {
    checked: (assetId: number) => boolean;
    toggle: (assetId: number) => void;
    label: string;
  };
  items: GroupImage[];
  start: number;
  onClose: () => void;
}) {
  const [index, setIndex] = useState(() => clampIndex(start, items.length));
  const safeIndex = clampIndex(index, items.length);
  const assets = useMemo(() => items.map(toAssetDto), [items]);
  const asset = assets[safeIndex];

  // Restore keyboard focus to the opener after closing (Esc/close button),
  // without scrolling the preserved background scroll position.
  const openerRef = useRef<HTMLElement | null>(null);
  useEffect(() => {
    const active =
      typeof document !== "undefined" ? document.activeElement : null;
    openerRef.current =
      active instanceof HTMLElement && active !== document.body
        ? active
        : null;
    return () => {
      const opener = openerRef.current;
      if (!opener) return;
      if (typeof requestAnimationFrame === "function") {
        requestAnimationFrame(() => {
          if (opener.isConnected) opener.focus({ preventScroll: true });
        });
      } else if (opener.isConnected) {
        opener.focus({ preventScroll: true });
      }
    };
    // Capture only on mount; the viewer instance is one open/close session.
  }, []);

  const currentImage = items[safeIndex];
  useEffect(() => {
    if (!onIndexChange || !currentImage) return;
    onIndexChange(safeIndex, currentImage);
  }, [onIndexChange, safeIndex, currentImage]);

  const handleSelect = useCallback(
    (id: number) => {
      setIndex((current) => {
        const bounded = clampIndex(current, items.length);
        if (items[bounded]?.id === id) return bounded;
        const next = items.findIndex((item) => item.id === id);
        return next >= 0 ? next : bounded;
      });
    },
    [items],
  );

  const handlePrev = useCallback(() => {
    setIndex((current) => Math.max(0, clampIndex(current, items.length) - 1));
  }, [items.length]);

  const handleNext = useCallback(() => {
    setIndex((current) =>
      Math.min(items.length - 1, clampIndex(current, items.length) + 1),
    );
  }, [items.length]);

  const handleReveal = useCallback(async () => {
    const image = items[safeIndex];
    if (!image || image.id <= 0) return;
    await revealAsset(image.id, image.hash);
  }, [items, safeIndex]);

  if (!asset) return null;

  return (
    <Lightbox
      asset={asset}
      items={assets}
      readOnly
      onCheck={review ? () => review.toggle(asset.id) : undefined}
      reviewActions={actions ? actions(asset.id) : review && (
        <>
          <span className="max-w-[40vw] truncate">{review.label}</span>
          <button type="button" aria-pressed={review.checked(asset.id)}
            className="rounded border border-white/60 px-3 py-1 aria-pressed:bg-emerald-800"
            onClick={() => review.toggle(asset.id)}>
            {review.checked(asset.id) ? "✓ 已勾选" : "勾选此图"} · 空格
          </button>
          <button type="button" onClick={onClose}>返回核对</button>
          {extraActions?.(asset.id)}
        </>
      )}
      onClose={onClose}
      onRate={noop}
      onToggleFavorite={noop}
      onTagsChanged={noop}
      onPrev={safeIndex > 0 ? handlePrev : undefined}
      onNext={safeIndex < items.length - 1 ? handleNext : undefined}
      onSelect={handleSelect}
      onReveal={handleReveal}
    />
  );
}
