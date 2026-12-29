import { describe, expect, it } from "vitest";
import { useTrashStore } from "./trashStore";
import type { TrashBatchDto } from "@/lib/ipc";

const batch: TrashBatchDto = {
  op_id: "op-reset",
  created_at: 1,
  count: 1,
  total_size: 10,
  items: [
    {
      asset_id: 1,
      seq: 0,
      filename: "a.jpg",
      original_folder: "人物甲",
      original_path: "lib/人物甲/a.jpg",
      trash_path: "lib/_aim_public_trash/op-reset/1_a.jpg",
      size: 10,
      content_hash: "hash-a",
    },
  ],
};

describe("trashStore library-switch reset", () => {
  it("bumps epoch and clears batches/error so mounted Trash drops selection & preview", () => {
    useTrashStore.setState({
      batches: [batch],
      loading: true,
      error: "旧错误",
      epoch: useTrashStore.getState().epoch,
    });
    const before = useTrashStore.getState().epoch;
    useTrashStore.getState().reset();
    const after = useTrashStore.getState();
    expect(after.epoch).toBe(before + 1);
    expect(after.batches).toEqual([]);
    expect(after.loading).toBe(false);
    expect(after.error).toBeNull();
  });
});
