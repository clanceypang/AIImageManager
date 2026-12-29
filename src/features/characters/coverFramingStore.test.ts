import { beforeEach, describe, expect, it, vi } from "vitest";

const ipcMocks = vi.hoisted(() => ({
  setupState: vi.fn(),
  getSetting: vi.fn(),
  setSetting: vi.fn(),
}));

vi.mock("@/lib/ipc", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/lib/ipc")>();
  return {
    ...actual,
    setupState: ipcMocks.setupState,
    getSetting: ipcMocks.getSetting,
    setSetting: ipcMocks.setSetting,
  };
});

import { useCoverFramingStore } from "./coverFramingStore";
import { useCoverHeadStore } from "./coverHeadStore";
import { resolveFraming, type StoredFraming } from "./coverFraming";
import { onLibrarySwitched } from "@/lib/libraryLifecycle";

const KEY = "characters.cover_framing.v1:root-7";

function fill(over: Partial<StoredFraming> = {}): StoredFraming {
  return { mode: "fill", x: 0.4, y: 0.3, zoom: 1.2, coverHash: "h1", ...over };
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

describe("coverFramingStore persistence and isolation", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    useCoverFramingStore.getState().reset();
    ipcMocks.setupState.mockResolvedValue({
      has_root: true,
      library_root: "E:/lib",
      active_root_id: 7,
    });
    ipcMocks.getSetting.mockResolvedValue(null);
    ipcMocks.setSetting.mockResolvedValue(undefined);
  });

  it("loads manual framing for the active root and persists saves under the root key", async () => {
    ipcMocks.getSetting.mockResolvedValue(
      JSON.stringify({ Alice: fill({ coverHash: "h-alice" }) }),
    );
    await useCoverFramingStore.getState().ensureLoaded();
    expect(ipcMocks.getSetting).toHaveBeenCalledWith(KEY);
    expect(useCoverFramingStore.getState().rootKey).toBe("root-7");
    expect(useCoverFramingStore.getState().entries.Alice).toEqual(
      fill({ coverHash: "h-alice" }),
    );
    expect(resolveFraming(useCoverFramingStore.getState().entries.Alice, "h-alice")).toEqual({
      mode: "fill",
      x: 0.4,
      y: 0.3,
      zoom: 1.2,
    });

    await useCoverFramingStore.getState().save("Bob", fill({ coverHash: "h-bob", x: 0.7 }));
    expect(ipcMocks.setSetting).toHaveBeenCalledTimes(1);
    const [key, value] = ipcMocks.setSetting.mock.calls[0];
    expect(key).toBe(KEY);
    expect(JSON.parse(value)).toEqual({
      Alice: fill({ coverHash: "h-alice" }),
      Bob: fill({ coverHash: "h-bob", x: 0.7 }),
    });
  });

  it("falls back to safe contain defaults on corrupt settings or read errors", async () => {
    ipcMocks.getSetting.mockResolvedValue("{broken");
    await useCoverFramingStore.getState().ensureLoaded();
    expect(useCoverFramingStore.getState().entries).toEqual({});
    expect(useCoverFramingStore.getState().loaded).toBe(true);
    expect(resolveFraming(undefined, "h1").mode).toBe("contain");

    useCoverFramingStore.getState().reset();
    ipcMocks.getSetting.mockRejectedValue(new Error("db offline"));
    await useCoverFramingStore.getState().ensureLoaded();
    expect(useCoverFramingStore.getState().entries).toEqual({});
    expect(useCoverFramingStore.getState().error).toContain("db offline");
    expect(useCoverFramingStore.getState().rootKey).toBe("root-7");
    // Still loads other valid entries? no, read failed => safe default only.
    expect(resolveFraming(useCoverFramingStore.getState().entries.Alice, "h")).toEqual({
      mode: "contain",
      x: 0.5,
      y: 0.35,
      zoom: 1,
    });
  });

  it("falls back when setup_state is unavailable (no IPC) and does not throw", async () => {
    ipcMocks.setupState.mockRejectedValue(new Error("no tauri"));
    await useCoverFramingStore.getState().ensureLoaded();
    expect(useCoverFramingStore.getState().rootKey).toBe("unavailable");
    expect(useCoverFramingStore.getState().entries).toEqual({});
    expect(useCoverFramingStore.getState().loaded).toBe(true);
    await expect(
      useCoverFramingStore.getState().save("Alice", fill()),
    ).rejects.toThrow("构图设置暂不可用");
    expect(useCoverFramingStore.getState().entries).toEqual({});
  });

  it("clears and rolls back when persistence fails", async () => {
    ipcMocks.getSetting.mockResolvedValue(JSON.stringify({ Alice: fill() }));
    await useCoverFramingStore.getState().ensureLoaded();
    ipcMocks.setSetting.mockRejectedValueOnce(new Error("disk full"));
    await expect(
      useCoverFramingStore.getState().save("Alice", fill({ x: 0.9 })),
    ).rejects.toThrow("disk full");
    expect(useCoverFramingStore.getState().entries.Alice.x).toBe(0.4);
    expect(useCoverFramingStore.getState().error).toContain("disk full");

    ipcMocks.setSetting.mockResolvedValue(undefined);
    await useCoverFramingStore.getState().clear("Alice");
    expect(useCoverFramingStore.getState().entries).toEqual({});
    expect(JSON.parse(ipcMocks.setSetting.mock.calls.at(-1)?.[1] ?? "{}")).toEqual({});
  });

  it("moves framing with rename, drops on merge/delete, and resets on library switch", async () => {
    ipcMocks.getSetting.mockResolvedValue(
      JSON.stringify({ Alice: fill({ coverHash: "h1" }), Bob: fill({ coverHash: "h2" }) }),
    );
    await useCoverFramingStore.getState().ensureLoaded();
    await useCoverFramingStore.getState().move("Alice", "Alicia");
    expect(useCoverFramingStore.getState().entries.Alice).toBeUndefined();
    expect(useCoverFramingStore.getState().entries.Alicia.coverHash).toBe("h1");
    expect(JSON.parse(ipcMocks.setSetting.mock.calls.at(-1)?.[1] ?? "{}")).toMatchObject({
      Alicia: { coverHash: "h1" },
      Bob: { coverHash: "h2" },
    });

    await useCoverFramingStore.getState().drop("Bob");
    expect(useCoverFramingStore.getState().entries.Bob).toBeUndefined();
    expect(useCoverFramingStore.getState().entries.Alicia).toBeDefined();

    useCoverHeadStore.setState({
      results: { stale: { status: "ready", result: null } },
    });
    const genBefore = useCoverHeadStore.getState().generation;
    onLibrarySwitched();
    expect(useCoverFramingStore.getState().entries).toEqual({});
    expect(useCoverFramingStore.getState().loaded).toBe(false);
    expect(useCoverFramingStore.getState().rootKey).toBeNull();
    // Automatic head framing geometry is library-scoped too.
    expect(useCoverHeadStore.getState().results).toEqual({});
    expect(useCoverHeadStore.getState().generation).toBe(genBefore + 1);
  });

  it("isolates libraries by active_root_id and ignores stale in-flight loads", async () => {
    ipcMocks.getSetting.mockResolvedValue(JSON.stringify({ Alice: fill() }));
    await useCoverFramingStore.getState().ensureLoaded();
    expect(useCoverFramingStore.getState().entries.Alice).toBeDefined();

    // Switch to library 8 with different persisted data.
    onLibrarySwitched();
    ipcMocks.setupState.mockResolvedValue({
      has_root: true,
      library_root: "E:/lib2",
      active_root_id: 8,
    });
    ipcMocks.getSetting.mockImplementation(async (key: string) => {
      if (key === "characters.cover_framing.v1:root-8") {
        return JSON.stringify({ Alice: fill({ coverHash: "h1", x: 0.1 }) });
      }
      return null;
    });
    await useCoverFramingStore.getState().ensureLoaded();
    expect(useCoverFramingStore.getState().rootKey).toBe("root-8");
    expect(useCoverFramingStore.getState().entries.Alice.x).toBe(0.1);

    await useCoverFramingStore.getState().save("Alice", fill({ x: 0.2 }));
    expect(ipcMocks.setSetting.mock.calls.at(-1)?.[0]).toBe(
      "characters.cover_framing.v1:root-8",
    );

    // Start loading library 9, reset (switch) before it resolves; stale data must not apply.
    onLibrarySwitched();
    const slow = deferred<string | null>();
    ipcMocks.setupState.mockResolvedValue({
      has_root: true,
      library_root: "E:/lib9",
      active_root_id: 9,
    });
    ipcMocks.getSetting.mockReturnValue(slow.promise);
    const pending = useCoverFramingStore.getState().ensureLoaded();
    useCoverFramingStore.getState().reset();
    ipcMocks.setupState.mockResolvedValue({
      has_root: true,
      library_root: "E:/lib10",
      active_root_id: 10,
    });
    ipcMocks.getSetting.mockResolvedValue(JSON.stringify({ Carol: fill({ x: 0.8 }) }));
    const fresh = useCoverFramingStore.getState().ensureLoaded();
    slow.resolve(JSON.stringify({ Stale: fill() }));
    await Promise.all([pending, fresh]);
    expect(useCoverFramingStore.getState().rootKey).toBe("root-10");
    expect(useCoverFramingStore.getState().entries).toEqual({
      Carol: fill({ x: 0.8 }),
    });
  });

  it("keeps in-memory framing when no active root exists, without writing settings", async () => {
    ipcMocks.setupState.mockResolvedValue({
      has_root: false,
      library_root: null,
      active_root_id: null,
    });
    await useCoverFramingStore.getState().ensureLoaded();
    expect(useCoverFramingStore.getState().rootKey).toBe("none");
    expect(ipcMocks.getSetting).toHaveBeenCalledWith("characters.cover_framing.v1:none");
    await useCoverFramingStore.getState().save("Alice", fill());
    expect(useCoverFramingStore.getState().entries.Alice).toBeDefined();
    expect(ipcMocks.setSetting).not.toHaveBeenCalled();
  });
});
