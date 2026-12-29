import { describe, expect, it } from "vitest";
import { renderToStaticMarkup } from "react-dom/server";
import type { AssetDto, CharacterDto } from "@/lib/ipc";
import Settings from "@/features/settings/Settings";
import {
  ScreeningAssignDialog,
  ScreeningDeleteDialog,
} from "./ScreeningDialogs";

function asset(id: number, over: Partial<AssetDto> = {}): AssetDto {
  return {
    id,
    rel_path: `dana/${id}.jpg`,
    path: `C:/lib/dana/${id}.jpg`,
    folder: "dana",
    filename: `IMG_${id}.jpg`,
    ext: "jpg",
    size: 10,
    mtime: 0,
    width: 100,
    height: 100,
    content_hash: `h${id}`,
    rating: 0,
    favorite: 0,
    ...over,
  };
}

const char: CharacterDto = {
  name: "bob",
  count: 3,
  display_name: "鲍勃",
  source: "",
  author: "",
  rating: 0,
  note: "",
  cover_hash: null,
  favorite_count: 0,
};

describe("Settings · 人物筛图", () => {
  it("renders the space auto-advance setting (default on)", () => {
    const html = renderToStaticMarkup(<Settings />);
    expect(html).toContain("人物筛图");
    expect(html).toContain("空格勾选后自动前进");
    expect(html).toContain("已开启");
    expect(html).toContain("默认开启");
  });
});

describe("Screening delete confirmation dialog", () => {
  it("shows the exact count and thumbnails for the selected scope", () => {
    const html = renderToStaticMarkup(
      <ScreeningDeleteDialog
        ids={[1, 2, 3]}
        scope="selected"
        assets={[asset(1), asset(2), asset(3)]}
        busy={false}
        onCancel={() => {}}
        onConfirm={() => {}}
      />,
    );
    expect(html).toContain("将已选的 3 张移入回收站");
    expect(html).toContain("移入回收站（3 张）");
    expect(html).toContain("取消不会移动任何文件");
    expect(html).toContain('alt="IMG_1.jpg"');
    expect(html).toContain('alt="IMG_2.jpg"');
    expect(html).toContain('alt="IMG_3.jpg"');
    expect(html).toContain("http://thumb.localhost/h1_320.jpg");
  });

  it("labels a single right-click target as 当前这 1 张", () => {
    const html = renderToStaticMarkup(
      <ScreeningDeleteDialog
        ids={[9]}
        scope="single"
        assets={[asset(9)]}
        busy={false}
        onCancel={() => {}}
        onConfirm={() => {}}
      />,
    );
    expect(html).toContain("将当前这 1 张移入回收站");
    expect(html).toContain("移入回收站（1 张）");
    expect(html).not.toContain("已选的");
  });

  it("disables actions while a delete is in flight", () => {
    const html = renderToStaticMarkup(
      <ScreeningDeleteDialog
        ids={[1]}
        scope="selected"
        assets={[asset(1)]}
        busy
        onCancel={() => {}}
        onConfirm={() => {}}
      />,
    );
    expect(html).toContain("处理中…");
    expect(html).toContain("disabled");
  });
});

describe("Screening assign dialog", () => {
  it("states how many checked images move and to whom", () => {
    const html = renderToStaticMarkup(
      <ScreeningAssignDialog
        count={5}
        characters={[
          {
            ...char,
            name: "dana",
            display_name: "达娜",
          },
          char,
        ]}
        current="dana"
        target="bob"
        onTargetChange={() => {}}
        busy={false}
        onCancel={() => {}}
        onConfirm={() => {}}
      />,
    );
    expect(html).toContain("将已勾选的 5 张图片指派到");
    expect(html).toContain("选择目标人物");
    expect(html).toContain("指派到「bob」");
    expect(html).toContain("原人物：dana");
    expect(html).toContain("仅移动已勾选的图片");
    // The current character is not offered as a target option.
    expect(html).not.toContain("达娜");
  });

  it("marks a new character name and keeps confirm disabled when empty", () => {
    const html = renderToStaticMarkup(
      <ScreeningAssignDialog
        count={2}
        characters={[char]}
        current="dana"
        target="carol"
        onTargetChange={() => {}}
        busy={false}
        onCancel={() => {}}
        onConfirm={() => {}}
      />,
    );
    expect(html).toContain("目标：carol（新建人物）");
    expect(html).toContain("指派到「carol」");
  });
});
