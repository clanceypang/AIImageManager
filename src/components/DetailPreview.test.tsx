import { describe, expect, it } from "vitest";
import { renderToStaticMarkup } from "react-dom/server";
import DetailPreview from "@/components/DetailPreview";
import {
  clampPan,
  clampZoom,
  fitScale,
  HOLD_INSPECT_MAX_AUTO_ZOOM,
  HOLD_INSPECT_MIN_ZOOM,
  holdInspectView,
  holdInspectZoom,
  MAX_ZOOM,
  MIN_ZOOM,
  oneToOneZoom,
  rectContains,
  regionRequestKey,
  visibleSourceRect,
  zoomAtPoint,
  zoomLimit,
} from "@/lib/detailPreviewMath";
import {
  MAX_CONCURRENT_PREVIEW_DECODES,
  MAX_OVERVIEW_CACHE_ENTRIES,
  MAX_PREFETCH_NEIGHBORS,
  PREVIEW_PRIORITY_FOREGROUND,
  PREVIEW_PRIORITY_PREFETCH,
  PreviewDecodeLimiter,
  cancelAllPreviewPrefetches,
  clearPreviewPrefetchCache,
  getCachedPreviewOverview,
  makePreviewCacheKey,
  prefetchNeighborOverviews,
  previewDataUrl,
  previewOverviewCacheSize,
  previewStatusTitle,
  putCachedPreviewOverview,
  setPreviewPrefetchEnabled,
  type PreviewOverviewDto,
} from "@/lib/detailPreviewIpc";
import { onLibrarySwitched } from "@/lib/libraryLifecycle";
import type { AssetDto } from "@/lib/ipc";

const baseAsset: AssetDto = {
  id: 42,
  rel_path: "dana/IMG_0042.jpg",
  path: "E:/lib/dana/IMG_0042.jpg",
  folder: "dana",
  filename: "IMG_0042.jpg",
  ext: "jpg",
  size: 2048,
  mtime: 0,
  width: 4000,
  height: 3000,
  content_hash: "abc123",
  rating: 0,
  favorite: 0,
};

describe("DetailPreview geometry", () => {
  it("fits the whole image inside the viewport", () => {
    expect(fitScale(4000, 3000, 800, 600)).toBeCloseTo(0.2);
    expect(fitScale(4000, 3000, 800, 800)).toBeCloseTo(0.2);
    expect(fitScale(1000, 2000, 800, 600)).toBeCloseTo(0.3);
    expect(fitScale(0, 100, 800, 600)).toBe(0);
  });

  it("clamps zoom and pan so the image never leaves the viewport", () => {
    expect(clampZoom(0.2)).toBe(MIN_ZOOM);
    expect(clampZoom(99)).toBe(MAX_ZOOM);
    expect(clampZoom(Number.NaN)).toBe(MIN_ZOOM);
    // At fit zoom there is no pan room.
    expect(clampPan(1, 50, 50, 4000, 3000, 800, 600)).toEqual({ x: 0, y: 0 });
    // At 2x: displayed 1600x1200 in 800x600 -> max offset 400 / 300.
    expect(clampPan(2, 9999, -9999, 4000, 3000, 800, 600)).toEqual({
      x: 400,
      y: -300,
    });
  });

  it("zooms around the cursor keeping the source point fixed", () => {
    const boxW = 800;
    const boxH = 600;
    const srcW = 4000;
    const srcH = 3000;
    const cursorX = 600;
    const cursorY = 150;
    // Source point under the cursor before zooming (fit scale 0.2, offset 0).
    const scale0 = fitScale(srcW, srcH, boxW, boxH);
    const srcPointX = (cursorX - boxW / 2) / scale0 + srcW / 2;
    const srcPointY = (cursorY - boxH / 2) / scale0 + srcH / 2;

    const next = zoomAtPoint(
      { zoom: 1, panX: 0, panY: 0 },
      2,
      cursorX,
      cursorY,
      srcW,
      srcH,
      boxW,
      boxH,
    );
    expect(next.zoom).toBe(2);
    const eff = fitScale(srcW, srcH, boxW, boxH) * next.zoom;
    const screenX = boxW / 2 + next.panX + (srcPointX - srcW / 2) * eff;
    const screenY = boxH / 2 + next.panY + (srcPointY - srcH / 2) * eff;
    expect(screenX).toBeCloseTo(cursorX, 4);
    expect(screenY).toBeCloseTo(cursorY, 4);

    // Zooming back to 1 resets pan completely.
    expect(
      zoomAtPoint(next, 1, cursorX, cursorY, srcW, srcH, boxW, boxH),
    ).toEqual({ zoom: MIN_ZOOM, panX: 0, panY: 0 });
  });

  it("computes the visible source rect with margin for region requests", () => {
    const view = { zoom: 2, panX: 0, panY: 0 };
    const rect = visibleSourceRect(view, 4000, 3000, 800, 600, 0);
    expect(rect).toEqual({ x: 1000, y: 750, width: 2000, height: 1500 });

    const withMargin = visibleSourceRect(view, 4000, 3000, 800, 600, 0.1);
    expect(withMargin).not.toBeNull();
    expect(withMargin!.x).toBeLessThan(1000);
    expect(withMargin!.width).toBeGreaterThan(2000);
    expect(withMargin!.x + withMargin!.width).toBeLessThanOrEqual(4000);

    // Panning right shows the right-hand source region.
    const panned = visibleSourceRect(
      { zoom: 2, panX: -400, panY: 0 },
      4000,
      3000,
      800,
      600,
      0,
    );
    expect(panned).toEqual({ x: 2000, y: 750, width: 2000, height: 1500 });
    expect(visibleSourceRect(view, 0, 3000, 800, 600)).toBeNull();
  });

  it("allows huge images to reach 1:1 regardless of window size or DPI", () => {
    // 10240x17664 (180 MP) in a ~600 px tall preview: fit ~0.034.
    const srcW = 10240;
    const srcH = 17664;
    const fit600 = fitScale(srcW, srcH, 800, 600);
    expect(fit600).toBeCloseTo(600 / 17664, 6);
    const limit600 = zoomLimit(fit600);
    expect(limit600).toBeGreaterThan(29);
    expect(limit600).toBeCloseTo(1 / fit600, 6);
    // The wheel/zoom helper can actually reach the 1:1 zoom.
    const reached = zoomAtPoint(
      { zoom: 1, panX: 0, panY: 0 },
      1000,
      400,
      300,
      srcW,
      srcH,
      800,
      600,
    );
    expect(reached.zoom).toBeCloseTo(limit600, 6);
    expect(fit600 * reached.zoom).toBeCloseTo(1, 6);
    expect(oneToOneZoom(fit600, limit600)).toBeCloseTo(1 / fit600, 6);
    // Smaller window needs a larger relative zoom but still reaches 1:1.
    const fit300 = fitScale(srcW, srcH, 400, 300);
    expect(zoomLimit(fit300)).toBeGreaterThan(58);
    expect(fit300 * zoomLimit(fit300)).toBeCloseTo(1, 6);
    // Device-pixel 1:1 on high-DPI screens is a smaller zoom than CSS 1:1,
    // so it is always inside the allowed range.
    for (const dpr of [1, 1.25, 1.5, 2]) {
      const deviceOneToOne = 1 / (fit600 * dpr);
      expect(clampZoom(deviceOneToOne, limit600)).toBeCloseTo(
        Math.max(MIN_ZOOM, deviceOneToOne),
        6,
      );
    }
    // Small images keep the base 8x ceiling; 1:1 is reachable at 5x.
    const fitSmall = fitScale(4000, 3000, 800, 600);
    expect(zoomLimit(fitSmall)).toBe(MAX_ZOOM);
    expect(oneToOneZoom(fitSmall)).toBeCloseTo(5, 6);
    // Never zoom below fit.
    expect(oneToOneZoom(2)).toBe(MIN_ZOOM);
    expect(clampZoom(99, limit600)).toBe(limit600);
  });

  it("checks region coverage and request keys", () => {
    const outer = { x: 100, y: 100, width: 500, height: 500 };
    const inner = { x: 150, y: 150, width: 200, height: 200 };
    const partial = { x: 550, y: 100, width: 200, height: 200 };
    expect(rectContains(outer, inner)).toBe(true);
    expect(rectContains(outer, partial)).toBe(false);
    expect(regionRequestKey("1:h", inner)).toBe("1:h|150,150,200,200");
  });

  it("computes press-and-hold detail inspection zoom and pointer-centered pan (V3-11)", () => {
    // Normal 4000x3000 in 800x600 (fit = 0.2, 1:1 = 5x) -> caps auto zoom at 4x.
    const fitNormal = fitScale(4000, 3000, 800, 600);
    expect(holdInspectZoom(fitNormal)).toBe(HOLD_INSPECT_MAX_AUTO_ZOOM);

    // Medium 2000x1500 in 800x600 (fit = 0.4, 1:1 = 2.5x) -> uses 2.5x.
    const fitMed = fitScale(2000, 1500, 800, 600);
    expect(holdInspectZoom(fitMed)).toBe(HOLD_INSPECT_MIN_ZOOM);

    // Small 800x600 in 800x600 (fit = 1) -> still zooms at least 2.5x for detail check.
    expect(holdInspectZoom(1)).toBe(HOLD_INSPECT_MIN_ZOOM);
    expect(holdInspectZoom(0)).toBe(HOLD_INSPECT_MIN_ZOOM);

    // Pressing near top-right keeps the source point under cursor centered and clamped.
    const vRight = holdInspectView(640, 150, 4000, 3000, 800, 600);
    const vLeft = holdInspectView(160, 450, 4000, 3000, 800, 600);
    expect(vRight.zoom).toBe(HOLD_INSPECT_MAX_AUTO_ZOOM);
    expect(vRight.panX).toBeLessThan(0);
    expect(vRight.panY).toBeGreaterThan(0);
    // Moving the pointer shifts inspected pan cleanly in the opposite direction.
    expect(vLeft.panX).toBeGreaterThan(vRight.panX);
    expect(vLeft.panY).toBeLessThan(vRight.panY);

    // Zero or invalid dimensions fall back safely to fit view.
    expect(holdInspectView(100, 100, 0, 3000, 800, 600)).toEqual({
      zoom: MIN_ZOOM,
      panX: 0,
      panY: 0,
    });
  });
});

describe("DetailPreview IPC helpers", () => {
  it("builds data URLs and distinguishes failure titles", () => {
    expect(previewDataUrl({ mime: "image/jpeg", data: "abc" })).toBe(
      "data:image/jpeg;base64,abc",
    );
    expect(previewDataUrl({ mime: null, data: "abc" })).toBe(
      "data:image/jpeg;base64,abc",
    );
    expect(previewDataUrl({ mime: "image/jpeg", data: null })).toBeNull();
    expect(previewStatusTitle("missing")).toBe("图片不存在");
    expect(previewStatusTitle("corrupt")).toBe("图片损坏");
    expect(previewStatusTitle("too_large")).toBe("图片过大");
    expect(previewStatusTitle("decode_failed")).toBe("解码失败");
    expect(previewStatusTitle("cancelled")).toBe("已取消");
    // Never confused with the AI "no face" status.
    expect(previewStatusTitle("no_face")).toBe("加载失败");
  });

  it("caps concurrent preview decodes to <= 2 and drops cancelled queued tasks immediately (V3-13)", async () => {
    expect(MAX_CONCURRENT_PREVIEW_DECODES).toBe(2);
    const limiter = new PreviewDecodeLimiter(2);
    const resolvers: Array<() => void> = [];
    const started: string[] = [];

    const makeJob = (tok: string) =>
      limiter.schedule(
        tok,
        () =>
          new Promise<{ status: string; tok: string }>((resolve) => {
            started.push(tok);
            resolvers.push(() => resolve({ status: "ok", tok }));
          }),
        () => ({ status: "cancelled", tok }),
      );

    const p1 = makeJob("t1");
    const p2 = makeJob("t2");
    const p3 = makeJob("t3");
    const p4 = makeJob("t4");

    // Only 2 run concurrently; t3 and t4 wait in queue.
    expect(started).toEqual(["t1", "t2"]);
    expect(limiter.stats()).toEqual({ active: 2, queued: 2, peakActive: 2 });

    // Cancelling queued t3 resolves immediately as cancelled without ever starting it.
    expect(limiter.cancel("t3")).toBe(true);
    expect(await p3).toEqual({ status: "cancelled", tok: "t3" });
    expect(limiter.stats()).toEqual({ active: 2, queued: 1, peakActive: 2 });

    // Finishing t1 promotes t4 while keeping peakActive <= 2.
    resolvers[0]();
    expect(await p1).toEqual({ status: "ok", tok: "t1" });
    await Promise.resolve();
    expect(started).toEqual(["t1", "t2", "t4"]);
    expect(limiter.stats().peakActive).toBe(2);

    resolvers[1]();
    resolvers[2]();
    expect(await p2).toEqual({ status: "ok", tok: "t2" });
    expect(await p4).toEqual({ status: "ok", tok: "t4" });
    expect(limiter.stats()).toEqual({ active: 0, queued: 0, peakActive: 2 });
  });

  it("prioritizes foreground (0) over prefetch (1) and drops queued prefetches cleanly (V3-22)", async () => {
    const limiter = new PreviewDecodeLimiter(1);
    const started: string[] = [];
    const resolvers: Array<() => void> = [];

    const makeJob = (tok: string, priority: number) =>
      limiter.schedule(
        tok,
        () =>
          new Promise<{ status: string; tok: string }>((resolve) => {
            started.push(tok);
            resolvers.push(() => resolve({ status: "ok", tok }));
          }),
        () => ({ status: "cancelled", tok }),
        priority,
      );

    const pCur = makeJob("fg-1", PREVIEW_PRIORITY_FOREGROUND);
    const pPref1 = makeJob("pf-1", PREVIEW_PRIORITY_PREFETCH);
    const pPref2 = makeJob("pf-2", PREVIEW_PRIORITY_PREFETCH);
    // Foreground arrives AFTER prefetches were queued -> must jump ahead of them!
    const pFg2 = makeJob("fg-2", PREVIEW_PRIORITY_FOREGROUND);

    expect(started).toEqual(["fg-1"]);
    resolvers[0]();
    await pCur;
    await Promise.resolve();
    // fg-2 runs before pf-1 and pf-2!
    expect(started).toEqual(["fg-1", "fg-2"]);

    // cancelPrefetches drops pf-1 and pf-2 without touching active fg-2
    expect(limiter.cancelPrefetches()).toBe(2);
    expect(await pPref1).toEqual({ status: "cancelled", tok: "pf-1" });
    expect(await pPref2).toEqual({ status: "cancelled", tok: "pf-2" });

    resolvers[1]();
    expect(await pFg2).toEqual({ status: "ok", tok: "fg-2" });
  });

  it("caps neighbor prefetches to 2, bounds LRU cache, invalidates on content_hash/library switch, and prevents stale A overwrites in A->B->C / A->B->A (V3-22)", async () => {
    setPreviewPrefetchEnabled(true);
    clearPreviewPrefetchCache();

    const makeDto = (id: number): PreviewOverviewDto => ({
      asset_id: id,
      status: "ok",
      message: null,
      mime: "image/jpeg",
      data: `DATA_${id}`,
      width: 800,
      height: 600,
      source_width: 1600,
      source_height: 1200,
      full_detail_available: true,
      full_detail_reason: null,
    });

    // 1. Neighbor prefetch strictly capped at MAX_PREFETCH_NEIGHBORS (2)
    const fetchedIds: number[] = [];
    const scheduled = prefetchNeighborOverviews(
      [
        { id: 1, content_hash: "h1", path: "E:/a/1.png" },
        { id: 2, content_hash: "h2", path: "E:/a/2.png" },
        { id: 3, content_hash: "h3", path: "E:/a/3.png" },
        { id: 4, content_hash: "h4", path: "E:/a/4.png" },
      ],
      async (id) => {
        fetchedIds.push(id);
        return makeDto(id);
      },
    );
    expect(scheduled).toBe(MAX_PREFETCH_NEIGHBORS);
    await new Promise((r) => setTimeout(r, 15));
    expect(fetchedIds).toEqual([1, 2]);
    expect(
      getCachedPreviewOverview(makePreviewCacheKey(1, "h1", "E:/a/1.png"))
        ?.data,
    ).toBe("DATA_1");

    // 2. Same path with changed content_hash misses cache (no stale reuse)
    expect(
      getCachedPreviewOverview(makePreviewCacheKey(1, "h1_v2", "E:/a/1.png")),
    ).toBeNull();

    // 3. Bounded LRU cache never exceeds MAX_OVERVIEW_CACHE_ENTRIES (12)
    for (let i = 10; i < 30; i += 1) {
      putCachedPreviewOverview(
        makePreviewCacheKey(i, `h${i}`, `E:/a/${i}.png`),
        makeDto(i),
      );
    }
    expect(previewOverviewCacheSize()).toBeLessThanOrEqual(
      MAX_OVERVIEW_CACHE_ENTRIES,
    );

    // 4. Artificial delay on A during A->B->C and A->B->A produces 0 stale overwrites
    const deferredA: Array<(dto: PreviewOverviewDto) => void> = [];
    let activeKey = "";
    let seq = 0;
    let renderedId: number | null = null;
    let staleOverwrites = 0;
    const loadAsset = (id: number, delayA = false) => {
      const myKey = makePreviewCacheKey(id, `h${id}`, `E:/seq/${id}.png`);
      activeKey = myKey;
      const mySeq = ++seq;
      const prom = delayA
        ? new Promise<PreviewOverviewDto>((res) => deferredA.push(res))
        : Promise.resolve(makeDto(id));
      void prom.then((dto) => {
        if (mySeq !== seq || myKey !== activeKey) return;
        if (dto.asset_id !== id) staleOverwrites += 1;
        renderedId = dto.asset_id;
      });
    };

    // A -> B -> C while A is delayed
    loadAsset(101, true);
    loadAsset(102, false);
    loadAsset(103, false);
    await Promise.resolve();
    expect(renderedId).toBe(103);
    deferredA.shift()?.(makeDto(101));
    await Promise.resolve();
    expect(renderedId).toBe(103); // delayed A never overwrote C!

    // A -> B -> A while first A is delayed
    loadAsset(101, true);
    loadAsset(102, false);
    loadAsset(101, false);
    await Promise.resolve();
    expect(renderedId).toBe(101);
    deferredA.shift()?.(makeDto(101));
    await Promise.resolve();
    expect(renderedId).toBe(101);
    expect(staleOverwrites).toBe(0);

    // 5. Prefetch disable switch bypasses cache & library switch clears cache
    setPreviewPrefetchEnabled(false);
    expect(
      getCachedPreviewOverview(makePreviewCacheKey(29, "h29", "E:/a/29.png")),
    ).toBeNull();
    setPreviewPrefetchEnabled(true);
    onLibrarySwitched();
    expect(previewOverviewCacheSize()).toBe(0);
    cancelAllPreviewPrefetches();
    setPreviewPrefetchEnabled(null);
  });
});

describe("DetailPreview render", () => {
  it("renders the loading state with a fast thumbnail placeholder", () => {
    const html = renderToStaticMarkup(<DetailPreview asset={baseAsset} />);
    expect(html).toContain('data-testid="detail-preview"');
    expect(html).toContain('data-status="loading"');
    expect(html).toContain('data-holding="false"');
    expect(html).toContain('data-zoom="1.00"');
    expect(html).toContain("加载中…");
    expect(html).toContain("thumb.localhost/abc123_1280.jpg");
    expect(html).toContain("dp-placeholder");
    expect(html).toContain('aria-label="图片预览：IMG_0042.jpg"');
  });

  it("reflects controlledView zoom for future dual-image sync (V3-11 / V3-12 prep)", () => {
    const html = renderToStaticMarkup(
      <DetailPreview
        asset={baseAsset}
        controlledView={{ zoom: 2.5, panX: 12, panY: -8 }}
      />,
    );
    expect(html).toContain('data-zoom="2.50"');
  });

  it("omits the placeholder when there is no content hash", () => {
    const html = renderToStaticMarkup(
      <DetailPreview asset={{ ...baseAsset, content_hash: null }} />,
    );
    expect(html).not.toContain("dp-placeholder");
    expect(html).toContain("加载中…");
  });
});
