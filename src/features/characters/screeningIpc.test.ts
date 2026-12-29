import { beforeEach, describe, expect, it, vi } from "vitest";

const api = vi.hoisted(() => ({
  assetsList: vi.fn(),
  assetsSetFavoriteMany: vi.fn(),
  charactersCreate: vi.fn(),
  getSetting: vi.fn(),
  opsAssign: vi.fn(),
  opsOpItems: vi.fn(),
  revealAsset: vi.fn(),
  revealInExplorer: vi.fn(),
  setSetting: vi.fn(),
  trashAssets: vi.fn(),
  trashRestore: vi.fn(),
}));
vi.mock("@/lib/ipc", () => api);

import * as screeningIpc from "./screeningIpc";

beforeEach(() => {
  vi.clearAllMocks();
});

describe("screeningIpc", () => {
  it("maps scope filters onto the existing assets_list parameters", async () => {
    api.assetsList.mockResolvedValue({ items: [], total: 0 });
    await screeningIpc.listScreeningAssets({
      folder: "dana",
      favorite: null,
      minRating: null,
      limit: 100,
      offset: 0,
    });
    expect(api.assetsList).toHaveBeenLastCalledWith({
      folder: "dana",
      favorite: null,
      minRating: null,
      limit: 100,
      offset: 0,
    });
    await screeningIpc.listScreeningAssets({
      folder: "dana",
      favorite: true,
      minRating: 4,
      limit: 100,
      offset: 100,
    });
    expect(api.assetsList).toHaveBeenLastCalledWith({
      folder: "dana",
      favorite: true,
      minRating: 4,
      limit: 100,
      offset: 100,
    });
  });

  it("reuses the existing safe file-operation commands", async () => {
    await screeningIpc.trashScreeningAssets([1, 2]);
    expect(api.trashAssets).toHaveBeenCalledWith([1, 2]);
    await screeningIpc.screeningTrashItems("op1");
    expect(api.opsOpItems).toHaveBeenCalledWith("op1");
    await screeningIpc.restoreScreeningTrash("op1");
    expect(api.trashRestore).toHaveBeenCalledWith("op1");
    await screeningIpc.assignScreeningAssets([3], "bob");
    expect(api.opsAssign).toHaveBeenCalledWith([3], "bob");
    await screeningIpc.favoriteScreeningAssets([4]);
    expect(api.assetsSetFavoriteMany).toHaveBeenCalledWith([4]);
    await screeningIpc.revealScreeningAsset(5, "h5");
    expect(api.revealAsset).toHaveBeenCalledWith(5, "h5");
    await screeningIpc.revealScreeningPath("C:/lib/dana/5.jpg");
    expect(api.revealInExplorer).toHaveBeenCalledWith("C:/lib/dana/5.jpg");
    await screeningIpc.createScreeningCharacter("bob");
    expect(api.charactersCreate).toHaveBeenCalledWith("bob");
  });

  it("treats Space auto-advance as enabled by default and only disables on '0'", async () => {
    api.getSetting.mockResolvedValueOnce(null);
    await expect(screeningIpc.readSpaceAdvance()).resolves.toBe(true);
    expect(api.getSetting).toHaveBeenCalledWith(screeningIpc.SCREEN_SPACE_ADVANCE_KEY);

    api.getSetting.mockResolvedValueOnce("1");
    await expect(screeningIpc.readSpaceAdvance()).resolves.toBe(true);

    api.getSetting.mockResolvedValueOnce("0");
    await expect(screeningIpc.readSpaceAdvance()).resolves.toBe(false);

    api.setSetting.mockResolvedValueOnce(undefined);
    await screeningIpc.writeSpaceAdvance(false);
    expect(api.setSetting).toHaveBeenCalledWith("screen_space_advance", "0");

    api.setSetting.mockResolvedValueOnce(undefined);
    await screeningIpc.writeSpaceAdvance(true);
    expect(api.setSetting).toHaveBeenLastCalledWith("screen_space_advance", "1");
  });
});
