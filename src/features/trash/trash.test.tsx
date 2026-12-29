import { beforeEach, describe, expect, it, vi } from "vitest";
import { renderToStaticMarkup } from "react-dom/server";
import type { TrashBatchDto } from "@/lib/ipc";

const holder = vi.hoisted(() => ({
  batches: [] as TrashBatchDto[],
  privacy: false,
  load: vi.fn(async () => {}),
}));

vi.mock("./trashStore", () => ({
  useTrashStore: () => ({
    batches: holder.batches,
    loading: false,
    error: null,
    epoch: 0,
    load: holder.load,
    restore: vi.fn(async () => {}),
    purge: vi.fn(async () => {}),
    empty: vi.fn(async () => {}),
  }),
}));

vi.mock("@/stores/ui", () => ({
  useUiStore: (selector: (s: { privacy: boolean; dataVersion: number }) => unknown) =>
    selector({ privacy: holder.privacy, dataVersion: 0 }),
}));

import Trash from "./Trash";
import TrashViewer, { type TrashViewerItem } from "./TrashViewer";

const batch: TrashBatchDto = {
  op_id: "op-1",
  created_at: 1700000000,
  count: 2,
  total_size: 2048,
  items: [
    {
      asset_id: 11,
      seq: 0,
      filename: "a.jpg",
      original_folder: "人物甲",
      original_path: "E:/lib/人物甲/a.jpg",
      trash_path: "E:/lib/_aim_public_trash/op-1/11_a.jpg",
      size: 1024,
      content_hash: "hash-a",
    },
    {
      asset_id: 12,
      seq: 1,
      filename: "b.jpg",
      original_folder: "人物乙",
      original_path: "E:/lib/人物乙/b.jpg",
      trash_path: "E:/lib/_aim_public_trash/op-1/12_b.jpg",
      size: 1024,
      content_hash: "hash-b",
    },
  ],
};

const viewerItems: TrashViewerItem[] = batch.items.map((it) => ({
  key: `op-1:${it.seq}`,
  opId: "op-1",
  seq: it.seq,
  assetId: it.asset_id,
  filename: it.filename,
  folder: it.original_folder,
  contentHash: it.content_hash,
}));

describe("Trash read-only preview & independent selection UI", () => {
  beforeEach(() => {
    holder.batches = [batch];
    holder.privacy = false;
  });

  it("renders a per-item checkbox and thumbnail button without opening a viewer", () => {
    const html = renderToStaticMarkup(<Trash />);
    expect(html.match(/data-testid="trash-checkbox"/g)?.length ?? 0).toBe(2);
    expect(html.match(/data-testid="trash-thumb"/g)?.length ?? 0).toBe(2);
    expect(html).not.toContain('data-testid="trash-viewer"');
    expect(html).toContain('data-trash-item-key="op-1:0"');
    expect(html).toContain('data-trash-item-key="op-1:1"');
    // Existing batch operations stay unchanged.
    expect(html).toContain("恢复");
    expect(html).toContain("清空回收站");
  });

  it("marks the viewer as recycle-bin read-only with no write/file actions", () => {
    const html = renderToStaticMarkup(
      <TrashViewer
        items={viewerItems}
        currentKey="op-1:0"
        onSelect={() => {}}
        onClose={() => {}}
      />,
    );
    expect(html).toContain('data-testid="trash-viewer"');
    expect(html).toContain('data-trash-viewer="true"');
    expect(html).toContain("回收站 / 只读预览");
    expect(html).toContain("1 / 2");
    expect(html).toContain('data-testid="trash-viewer-prev"');
    expect(html).toContain('data-testid="trash-viewer-next"');
    // No actions that would reveal, rate, favorite, tag, restore or delete.
    expect(html).not.toContain("恢复");
    expect(html).not.toContain("彻底删除");
    expect(html).not.toContain("定位原图");
    expect(html).not.toContain("收藏");
    expect(html).not.toContain("添加标签");
    expect(html).not.toContain("评分");
  });

  it("hides identifying title and flags privacy mode when enabled", () => {
    holder.privacy = true;
    const html = renderToStaticMarkup(
      <TrashViewer
        items={viewerItems}
        currentKey="op-1:1"
        onSelect={() => {}}
        onClose={() => {}}
      />,
    );
    expect(html).toContain('data-privacy="true"');
    expect(html).toContain("隐私模式已开启");
    expect(html).not.toContain("b.jpg");
    // Loading placeholder is blurred through the shared viewer image class.
    expect(html).toContain("trash-viewer-img");
  });
});
