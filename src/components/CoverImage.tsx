import { useEffect, useRef, type ImgHTMLAttributes } from "react";
import SafeImg from "./SafeImg";
import { thumbUrl } from "@/lib/ipc";
import { useCoverFramingStore } from "@/features/characters/coverFramingStore";
import { autoHeadKey, useCoverHeadStore } from "@/features/characters/coverHeadStore";
import {
  framingStyle,
  resolveFraming,
  type CoverFrameShape,
} from "@/features/characters/coverFraming";

type Props = Omit<ImgHTMLAttributes<HTMLImageElement>, "src"> & {
  hash?: string | null;
  /** Character name used to look up manual and automatic cover framing. */
  name?: string | null;
  src?: string;
  size?: 320 | 1280;
  /** Container shape for automatic head framing (4:5 wall/detail or 1:1). */
  shape?: CoverFrameShape;
};

/**
 * Character cover image rendered with the framing priority:
 * matching manual fill > automatic head framing (reliable single face box
 * with headroom, computed locally by the sidecar) > safe `contain` default.
 * Manual adjustments are bound to the cover hash and are never overwritten by
 * automatic results; automatic detection is lazy (only near/inside the
 * viewport), queued with bounded concurrency and silently degrades to contain
 * when models are missing or the image has no reliable single face.
 */
export default function CoverImage({
  hash,
  name,
  src,
  size = 320,
  shape = "portrait",
  className,
  style,
  alt = "",
  ...rest
}: Props) {
  const imgRef = useRef<HTMLImageElement | null>(null);
  const key = name && hash ? autoHeadKey(name, hash) : null;
  const autoEntry = useCoverHeadStore((s) => (key ? s.results[key] : undefined));
  const generation = useCoverHeadStore((s) => s.generation);
  const hasAutoResult = Boolean(autoEntry);

  useEffect(() => {
    void useCoverFramingStore.getState().ensureLoaded().catch(() => {});
  }, []);

  useEffect(() => {
    if (!name || !hash || hasAutoResult) return;
    const store = useCoverHeadStore.getState();
    if (store.results[autoHeadKey(name, hash)]) return;
    const el = imgRef.current;
    if (!el || typeof IntersectionObserver === "undefined") {
      store.request(name, hash);
      return;
    }
    const io = new IntersectionObserver(
      (entries) => {
        if (entries.some((e) => e.isIntersecting)) {
          io.disconnect();
          useCoverHeadStore.getState().request(name, hash);
        }
      },
      { rootMargin: "240px" },
    );
    io.observe(el);
    return () => io.disconnect();
  }, [name, hash, generation, hasAutoResult]);

  const entry = useCoverFramingStore((s) => (name ? s.entries[name] : undefined));
  const autoResult = autoEntry?.result ?? null;
  const resolved = resolveFraming(entry, hash ?? null, autoResult, shape);
  const url = src ?? (hash ? thumbUrl(hash, size) : undefined);
  return (
    <SafeImg
      {...rest}
      imgRef={imgRef}
      src={url}
      alt={alt}
      className={className}
      data-cover-mode={resolved.mode}
      data-cover-shape={shape}
      data-cover-head-reason={autoResult?.reason_code ?? ""}
      data-cover-focus-x={resolved.x.toFixed(3)}
      data-cover-focus-y={resolved.y.toFixed(3)}
      data-cover-zoom={resolved.zoom.toFixed(2)}
      style={{ ...framingStyle(resolved), ...style }}
    />
  );
}
