import { describe, expect, it } from "vitest";
import { displayName, fmtCount, fmtDims, formatSize } from "./format";

describe("fmtCount", () => {
  it("adds thousands separators", () => {
    expect(fmtCount(1284)).toBe("1,284");
    expect(fmtCount(1000000)).toBe("1,000,000");
    expect(fmtCount(0)).toBe("0");
  });

  it("guards missing / non-finite values", () => {
    expect(fmtCount(null)).toBe("0");
    expect(fmtCount(undefined)).toBe("0");
    expect(fmtCount(Number.NaN)).toBe("0");
  });
});

describe("formatSize", () => {
  it("rolls through B / KB / MB / GB", () => {
    expect(formatSize(0)).toBe("0 B");
    expect(formatSize(512)).toBe("512 B");
    expect(formatSize(1536)).toBe("1.5 KB");
    expect(formatSize(5 * 1024 * 1024)).toBe("5.0 MB");
    expect(formatSize(3.7 * 1024 * 1024 * 1024)).toBe("3.7 GB");
  });

  it("guards missing / negative values", () => {
    expect(formatSize(null)).toBe("0 B");
    expect(formatSize(-5)).toBe("0 B");
  });
});

describe("fmtDims", () => {
  it("renders valid dimensions", () => {
    expect(fmtDims(4032, 3024)).toBe("4032 × 3024");
  });

  it("falls back to 未知 for zero / missing dimensions", () => {
    expect(fmtDims(0, 0)).toBe("未知");
    expect(fmtDims(100, 0)).toBe("未知");
    expect(fmtDims(undefined, 1080)).toBe("未知");
  });
});

describe("displayName", () => {
  it("keeps normal names and falls back for blank ones", () => {
    expect(displayName("Aleksandra Wiśniewska-Kowalczyk")).toBe(
      "Aleksandra Wiśniewska-Kowalczyk",
    );
    expect(displayName("   ")).toBe("（无名称）");
    expect(displayName("")).toBe("（无名称）");
    expect(displayName(null)).toBe("（无名称）");
    expect(displayName(" Jo ")).toBe("Jo");
  });
});
