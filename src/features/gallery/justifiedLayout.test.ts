import { describe, expect, it } from "vitest";
import {
  clampGalleryDensity,
  computeJustifiedRows,
  computeUniformGridMetrics,
  DEFAULT_GALLERY_PREFS,
  GALLERY_DENSITY_DEFAULT,
  GALLERY_DENSITY_MAX,
  GALLERY_DENSITY_MIN,
  MAX_ASPECT_RATIO,
  MIN_ASPECT_RATIO,
  readGalleryPrefs,
  safeAspectRatio,
  stepGalleryDensity,
  writeGalleryPrefs,
} from "./justifiedLayout";

describe("Gallery density & justified layout (V3-14 / V3-15)", () => {
  it("clamps and steps gallery density cleanly within 120..340px", () => {
    expect(clampGalleryDensity(80)).toBe(GALLERY_DENSITY_MIN);
    expect(clampGalleryDensity(500)).toBe(GALLERY_DENSITY_MAX);
    expect(clampGalleryDensity(184)).toBe(180);
    expect(clampGalleryDensity(Number.NaN)).toBe(GALLERY_DENSITY_DEFAULT);

    expect(stepGalleryDensity(180, -120)).toBe(200);
    expect(stepGalleryDensity(180, 120)).toBe(160);
    expect(stepGalleryDensity(120, 120)).toBe(120);
    expect(stepGalleryDensity(340, -120)).toBe(340);
  });

  it("clamps extreme aspect ratios and falls back safely on missing dimensions", () => {
    expect(safeAspectRatio(null, null)).toBe(1);
    expect(safeAspectRatio(0, 100)).toBe(1);
    expect(safeAspectRatio(1600, 900)).toBeCloseTo(16 / 9, 5);
    expect(safeAspectRatio(900, 1600)).toBeCloseTo(9 / 16, 5);
    expect(safeAspectRatio(5000, 200)).toBe(MAX_ASPECT_RATIO);
    expect(safeAspectRatio(200, 5000)).toBe(MIN_ASPECT_RATIO);
  });

  it("lays out 450 mixed landscape/portrait/square images with zero overlap, zero overflow, and faithful aspect ratios", () => {
    const dims: Array<[number | null, number | null]> = [
      [1600, 900],
      [900, 1600],
      [1200, 1200],
      [1500, 1000],
      [1000, 1500],
      [null, null],
      [4000, 400],
      [400, 4000],
    ];
    const items = Array.from({ length: 450 }, (_, i) => {
      const [w, h] = dims[i % dims.length];
      return { id: i + 1, width: w, height: h };
    });

    const containerW = 1040;
    const gap = 8;
    const res = computeJustifiedRows(items, containerW, 200, gap);
    expect(res.rows.length).toBeGreaterThan(20);
    expect(res.totalHeight).toBeGreaterThan(0);

    // Every single item appears once in strict original order.
    const seenIds: number[] = [];
    let prevBottom = -gap;
    for (const row of res.rows) {
      expect(row.top).toBeGreaterThanOrEqual(prevBottom + gap);
      let prevRight = -gap;
      for (const box of row.boxes) {
        seenIds.push(box.item.id);
        expect(box.left).toBeGreaterThanOrEqual(prevRight + gap);
        expect(box.left + box.width).toBeLessThanOrEqual(containerW);
        expect(box.height).toBe(row.height);
        // Rendered box aspect closely tracks safe original aspect (no cropping distortion).
        const renderedAspect = box.width / box.height;
        expect(Math.abs(renderedAspect - box.aspect) / box.aspect).toBeLessThan(0.08);
        prevRight = box.left + box.width;
      }
      prevBottom = row.top + row.height;
    }

    expect(seenIds.length).toBe(450);
    expect(seenIds[0]).toBe(1);
    expect(seenIds[449]).toBe(450);
    expect(res.rowIndexByAssetId.size).toBe(450);
    expect(res.rowIndexByItemIndex.length).toBe(450);
  });

  it("does not stretch an incomplete trailing row past natural target height", () => {
    const items = [
      { id: 1, width: 1600, height: 1000 },
      { id: 2, width: 1000, height: 1500 },
    ];
    const res = computeJustifiedRows(items, 1200, 180, 8);
    expect(res.rows.length).toBe(1);
    expect(res.rows[0].isLastRow).toBe(true);
    expect(res.rows[0].height).toBeLessThanOrEqual(180);
    const totalUsedW =
      res.rows[0].boxes[1].left + res.rows[0].boxes[1].width;
    expect(totalUsedW).toBeLessThan(1200);
  });

  it("computes uniform grid metrics and persists layout prefs safely", () => {
    const grid = computeUniformGridMetrics(100, 1000, 200, 8);
    expect(grid.cols).toBe(4);
    expect(grid.rowCount).toBe(25);
    expect(grid.cardSize).toBeGreaterThan(200);

    const mem = new Map<string, string>();
    const fakeStorage = {
      getItem: (k: string) => mem.get(k) ?? null,
      setItem: (k: string, v: string) => {
        mem.set(k, v);
      },
    };
    expect(readGalleryPrefs(fakeStorage)).toEqual(DEFAULT_GALLERY_PREFS);
    writeGalleryPrefs({ density: 260, layoutMode: "justified" }, fakeStorage);
    expect(readGalleryPrefs(fakeStorage)).toEqual({
      density: 260,
      layoutMode: "justified",
    });
    mem.set("aiimage.gallery.layout.v1", "{invalid");
    expect(readGalleryPrefs(fakeStorage)).toEqual(DEFAULT_GALLERY_PREFS);
  });
});
