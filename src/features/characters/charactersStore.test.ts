import { beforeEach, describe, expect, it, vi } from "vitest";
import { onLibrarySwitched } from "@/lib/libraryLifecycle";
import type { AssetDto, CharacterDto } from "@/lib/ipc";

const mocks = vi.hoisted(() => ({
  charactersList: vi.fn(),
  charactersDetail: vi.fn(),
  charactersSetCover: vi.fn(),
  assetsList: vi.fn(),
}));

vi.mock("@/lib/ipc", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/lib/ipc")>();
  return {
    ...actual,
    charactersList: mocks.charactersList,
    charactersDetail: mocks.charactersDetail,
    charactersSetCover: mocks.charactersSetCover,
    assetsList: mocks.assetsList,
  };
});

import { useCharactersStore } from "./charactersStore";

const sampleAsset = (id: number, folder: string, hash: string): AssetDto => ({
  id,
  rel_path: `${folder}/img_${id}.png`,
  path: `E:/synth/${folder}/img_${id}.png`,
  folder,
  filename: `img_${id}.png`,
  ext: "png",
  size: 2048,
  mtime: 1000 + id,
  width: 800,
  height: 1000,
  content_hash: hash,
  rating: 0,
  favorite: 0,
});

const sampleChar = (name: string, cover_hash: string | null, count = 2): CharacterDto => ({
  name,
  count,
  display_name: "",
  source: "",
  author: "",
  rating: 0,
  note: "",
  cover_hash,
  favorite_count: 0,
});

describe("charactersStore (V3-16)", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    useCharactersStore.getState().reset();
  });

  it("preserves wallScrollTop and clears it on reset / onLibrarySwitched", () => {
    useCharactersStore.getState().setWallScrollTop(642.4);
    expect(useCharactersStore.getState().wallScrollTop).toBe(642);

    useCharactersStore.getState().setWallScrollTop(-20);
    expect(useCharactersStore.getState().wallScrollTop).toBe(0);

    useCharactersStore.getState().setWallScrollTop(512);
    onLibrarySwitched();
    expect(useCharactersStore.getState().wallScrollTop).toBe(0);
  });

  it("updates cover_hash immediately across detail and wall and shows toast", async () => {
    const aliceInitial = sampleChar("Alice", "hash_old", 2);
    const aliceUpdated = sampleChar("Alice", "hash_new", 2);
    const assets = [
      sampleAsset(10, "Alice", "hash_old"),
      sampleAsset(11, "Alice", "hash_new"),
    ];

    useCharactersStore.setState({
      characters: [aliceInitial],
      detail: aliceInitial,
      detailName: "Alice",
      detailAssets: assets,
      detailTotal: 2,
    });

    mocks.charactersSetCover.mockResolvedValue(undefined);
    mocks.charactersDetail.mockResolvedValue(aliceUpdated);
    mocks.assetsList.mockResolvedValue({ items: assets, total: 2 });
    mocks.charactersList.mockResolvedValue({
      characters: [aliceUpdated],
      unnamed: 0,
    });

    await useCharactersStore.getState().setCover("Alice", 11);

    expect(mocks.charactersSetCover).toHaveBeenCalledWith("Alice", 11);
    const state = useCharactersStore.getState();
    expect(state.detail?.cover_hash).toBe("hash_new");
    expect(state.characters[0]?.cover_hash).toBe("hash_new");
    expect(state.error).toBeNull();
    expect(state.toast?.message).toContain("Alice");
  });

  it("surfaces backend error and keeps cover unchanged when cross-character cover is rejected", async () => {
    const alice = sampleChar("Alice", "hash_old", 2);
    const assets = [sampleAsset(10, "Alice", "hash_old")];

    useCharactersStore.setState({
      characters: [alice],
      detail: alice,
      detailName: "Alice",
      detailAssets: assets,
      detailTotal: 1,
    });

    mocks.charactersSetCover.mockRejectedValue(new Error("封面图片不属于该人物"));

    await useCharactersStore.getState().setCover("Alice", 999);

    const state = useCharactersStore.getState();
    expect(state.error).toContain("封面图片不属于该人物");
    expect(state.detail?.cover_hash).toBe("hash_old");
    expect(state.characters[0]?.cover_hash).toBe("hash_old");
    expect(mocks.charactersList).not.toHaveBeenCalled();
  });
});
