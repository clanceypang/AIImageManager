import { describe, expect, it } from "vitest";
import {
  CLUSTER_GROUP_PAGE_SIZE,
  REVIEW_PAGE_SIZE,
  UNKNOWN_GROUP_PAGE_SIZE,
  incrementalWindowInfo,
  initialLoadedCount,
  loadedForIndex,
  nextLoadedCount,
  resolveLoadedCount,
} from "./incrementalList";

describe("incremental review window (100 per page, ≤100 same page)", () => {
  it("shows everything at 12/13/99/100 and only the first 100 at 101/201", () => {
    expect(REVIEW_PAGE_SIZE).toBe(100);
    expect(initialLoadedCount(0)).toBe(0);
    expect(initialLoadedCount(12)).toBe(12);
    expect(initialLoadedCount(13)).toBe(13);
    expect(initialLoadedCount(99)).toBe(99);
    expect(initialLoadedCount(100)).toBe(100);
    expect(initialLoadedCount(101)).toBe(100);
    expect(initialLoadedCount(201)).toBe(100);
  });

  it("auto-loads in 100-item steps and stops at the end (101→+1, 201→+100+1)", () => {
    expect(nextLoadedCount(100, 101)).toBe(101);
    expect(nextLoadedCount(100, 201)).toBe(200);
    expect(nextLoadedCount(200, 201)).toBe(201);
    expect(nextLoadedCount(201, 201)).toBe(201);
    expect(resolveLoadedCount(101, 0)).toBe(100);
    expect(resolveLoadedCount(99, 0)).toBe(99);
    expect(resolveLoadedCount(201, 200)).toBe(200);
    // Grown list keeps the current page count, new tail is not silently loaded.
    expect(resolveLoadedCount(224, 200)).toBe(200);
    // Shrunk list clamps without exceeding the total.
    expect(resolveLoadedCount(150, 200)).toBe(150);
  });

  it("expands in whole pages when cross-boundary browsing reaches an index", () => {
    expect(loadedForIndex(0, 100, 201)).toBe(100);
    expect(loadedForIndex(99, 100, 201)).toBe(100);
    expect(loadedForIndex(100, 100, 201)).toBe(200);
    expect(loadedForIndex(199, 100, 201)).toBe(200);
    expect(loadedForIndex(200, 100, 201)).toBe(201);
    expect(loadedForIndex(150, 100, 201)).toBe(200);
    expect(loadedForIndex(150, 200, 301)).toBe(200);
    expect(loadedForIndex(200, 200, 301)).toBe(300);
    expect(loadedForIndex(300, 300, 301)).toBe(301);
    expect(loadedForIndex(-1, 100, 201)).toBe(100);
  });

  it("reports loaded/hasMore/remaining consistently", () => {
    expect(incrementalWindowInfo(100, 100)).toEqual({
      loaded: 100,
      hasMore: false,
      remaining: 0,
    });
    expect(incrementalWindowInfo(201, 100)).toEqual({
      loaded: 100,
      hasMore: true,
      remaining: 101,
    });
    expect(incrementalWindowInfo(0, 0)).toEqual({
      loaded: 0,
      hasMore: false,
      remaining: 0,
    });
    expect(UNKNOWN_GROUP_PAGE_SIZE).toBeLessThan(REVIEW_PAGE_SIZE);
    expect(CLUSTER_GROUP_PAGE_SIZE).toBeLessThan(REVIEW_PAGE_SIZE);
  });
});
