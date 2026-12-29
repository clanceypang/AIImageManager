import { describe, expect, it } from "vitest";
import {
  CONTAIN_FRAMING,
  DEFAULT_FILL_ZOOM,
  DEFAULT_FOCUS_X,
  DEFAULT_FOCUS_Y,
  FRAMING_ZOOM_MAX,
  computeImageRect,
  framingSettingsKey,
  framingStatusText,
  framingStyle,
  imagePointToContainer,
  parseFramingMap,
  pickAutoFraming,
  resolveFraming,
  sanitizeAutoFraming,
  sanitizeFraming,
  serializeFramingMap,
  type AutoHeadResultSource,
  type ResolvedFraming,
  type StoredFraming,
} from "./coverFraming";

const fillEntry = (over: Partial<StoredFraming> = {}): StoredFraming => ({
  mode: "fill",
  x: 0.5,
  y: 0.35,
  zoom: 1,
  coverHash: "cover-a",
  ...over,
});

function rectFullyContainsImage(
  rect: { left: number; top: number; width: number; height: number },
  cw: number,
  ch: number,
) {
  return (
    rect.left >= -1e-6 &&
    rect.top >= -1e-6 &&
    rect.left + rect.width <= cw + 1e-6 &&
    rect.top + rect.height <= ch + 1e-6
  );
}

describe("coverFraming defaults and fallback", () => {
  it("defaults to contain (full image) with no stored frame or cover hash", () => {
    expect(resolveFraming(undefined, "h1")).toEqual(CONTAIN_FRAMING);
    expect(resolveFraming(undefined, null)).toEqual(CONTAIN_FRAMING);
    expect(resolveFraming(fillEntry(), null)).toEqual(CONTAIN_FRAMING);
    expect(resolveFraming(fillEntry(), "h1")).toEqual(CONTAIN_FRAMING);
    expect(resolveFraming(fillEntry({ coverHash: "h1" }), "h1")).toEqual({
      mode: "fill",
      x: 0.5,
      y: 0.35,
      zoom: 1,
    });
  });

  it("cover change invalidates the old manual focus and falls back to contain", () => {
    const stale = fillEntry({ coverHash: "old" });
    expect(resolveFraming(stale, "new").mode).toBe("contain");
    expect(framingStatusText(resolveFraming(stale, "new"), true)).toBe(
      "完整显示（封面已更换，已回到安全默认）",
    );
    expect(framingStatusText(resolveFraming(undefined, "new"))).toBe(
      "完整显示（安全默认，不裁头）",
    );
  });

  it("sanitizes valid values, clamps ranges, and drops corrupt entries", () => {
    expect(sanitizeFraming(fillEntry({ x: -2, y: 3, zoom: 9 }))).toEqual({
      mode: "fill",
      x: 0,
      y: 1,
      zoom: FRAMING_ZOOM_MAX,
      coverHash: "cover-a",
    });
    expect(sanitizeFraming(fillEntry({ zoom: 0.2 }))?.zoom).toBe(1);
    expect(sanitizeFraming(fillEntry({ x: Number.NaN }))).toBeNull();
    expect(sanitizeFraming({ ...fillEntry(), mode: "contain" })).toBeNull();
    expect(sanitizeFraming({ ...fillEntry(), coverHash: "" })).toBeNull();
    expect(sanitizeFraming(null)).toBeNull();
    expect(sanitizeFraming([])).toBeNull();
    expect(sanitizeFraming("fill")).toBeNull();
  });

  it("parses and serializes the per-library map, ignoring corrupt JSON/entries", () => {
    expect(parseFramingMap(null)).toEqual({});
    expect(parseFramingMap("")).toEqual({});
    expect(parseFramingMap("{not json")).toEqual({});
    expect(parseFramingMap("[]")).toEqual({});
    expect(parseFramingMap("null")).toEqual({});
    const mixed = JSON.stringify({
      Alice: fillEntry({ x: 0.2, y: 0.8, zoom: 1.25 }),
      Bad: { mode: "fill", x: "0.5", y: 0.5, zoom: 1, coverHash: "h" },
      EmptyHash: { ...fillEntry(), coverHash: "" },
      Other: fillEntry({ coverHash: "h2" }),
    });
    const parsed = parseFramingMap(mixed);
    expect(Object.keys(parsed).sort()).toEqual(["Alice", "Other"]);
    expect(parsed.Alice).toEqual({
      mode: "fill",
      x: 0.2,
      y: 0.8,
      zoom: 1.25,
      coverHash: "cover-a",
    });
    const serialized = serializeFramingMap(parsed);
    expect(serialized.indexOf("Alice")).toBeLessThan(serialized.indexOf("Other"));
    expect(parseFramingMap(serialized)).toEqual(parsed);
  });

  it("namespaces settings keys by active root id and falls back to none", () => {
    expect(framingSettingsKey(7)).toBe("characters.cover_framing.v1:root-7");
    expect(framingSettingsKey(12)).not.toBe(framingSettingsKey(7));
    expect(framingSettingsKey(null)).toBe("characters.cover_framing.v1:none");
  });
});

describe("coverFraming geometry and CSS", () => {
  const contain = CONTAIN_FRAMING;

  it("uses contain CSS by default and uniform scale CSS only for fill", () => {
    expect(framingStyle(contain)).toEqual({
      objectFit: "contain",
      objectPosition: "50% 50%",
    });
    const fill = framingStyle({ mode: "fill", x: 0.25, y: 0.75, zoom: 1.4 });
    expect(fill.objectFit).toBe("cover");
    expect(fill.objectPosition).toBe("25.00% 75.00%");
    expect(fill.transform).toBe("scale(1.4)");
    expect(fill.transformOrigin).toBe("25.00% 75.00%");
    expect(fill.transform).not.toMatch(/scale\([^)]*,/);
  });

  it("contain always shows the complete image inside the 4:5 frame (all aspect ratios)", () => {
    const cw = 320;
    const ch = 400;
    const images: [number, number][] = [
      [1600, 900], // landscape
      [900, 1600], // portrait
      [2000, 2000], // square
      [4000, 300], // extreme wide
      [300, 4000], // extreme tall
      [800, 1000], // exact 4:5
    ];
    for (const [iw, ih] of images) {
      const rect = computeImageRect(cw, ch, iw, ih, contain);
      expect(rect.width / rect.height).toBeCloseTo(iw / ih, 6);
      expect(rectFullyContainsImage(rect, cw, ch)).toBe(true);
      const visibleFraction = Math.min(rect.width, cw) * Math.min(rect.height, ch) /
        (rect.width * rect.height);
      expect(visibleFraction).toBeCloseTo(1, 6);
    }
  });

  it("contain keeps a head/head-dress box at the very top edge fully visible", () => {
    for (const [iw, ih] of [[1600, 900], [900, 1600], [4000, 300]] as const) {
      const rect = computeImageRect(280, 350, iw, ih, contain);
      // Head box touching the top edge and centered horizontally in image coords.
      const head = { x0: 0.35 * iw, y0: 0, x1: 0.65 * iw, y1: 0.28 * ih };
      const p0 = imagePointToContainer(rect, head.x0 / iw, head.y0 / ih);
      const p1 = imagePointToContainer(rect, head.x1 / iw, head.y1 / ih);
      expect(p0.x).toBeGreaterThanOrEqual(0);
      expect(p0.y).toBeGreaterThanOrEqual(0);
      expect(p1.x).toBeLessThanOrEqual(280 + 1e-6);
      expect(p1.y).toBeLessThanOrEqual(350 + 1e-6);
    }
  });

  it("fill covers the whole frame, keeps focal point proportional and stays uniform", () => {
    for (const framing of [
      { mode: "fill", x: 0.5, y: 0.35, zoom: 1 },
      { mode: "fill", x: 0.2, y: 0.8, zoom: 1.35 },
      { mode: "fill", x: 0, y: 1, zoom: FRAMING_ZOOM_MAX },
    ] as ResolvedFraming[]) {
      for (const [cw, ch] of [[320, 400], [200, 200], [112, 140], [32, 32]] as const) {
        for (const [iw, ih] of [[1600, 900], [900, 1600], [2000, 2000], [4000, 300]] as const) {
          const rect = computeImageRect(cw, ch, iw, ih, framing);
          expect(rect.left).toBeLessThanOrEqual(1e-6);
          expect(rect.top).toBeLessThanOrEqual(1e-6);
          expect(rect.left + rect.width).toBeGreaterThanOrEqual(cw - 1e-6);
          expect(rect.top + rect.height).toBeGreaterThanOrEqual(ch - 1e-6);
          expect(rect.width / rect.height).toBeCloseTo(iw / ih, 5);
          const focal = imagePointToContainer(rect, framing.x, framing.y);
          expect(focal.x).toBeCloseTo(framing.x * cw, 5);
          expect(focal.y).toBeCloseTo(framing.y * ch, 5);
        }
      }
    }
    const base = computeImageRect(320, 400, 1600, 900, {
      mode: "fill",
      x: 0.5,
      y: 0.5,
      zoom: 1,
    });
    const zoomed = computeImageRect(320, 400, 1600, 900, {
      mode: "fill",
      x: 0.5,
      y: 0.5,
      zoom: 1.5,
    });
    expect(zoomed.scale / base.scale).toBeCloseTo(1.5, 6);
    expect(zoomed.width / zoomed.height).toBeCloseTo(base.width / base.height, 6);
  });

  it("clamps fill zoom in geometry and tolerates invalid dimensions", () => {
    const over = computeImageRect(320, 400, 1600, 900, {
      mode: "fill",
      x: 0.5,
      y: 0.5,
      zoom: 99,
    });
    const max = computeImageRect(320, 400, 1600, 900, {
      mode: "fill",
      x: 0.5,
      y: 0.5,
      zoom: FRAMING_ZOOM_MAX,
    });
    expect(over).toEqual(max);
    expect(computeImageRect(0, 400, 1600, 900, contain)).toEqual({
      left: 0,
      top: 0,
      width: 0,
      height: 0,
      scale: 0,
    });
    expect(computeImageRect(320, 400, 0, 900, contain).width).toBe(0);
  });

  it("exposes default manual draft constants inside sane bounds", () => {
    expect(DEFAULT_FOCUS_X).toBe(0.5);
    expect(DEFAULT_FOCUS_Y).toBeGreaterThan(0);
    expect(DEFAULT_FOCUS_Y).toBeLessThan(0.5);
    expect(DEFAULT_FILL_ZOOM).toBeGreaterThanOrEqual(1);
    expect(DEFAULT_FILL_ZOOM).toBeLessThanOrEqual(FRAMING_ZOOM_MAX);
    expect(framingStatusText({ mode: "fill", x: 0.25, y: 0.6, zoom: 1.2 })).toBe(
      "手调填充 · 焦点 25% / 60% · 放大 1.20×",
    );
  });
});

describe("automatic head framing (supplement S1)", () => {
  const autoSource: AutoHeadResultSource = {
    reliable: true,
    auto_portrait: { x: 0.1, y: 0.2, zoom: 1.32 },
    auto_square: { x: 0.15, y: 0.25, zoom: 1.05 },
  };

  it("resolves priority matching manual fill > auto head > contain", () => {
    const manual = fillEntry({ x: 0.25, y: 0.6, zoom: 1.2, coverHash: "h1" });
    expect(resolveFraming(manual, "h1", autoSource, "portrait")).toEqual({
      mode: "fill",
      x: 0.25,
      y: 0.6,
      zoom: 1.2,
    });
    expect(resolveFraming(undefined, "h1", autoSource, "portrait")).toEqual({
      mode: "auto",
      x: 0.1,
      y: 0.2,
      zoom: 1.32,
    });
    expect(resolveFraming(undefined, "h1", autoSource, "square")).toEqual({
      mode: "auto",
      x: 0.15,
      y: 0.25,
      zoom: 1.05,
    });
    // Stale manual adjustment for an old cover never blocks auto for the new cover.
    expect(resolveFraming(fillEntry({ coverHash: "old" }), "new", autoSource).mode).toBe("auto");
    // No reliable result / no cover hash / unreachable shape => contain.
    expect(resolveFraming(undefined, "h1", { ...autoSource, reliable: false }).mode).toBe("contain");
    expect(resolveFraming(undefined, null, autoSource).mode).toBe("contain");
    expect(resolveFraming(undefined, "h1", { reliable: true, auto_portrait: null }).mode).toBe(
      "contain",
    );
    expect(resolveFraming(undefined, "h1", autoSource, "square").mode).toBe("auto");
    expect(
      resolveFraming(undefined, "h1", { reliable: true, auto_square: { x: 0.1, y: 0.2 } })
        .mode,
    ).toBe("contain");
  });

  it("sanitizes corrupt auto values to contain or clamps bounds", () => {
    expect(sanitizeAutoFraming({ x: 0.1, y: 0.2, zoom: 1.2 })).toEqual({
      mode: "auto",
      x: 0.1,
      y: 0.2,
      zoom: 1.2,
    });
    expect(sanitizeAutoFraming({ x: -1, y: 2, zoom: 99 })).toEqual({
      mode: "auto",
      x: 0,
      y: 1,
      zoom: FRAMING_ZOOM_MAX,
    });
    expect(sanitizeAutoFraming({ x: Number.NaN, y: 0.2, zoom: 1.2 })).toBeNull();
    expect(sanitizeAutoFraming({ x: 0.1, y: 0.2, zoom: Number.POSITIVE_INFINITY })).toBeNull();
    expect(sanitizeAutoFraming(null)).toBeNull();
    expect(pickAutoFraming(null, "portrait")).toBeNull();
    expect(pickAutoFraming(autoSource, "portrait")?.mode).toBe("auto");
    expect(pickAutoFraming(autoSource, "square")?.zoom).toBe(1.05);
  });

  it("uses the same cover/focal CSS mapping for auto as manual fill", () => {
    const auto = resolveFraming(undefined, "h1", autoSource, "portrait");
    expect(framingStyle(auto)).toEqual(framingStyle({ mode: "fill", x: 0.1, y: 0.2, zoom: 1.32 }));
    expect(framingStyle(auto).objectFit).toBe("cover");
    expect(framingStyle(auto).objectPosition).toBe("10.00% 20.00%");
    expect(framingStyle(auto).transform).toBe("scale(1.32)");
    expect(framingStyle(auto).transformOrigin).toBe("10.00% 20.00%");
    expect(framingStyle(auto).transform).not.toMatch(/scale\([^)]*,/);
    for (const [cw, ch] of [[320, 400], [112, 140], [200, 200], [32, 32]] as const) {
      const a = computeImageRect(cw, ch, 2048, 3536, auto);
      const f = computeImageRect(cw, ch, 2048, 3536, { mode: "fill", x: 0.1, y: 0.2, zoom: 1.32 });
      expect(a).toEqual(f);
    }
  });

  it("maps backend head-safe boxes inside 4:5 and 1:1 with top headroom", () => {
    // Values produced by the Rust geometry for 云曦_016 (2048x3536).
    const head = { x0: 0.141902, y0: 0.058003, x1: 0.581942, y1: 0.288928 };
    const portrait = computeImageRect(320, 400, 2048, 3536, {
      mode: "auto",
      x: 0,
      y: 0,
      zoom: 1.31676,
    });
    const p0 = imagePointToContainer(portrait, head.x0, head.y0);
    const p1 = imagePointToContainer(portrait, head.x1, head.y1);
    expect(p0.y / 400).toBeGreaterThanOrEqual(0.03);
    expect(p0.y / 400).toBeCloseTo(0.1055, 3);
    expect(p1.y / 400).toBeLessThanOrEqual(0.97);
    expect(p0.x).toBeGreaterThanOrEqual(0.02 * 320);
    expect(p1.x).toBeLessThanOrEqual(0.98 * 320);
    // Head center stays in the upper half (slightly above center).
    expect((p0.y + p1.y) / 2 / 400).toBeLessThanOrEqual(0.55);

    const square = computeImageRect(200, 200, 2048, 3536, {
      mode: "auto",
      x: 0,
      y: 0,
      zoom: 1.05341,
    });
    const s0 = imagePointToContainer(square, head.x0, head.y0);
    const s1 = imagePointToContainer(square, head.x1, head.y1);
    expect(s0.y / 200).toBeGreaterThanOrEqual(0.03);
    expect(s0.y / 200).toBeCloseTo(0.1055, 2);
    expect(s1.y / 200).toBeLessThanOrEqual(0.97);
    expect(s0.x).toBeGreaterThanOrEqual(0.02 * 200);
    expect(s1.x).toBeLessThanOrEqual(0.98 * 200);
  });

  it("distinguishes auto, fill and contain status text", () => {
    const auto = resolveFraming(undefined, "h1", autoSource, "portrait");
    const text = framingStatusText(auto);
    expect(text).toContain("自动头部构图（头顶留白）");
    expect(text).toContain("焦点 10% / 20%");
    expect(text).toContain("1.32×");
    expect(text).not.toContain("手调填充");
    expect(text).not.toContain("完整显示");
    expect(framingStatusText(CONTAIN_FRAMING)).toContain("完整显示（安全默认");
    expect(framingStatusText({ mode: "fill", x: 0.25, y: 0.6, zoom: 1.2 })).toContain("手调填充");
    // Auto text is shown even if a stale manual adjustment belongs to an old cover.
    expect(framingStatusText(auto, true)).toContain("自动头部构图（头顶留白）");
  });
});
