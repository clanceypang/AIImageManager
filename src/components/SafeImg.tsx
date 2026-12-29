import { useEffect, useState, type ImgHTMLAttributes, type Ref } from "react";

const PLACEHOLDER =
  "data:image/svg+xml;utf8," +
  encodeURIComponent(
    '<svg xmlns="http://www.w3.org/2000/svg" width="48" height="48" viewBox="0 0 24 24" fill="none" stroke="#8a8f98" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><rect x="3.5" y="4" width="17" height="16" rx="2"/><circle cx="8.5" cy="9" r="1.4"/><path d="m5 18 5-5 3 3 2.5-2.5L19 17"/></svg>',
  );

/**
 * <img> that swaps to an inline SVG placeholder when the thumbnail URL is
 * missing or fails to load (e.g. `thumb://` cache miss / deleted file).
 * Tracks the failed src so a later src change retries normally, and retries a
 * transient failure a couple of times with a cache-busting query (the thumb
 * protocol ignores the query) so a card recovers after rescan / cache clear
 * without remounting.
 */
const MAX_RETRIES = 2;

export default function SafeImg({
  src,
  className,
  onError,
  imgRef,
  ...rest
}: ImgHTMLAttributes<HTMLImageElement> & { imgRef?: Ref<HTMLImageElement> }) {
  const [failedSrc, setFailedSrc] = useState<string | null>(null);
  const [attempt, setAttempt] = useState(0);
  const [timer, setTimer] = useState<number | null>(null);

  useEffect(() => {
    setFailedSrc(null);
    setAttempt(0);
    setTimer((t) => {
      if (t) window.clearTimeout(t);
      return null;
    });
  }, [src]);

  useEffect(
    () => () => {
      if (timer) window.clearTimeout(timer);
    },
    [timer],
  );

  const failed = !src || failedSrc === src;
  const effectiveSrc =
    src && !failed && attempt > 0
      ? `${src}${src.includes("?") ? "&" : "?"}retry=${attempt}`
      : src;
  return (
    <img
      ref={imgRef}
      {...rest}
      src={failed ? PLACEHOLDER : effectiveSrc}
      className={failed ? [className, "img-fallback"].filter(Boolean).join(" ") : className}
      onError={(e) => {
        if (src && attempt < MAX_RETRIES) {
          const next = attempt + 1;
          const t = window.setTimeout(() => {
            setAttempt(next);
            setTimer(null);
          }, 600 * next);
          setTimer(t);
          return;
        }
        setFailedSrc(src ?? null);
        onError?.(e);
      }}
    />
  );
}
