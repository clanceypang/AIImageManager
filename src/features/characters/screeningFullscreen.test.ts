import { describe, expect, it, vi } from "vitest";
import {
  createFullscreenController,
  type FullscreenDeps,
} from "./useScreeningFullscreen";

const flush = () => new Promise((r) => setTimeout(r, 0));

function makeDeps(over: Partial<FullscreenDeps> = {}): FullscreenDeps {
  return {
    isFullscreen: vi.fn(async () => false),
    setFullscreen: vi.fn(async () => {}),
    requestDomFullscreen: vi.fn(async () => {}),
    exitDomFullscreen: vi.fn(async () => {}),
    isDomFullscreen: vi.fn(() => false),
    ...over,
  };
}

describe("screening desktop fullscreen controller", () => {
  it("enters via the Tauri window API and restores on unmount (dispose)", async () => {
    const deps = makeDeps();
    const c = createFullscreenController(deps);
    c.setActive(true);
    await flush();
    expect(deps.isFullscreen).toHaveBeenCalledTimes(1);
    expect(deps.setFullscreen).toHaveBeenCalledWith(true);

    c.dispose();
    await flush();
    expect(deps.setFullscreen).toHaveBeenLastCalledWith(false);
    expect(deps.setFullscreen).toHaveBeenCalledTimes(2);
  });

  it("does nothing while inactive and ignores repeated same-state calls", async () => {
    const deps = makeDeps();
    const c = createFullscreenController(deps);
    c.setActive(false);
    await flush();
    expect(deps.isFullscreen).not.toHaveBeenCalled();

    c.setActive(true);
    c.setActive(true);
    await flush();
    expect(deps.setFullscreen).toHaveBeenCalledTimes(1);

    c.setActive(false);
    c.setActive(false);
    await flush();
    expect(deps.setFullscreen).toHaveBeenCalledTimes(2);
    c.dispose();
    await flush();
    expect(deps.setFullscreen).toHaveBeenCalledTimes(2);
  });

  it("does not exit a fullscreen state that existed before opening", async () => {
    const deps = makeDeps({ isFullscreen: vi.fn(async () => true) });
    const c = createFullscreenController(deps);
    c.setActive(true);
    await flush();
    expect(deps.setFullscreen).not.toHaveBeenCalled();
    c.dispose();
    await flush();
    expect(deps.setFullscreen).not.toHaveBeenCalled();
  });

  it("rapid open→close before the window check resolves never enters fullscreen", async () => {
    let resolveCheck: (v: boolean) => void = () => {};
    const deps = makeDeps({
      isFullscreen: vi.fn(
        () =>
          new Promise<boolean>((resolve) => {
            resolveCheck = resolve;
          }),
      ),
    });
    const c = createFullscreenController(deps);
    c.setActive(true);
    c.setActive(false);
    resolveCheck(false);
    await flush();
    expect(deps.setFullscreen).not.toHaveBeenCalled();
  });

  it("closing while setFullscreen(true) is in flight exits again once it resolves", async () => {
    let resolveEnter: () => void = () => {};
    const setFullscreen = vi.fn((on: boolean) =>
      on
        ? new Promise<void>((resolve) => {
            resolveEnter = resolve;
          })
        : Promise.resolve(),
    );
    const deps = makeDeps({ setFullscreen });
    const c = createFullscreenController(deps);
    c.setActive(true);
    await flush();
    expect(setFullscreen.mock.calls).toEqual([[true]]);

    c.setActive(false); // user pressed Esc before the window entered
    resolveEnter();
    await flush();
    expect(setFullscreen.mock.calls).toEqual([[true], [false]]);
    c.dispose();
    await flush();
    expect(setFullscreen.mock.calls).toEqual([[true], [false]]);
  });

  it("rapid close→open serializes exit before the next enter", async () => {
    let resolveExit: () => void = () => {};
    const setFullscreen = vi.fn((on: boolean) =>
      on
        ? Promise.resolve()
        : new Promise<void>((resolve) => {
            resolveExit = resolve;
          }),
    );
    const isFullscreen = vi.fn(async () => false);
    const deps = makeDeps({ setFullscreen, isFullscreen });
    const c = createFullscreenController(deps);
    c.setActive(true);
    await flush();
    expect(setFullscreen.mock.calls).toEqual([[true]]);

    c.setActive(false);
    c.setActive(true);
    await flush();
    // The second enter waits in the queue behind the pending exit.
    expect(isFullscreen).toHaveBeenCalledTimes(1);
    expect(setFullscreen.mock.calls).toEqual([[true], [false]]);

    resolveExit();
    await flush();
    expect(isFullscreen).toHaveBeenCalledTimes(2);
    expect(setFullscreen.mock.calls).toEqual([[true], [false], [true]]);

    c.dispose();
    await flush();
    expect(setFullscreen.mock.calls).toEqual([[true], [false], [true], [false]]);
  });

  it("falls back to the DOM Fullscreen API when Tauri is unavailable and restores it", async () => {
    let domFs = false;
    const deps = makeDeps({
      isFullscreen: vi.fn(async () => {
        throw new Error("tauri unavailable");
      }),
      isDomFullscreen: vi.fn(() => domFs),
      requestDomFullscreen: vi.fn(async () => {
        domFs = true;
      }),
      exitDomFullscreen: vi.fn(async () => {
        domFs = false;
      }),
    });
    const c = createFullscreenController(deps);
    c.setActive(true);
    await flush();
    expect(deps.requestDomFullscreen).toHaveBeenCalledTimes(1);
    expect(deps.setFullscreen).not.toHaveBeenCalled();

    c.dispose();
    await flush();
    expect(deps.exitDomFullscreen).toHaveBeenCalledTimes(1);
    expect(domFs).toBe(false);
  });

  it("leaves an existing DOM fullscreen untouched", async () => {
    const deps = makeDeps({
      isFullscreen: vi.fn(async () => {
        throw new Error("tauri unavailable");
      }),
      isDomFullscreen: vi.fn(() => true),
    });
    const c = createFullscreenController(deps);
    c.setActive(true);
    await flush();
    expect(deps.requestDomFullscreen).not.toHaveBeenCalled();
    c.dispose();
    await flush();
    expect(deps.exitDomFullscreen).not.toHaveBeenCalled();
  });

  it("stays overlay-only when neither fullscreen API works", async () => {
    const deps = makeDeps({
      isFullscreen: vi.fn(async () => {
        throw new Error("tauri unavailable");
      }),
      requestDomFullscreen: vi.fn(async () => {
        throw new Error("dom unavailable");
      }),
    });
    const c = createFullscreenController(deps);
    c.setActive(true);
    await flush();
    expect(deps.requestDomFullscreen).toHaveBeenCalledTimes(1);
    c.dispose();
    await flush();
    expect(deps.exitDomFullscreen).not.toHaveBeenCalled();
    expect(deps.setFullscreen).not.toHaveBeenCalled();
  });
});
