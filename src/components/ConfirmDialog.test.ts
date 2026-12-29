import { afterEach, describe, expect, it, vi } from "vitest";
import { requestConfirm } from "./ConfirmDialog";
import { combinedScale } from "@/stores/textScale";

describe("requestConfirm (tauri-plugin-dialog async polyfill regression)", () => {
  const origWindow = globalThis.window;

  afterEach(() => {
    if (origWindow === undefined) {
      delete (globalThis as { window?: unknown }).window;
    } else {
      (globalThis as { window?: unknown }).window = origWindow;
    }
  });

  it("awaits async window.confirm polyfill returning Promise<false> instead of treating Promise as truthy", async () => {
    const confirmMock = vi.fn().mockResolvedValue(false);
    (globalThis as { window?: unknown }).window = { confirm: confirmMock };
    const result = await requestConfirm("将这 1 张原图移动到「Other64」？");
    expect(confirmMock).toHaveBeenCalledWith("将这 1 张原图移动到「Other64」？");
    expect(result).toBe(false);
  });

  it("resolves true when async window.confirm polyfill resolves true", async () => {
    const confirmMock = vi.fn().mockResolvedValue(true);
    (globalThis as { window?: unknown }).window = { confirm: confirmMock };
    const result = await requestConfirm({ message: "确认移动？" });
    expect(result).toBe(true);
  });
});

describe("combinedScale", () => {
  it("combines app and Windows text scales and caps at 225%", () => {
    expect(combinedScale(100, 100)).toBe(100);
    expect(combinedScale(115, 100)).toBe(115);
    expect(combinedScale(150, 150)).toBe(225);
    expect(combinedScale(150, 200)).toBe(225);
  });
});
