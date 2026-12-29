import { beforeEach, describe, expect, it, vi } from "vitest";
import type { CoverHeadBoxResult } from "@/lib/ipc";

const ipcMocks = vi.hoisted(() => ({
  coverHeadBox: vi.fn(),
}));

vi.mock("@/lib/ipc", () => ({
  coverHeadBox: ipcMocks.coverHeadBox,
}));

import {
  AUTO_HEAD_MAX_CONCURRENT,
  autoHeadKey,
  useCoverHeadStore,
} from "./coverHeadStore";

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

function headResult(over: Partial<CoverHeadBoxResult> = {}): CoverHeadBoxResult {
  return {
    reliable: true,
    status: "ok",
    reason_code: "reliable_single",
    reason: "可靠单人框",
    face_count: 1,
    low_face_count: 1,
    best_box: [0.25, 0.14, 0.47, 0.27],
    confidence: 0.85,
    image_width: 2048,
    image_height: 3536,
    auto_portrait: {
      x: 0,
      y: 0,
      zoom: 1.32,
      head_box: [0.14, 0.06, 0.58, 0.29],
      top_margin_ratio: 0.105,
      bottom_margin_ratio: 0.474,
      left_margin_ratio: 0.187,
      right_margin_ratio: 0.234,
    },
    auto_square: {
      x: 0,
      y: 0,
      zoom: 1.05,
      head_box: [0.14, 0.06, 0.58, 0.29],
      top_margin_ratio: 0.105,
      bottom_margin_ratio: 0.474,
      left_margin_ratio: 0.149,
      right_margin_ratio: 0.387,
    },
    cached: false,
    ...over,
  };
}

async function flush() {
  await Promise.resolve();
  await Promise.resolve();
}

describe("coverHeadStore lazy auto framing queue", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    useCoverHeadStore.getState().reset();
    useCoverHeadStore.setState({ results: {} });
  });

  it("bounds concurrency to 2, dedupes pending keys and caches results", async () => {
    const pending = new Map<string, ReturnType<typeof deferred<CoverHeadBoxResult>>>();
    ipcMocks.coverHeadBox.mockImplementation((name: string, hash: string) => {
      const d = deferred<CoverHeadBoxResult>();
      pending.set(`${name}|${hash}`, d);
      return d.promise;
    });
    const store = useCoverHeadStore.getState();
    store.request("A", "h1");
    store.request("B", "h2");
    store.request("C", "h3");
    store.request("D", "h4");
    store.request("E", "h5");
    // Duplicate while queued/in-flight must not add work.
    store.request("A", "h1");
    store.request("C", "h3");
    expect(ipcMocks.coverHeadBox).toHaveBeenCalledTimes(AUTO_HEAD_MAX_CONCURRENT);
    expect(ipcMocks.coverHeadBox).toHaveBeenNthCalledWith(1, "A", "h1");
    expect(ipcMocks.coverHeadBox).toHaveBeenNthCalledWith(2, "B", "h2");

    pending.get("A|h1")!.resolve(headResult());
    await flush();
    expect(ipcMocks.coverHeadBox).toHaveBeenCalledTimes(3);
    expect(ipcMocks.coverHeadBox).toHaveBeenNthCalledWith(3, "C", "h3");
    let results = useCoverHeadStore.getState().results;
    expect(results[autoHeadKey("A", "h1")]?.status).toBe("ready");
    expect(results[autoHeadKey("A", "h1")]?.result?.auto_portrait?.zoom).toBe(1.32);

    pending.get("B|h2")!.resolve(headResult({ reliable: false, reason_code: "no_face" }));
    await flush();
    expect(ipcMocks.coverHeadBox).toHaveBeenCalledTimes(4);
    pending.get("C|h3")!.resolve(headResult());
    await flush();
    expect(ipcMocks.coverHeadBox).toHaveBeenCalledTimes(5);
    pending.get("D|h4")!.resolve(headResult());
    pending.get("E|h5")!.resolve(headResult());
    await flush();
    await flush();
    results = useCoverHeadStore.getState().results;
    expect(Object.keys(results)).toHaveLength(5);
    expect(results[autoHeadKey("B", "h2")]?.result?.reliable).toBe(false);

    // Already-cached key never triggers another IPC call.
    store.request("A", "h1");
    expect(ipcMocks.coverHeadBox).toHaveBeenCalledTimes(5);
  });

  it("keys include both character name and cover hash", async () => {
    ipcMocks.coverHeadBox.mockImplementation(async (name: string, hash: string) =>
      headResult({ reason: `${name}:${hash}` }),
    );
    const store = useCoverHeadStore.getState();
    store.request("Alice", "h1");
    store.request("Alice", "h2");
    store.request("Bob", "h1");
    await flush();
    await flush();
    expect(ipcMocks.coverHeadBox).toHaveBeenCalledTimes(3);
    const results = useCoverHeadStore.getState().results;
    expect(results[autoHeadKey("Alice", "h1")]?.result?.reason).toBe("Alice:h1");
    expect(results[autoHeadKey("Alice", "h2")]?.result?.reason).toBe("Alice:h2");
    expect(results[autoHeadKey("Bob", "h1")]?.result?.reason).toBe("Bob:h1");
  });

  it("caches IPC failures as negative entries to avoid repeated requests", async () => {
    ipcMocks.coverHeadBox.mockRejectedValue(new Error("sidecar down"));
    const store = useCoverHeadStore.getState();
    store.request("Alice", "h1");
    await flush();
    await flush();
    const entry = useCoverHeadStore.getState().results[autoHeadKey("Alice", "h1")];
    expect(entry?.status).toBe("error");
    expect(entry?.result).toBeNull();
    expect(entry?.error).toContain("sidecar down");
    store.request("Alice", "h1");
    await flush();
    expect(ipcMocks.coverHeadBox).toHaveBeenCalledTimes(1);
  });

  it("reset clears results and drops stale in-flight responses across library switch", async () => {
    const d1 = deferred<CoverHeadBoxResult>();
    const d2 = deferred<CoverHeadBoxResult>();
    const d3 = deferred<CoverHeadBoxResult>();
    const d4 = deferred<CoverHeadBoxResult>();
    ipcMocks.coverHeadBox
      .mockImplementationOnce(() => d1.promise)
      .mockImplementationOnce(() => d2.promise)
      .mockImplementationOnce(() => d3.promise)
      .mockImplementationOnce(() => d4.promise);

    const store = useCoverHeadStore.getState();
    store.request("Alice", "h1");
    expect(ipcMocks.coverHeadBox).toHaveBeenCalledTimes(1);
    const beforeGen = useCoverHeadStore.getState().generation;

    // Library switch: clear results; old in-flight still counts towards the
    // concurrency cap until it settles (no burst of new detector calls).
    useCoverHeadStore.getState().reset();
    expect(useCoverHeadStore.getState().generation).toBe(beforeGen + 1);
    expect(useCoverHeadStore.getState().results).toEqual({});
    useCoverHeadStore.getState().request("Alice", "h1");
    useCoverHeadStore.getState().request("Alice", "h2");
    useCoverHeadStore.getState().request("Alice", "h3");
    expect(ipcMocks.coverHeadBox).toHaveBeenCalledTimes(2);

    // Stale response from previous library must not be committed.
    d1.resolve(
      headResult({
        reason: "stale",
        auto_portrait: {
          ...headResult().auto_portrait!,
          x: 0.99,
        },
      }),
    );
    await flush();
    expect(useCoverHeadStore.getState().results).toEqual({});
    // Settling the stale call frees a slot for the next queued request.
    expect(ipcMocks.coverHeadBox).toHaveBeenCalledTimes(3);

    d2.resolve(headResult({ reason: "fresh" }));
    d3.resolve(headResult({ reason: "fresh3" }));
    await flush();
    const results = useCoverHeadStore.getState().results;
    expect(results[autoHeadKey("Alice", "h1")]?.result?.reason).toBe("fresh");
    expect(results[autoHeadKey("Alice", "h1")]?.result?.auto_portrait?.x).toBe(0);
    expect(results[autoHeadKey("Alice", "h2")]?.result?.reason).toBe("fresh3");
    // Last queued request now runs; reset did not exceed concurrency.
    expect(ipcMocks.coverHeadBox).toHaveBeenCalledTimes(4);
    d4.resolve(headResult());
    await flush();
    expect(useCoverHeadStore.getState().results[autoHeadKey("Alice", "h3")]?.status).toBe("ready");
  });
});
