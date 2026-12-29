import { beforeEach, describe, expect, it, vi } from "vitest";
import { renderToStaticMarkup } from "react-dom/server";
import type { AssetDto, CharacterDto, ReferenceStatus } from "@/lib/ipc";

const holder = vi.hoisted(() => ({
  characters: { current: {} as Record<string, unknown> },
  framingEntries: {} as Record<string, { mode: "fill"; x: number; y: number; zoom: number; coverHash: string }>,
  headResults: {} as Record<string, unknown>,
}));

vi.mock("./charactersStore", () => ({
  useCharactersStore: Object.assign(() => holder.characters.current, {
    setState: (p: Record<string, unknown>) =>
      Object.assign(holder.characters.current, p),
    getState: () => holder.characters.current,
  }),
}));

vi.mock("./coverFramingStore", () => {
  const snapshot = () => ({
    rootKey: "root-1",
    entries: holder.framingEntries,
    loaded: true,
    loading: false,
    error: null,
    ensureLoaded: () => Promise.resolve(),
    reset: vi.fn(),
    save: vi.fn(),
    clear: vi.fn(),
    move: vi.fn(),
    drop: vi.fn(),
  });
  const hook = (selector?: (s: ReturnType<typeof snapshot>) => unknown) =>
    selector ? selector(snapshot()) : snapshot();
  return {
    useCoverFramingStore: Object.assign(hook, {
      getState: () => snapshot(),
      setState: (patch: { entries?: typeof holder.framingEntries }) => {
        if (patch.entries) holder.framingEntries = patch.entries;
      },
    }),
  };
});

vi.mock("./coverHeadStore", () => {
  const snapshot = () => ({
    generation: 0,
    results: holder.headResults,
    request: vi.fn(),
    reset: vi.fn(),
  });
  const hook = (selector?: (s: ReturnType<typeof snapshot>) => unknown) =>
    selector ? selector(snapshot()) : snapshot();
  return {
    autoHeadKey: (name: string, hash: string) => `${name}\u0000${hash}`,
    useCoverHeadStore: Object.assign(hook, {
      getState: () => snapshot(),
      setState: (patch: { results?: typeof holder.headResults }) => {
        if (patch.results) holder.headResults = patch.results;
      },
    }),
  };
});

import Characters from "./Characters";
import CharacterAvatar from "@/components/CharacterAvatar";
import { ReferencePeople } from "@/features/ai/ReferencePeople";
import { useCoverFramingStore } from "./coverFramingStore";
import { autoHeadKey, useCoverHeadStore } from "./coverHeadStore";
import type { CoverHeadBoxResult } from "@/lib/ipc";

const baseAsset: AssetDto = {
  id: 1,
  rel_path: "Alice/001.png",
  path: "E:/synth/Alice/001.png",
  folder: "Alice",
  filename: "001.png",
  ext: "png",
  size: 100,
  mtime: 0,
  width: 800,
  height: 1000,
  content_hash: "h-alice",
  rating: 0,
  favorite: 0,
};

function asset(over: Partial<AssetDto> = {}): AssetDto {
  return { ...baseAsset, ...over };
}

const baseChar: CharacterDto = {
  name: "Alice",
  count: 2,
  display_name: "",
  source: "作品",
  author: "",
  rating: 0,
  note: "",
  cover_hash: "h-alice",
  favorite_count: 0,
};

function char(over: Partial<CharacterDto> = {}): CharacterDto {
  return { ...baseChar, ...over };
}

function baseStore(over: Record<string, unknown> = {}) {
  return {
    characters: [],
    unnamed: 0,
    detail: null,
    detailAssets: [],
    detailTotal: 0,
    detailName: null,
    wallScrollTop: 0,
    loading: false,
    error: null,
    toast: null,
    load: () => Promise.resolve(),
    setWallScrollTop: () => {},
    openDetail: () => Promise.resolve(),
    loadMoreDetail: () => Promise.resolve(),
    closeDetail: () => {},
    update: () => Promise.resolve(),
    setCover: () => Promise.resolve(),
    trashAsset: () => Promise.resolve(),
    rename: () => Promise.resolve(),
    merge: () => Promise.resolve(),
    undoLast: () => Promise.resolve(),
    dismissToast: () => {},
    create: () => Promise.resolve("x"),
    remove: () => Promise.resolve(),
    clearError: () => {},
    ...over,
  };
}

function cardFragment(html: string, name: string): string {
  const start = html.indexOf(`data-character-name="${name}"`);
  expect(start).toBeGreaterThan(-1);
  const next = html.indexOf('data-testid="char-card"', start + 10);
  return html.slice(start, next > 0 ? next : undefined);
}

describe("cover framing UI (characters wall/detail/avatar/reference)", () => {
  beforeEach(() => {
    holder.characters.current = baseStore();
    holder.framingEntries = {};
    useCoverFramingStore.setState({ entries: {} });
    useCoverHeadStore.setState({ results: {} });
  });

  it("wall cards default to full contain, keep badges outside the cover, and have no hover scale", () => {
    holder.characters.current = baseStore({
      characters: [
        char({ name: "Alice", count: 2, cover_hash: "h-alice", rating: 5 }),
        char({ name: "Empty", count: 0, cover_hash: null }),
      ],
      unnamed: 1,
    });
    const html = renderToStaticMarkup(<Characters />);
    expect(html).not.toContain("group-hover:scale-[1.04]");
    expect(html).not.toContain("scale(1.04)");
    expect(html).toContain('data-cover-mode="contain"');
    expect(html).toContain("object-fit:contain");
    const alice = cardFragment(html, "Alice");
    const cover = alice.slice(
      alice.indexOf("relative aspect-[4/5]"),
      alice.indexOf('class="p-2.5"'),
    );
    expect(cover).toContain("h-alice_320.jpg");
    expect(cover).not.toContain("挚爱");
    expect(alice).toContain("挚爱");
    const empty = cardFragment(html, "Empty");
    expect(empty).toContain('data-testid="char-card-empty-badge"');
    expect(empty).toContain("空人物");
  });

  it("wall card applies a stored manual focus only when the cover hash matches", () => {
    holder.characters.current = baseStore({
      characters: [
        char({ name: "Alice", cover_hash: "h-alice" }),
        char({ name: "Other", cover_hash: "h-other" }),
      ],
    });
    useCoverFramingStore.setState({
      entries: {
        Alice: { mode: "fill", x: 0.25, y: 0.6, zoom: 1.2, coverHash: "h-alice" },
        Other: { mode: "fill", x: 0.1, y: 0.1, zoom: 1.4, coverHash: "h-old" },
      },
    });
    const html = renderToStaticMarkup(<Characters />);
    const alice = cardFragment(html, "Alice");
    expect(alice).toContain('data-cover-mode="fill"');
    expect(alice).toContain("object-position:25.00% 60.00%");
    expect(alice).toContain("scale(1.2)");
    const other = cardFragment(html, "Other");
    expect(other).toContain('data-cover-mode="contain"');
    expect(other).toContain("object-fit:contain");
    expect(other).not.toContain("scale(1.4)");
  });

  it("detail cover uses contain by default and shows visible status/entry/reset controls", () => {
    holder.characters.current = baseStore({
      detailName: "Alice",
      detail: char({ name: "Alice", count: 1, cover_hash: "h-alice" }),
      detailAssets: [asset({ id: 1 })],
      detailTotal: 1,
    });
    const html = renderToStaticMarkup(<Characters />);
    expect(html).toContain('data-testid="cover-framing-bar"');
    expect(html).toContain('data-testid="cover-framing-status"');
    expect(html).toContain("完整显示（安全默认，不裁头）");
    expect(html).toContain('data-testid="cover-framing-open"');
    expect(html).toContain('data-testid="cover-framing-reset"');
    expect(html).toMatch(
      /data-testid="char-detail-cover"[^>]*data-cover-mode="contain"|data-cover-mode="contain"[^>]*data-testid="char-detail-cover"/,
    );
    expect(html).toContain("object-fit:contain");
    // Reset is disabled while no manual framing is stored.
    expect(html).toMatch(/data-testid="cover-framing-reset" disabled=""/);

    useCoverFramingStore.setState({
      entries: {
        Alice: { mode: "fill", x: 0.25, y: 0.6, zoom: 1.2, coverHash: "h-alice" },
      },
    });
    const filled = renderToStaticMarkup(<Characters />);
    expect(filled).toContain('data-framing-mode="fill"');
    expect(filled).toContain("手调填充 · 焦点 25% / 60% · 放大 1.20×");
    expect(filled).toContain("object-position:25.00% 60.00%");
    expect(filled).toContain("scale(1.2)");
    expect(filled).not.toMatch(/data-testid="cover-framing-reset" disabled=""/);
  });

  it("shows the cover-changed fallback message when a stored focus belongs to another cover", () => {
    holder.characters.current = baseStore({
      detailName: "Alice",
      detail: char({ name: "Alice", count: 1, cover_hash: "h-new" }),
      detailAssets: [asset({ id: 1, content_hash: "h-new" })],
      detailTotal: 1,
    });
    useCoverFramingStore.setState({
      entries: {
        Alice: { mode: "fill", x: 0.25, y: 0.6, zoom: 1.2, coverHash: "h-old" },
      },
    });
    const html = renderToStaticMarkup(<Characters />);
    expect(html).toContain("完整显示（封面已更换，已回到安全默认）");
    expect(html).toContain('data-cover-mode="contain"');
    expect(html).not.toContain("scale(1.2)");
  });

  it("CharacterAvatar keeps the same contain/fill focus rule with an accessible placeholder", () => {
    const contain = renderToStaticMarkup(<CharacterAvatar name="Alice" hash="h-alice" />);
    expect(contain).toContain('data-avatar="cover"');
    expect(contain).toContain('data-cover-mode="contain"');
    expect(contain).toContain("object-fit:contain");
    const empty = renderToStaticMarkup(<CharacterAvatar name="Alice" hash={null} />);
    expect(empty).toContain('data-avatar="empty"');

    useCoverFramingStore.setState({
      entries: {
        Alice: { mode: "fill", x: 0.4, y: 0.3, zoom: 1.15, coverHash: "h-alice" },
      },
    });
    const filled = renderToStaticMarkup(<CharacterAvatar name="Alice" hash="h-alice" />);
    expect(filled).toContain('data-cover-mode="fill"');
    expect(filled).toContain("object-position:40.00% 30.00%");
    expect(filled).toContain("scale(1.15)");
  });

  it("square reference cards default to contain and only honor a matching-cover manual focus", () => {
    const info: ReferenceStatus = {
      state: "ready",
      action: "none",
      message: null,
      usable: true,
      total: 2,
      affected: 0,
      examples: [],
      images: 2,
      chars: 2,
      skipped: 0,
      created_at: 1,
      details_available: true,
      sample_limit: 24,
      people: [
        { name: "Alice", cover_hash: "h-alice", library: 2, same_sample: true, snapshot: { used: 1, skipped: 0, failed: 0 } },
        { name: "Old", cover_hash: "h-old", library: 2, same_sample: true, snapshot: { used: 1, skipped: 0, failed: 0 } },
      ],
    };
    const base = renderToStaticMarkup(<ReferencePeople info={info} />);
    expect(base.match(/data-ref-person/g)).toHaveLength(2);
    expect(base).toContain('data-cover-mode="contain"');
    expect(base).toContain("object-fit:contain");
    expect(base).toContain("当前图库 <b>2 张</b>");

    useCoverFramingStore.setState({
      entries: {
        Alice: { mode: "fill", x: 0.3, y: 0.25, zoom: 1.1, coverHash: "h-alice" },
      },
    });
    const filled = renderToStaticMarkup(<ReferencePeople info={info} />);
    expect(filled.match(/data-cover-mode="fill"/g)?.length ?? 0).toBe(1);
    expect(filled.match(/data-cover-mode="contain"/g)?.length ?? 0).toBe(1);
    expect(filled).toContain("object-position:30.00% 25.00%");
  });
});

function autoResult(over: Partial<CoverHeadBoxResult> = {}): CoverHeadBoxResult {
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
      x: 0.1,
      y: 0.2,
      zoom: 1.25,
      head_box: [0.14, 0.06, 0.58, 0.29],
      top_margin_ratio: 0.105,
      bottom_margin_ratio: 0.47,
      left_margin_ratio: 0.19,
      right_margin_ratio: 0.23,
    },
    auto_square: {
      x: 0.15,
      y: 0.25,
      zoom: 1.05,
      head_box: [0.14, 0.06, 0.58, 0.29],
      top_margin_ratio: 0.105,
      bottom_margin_ratio: 0.47,
      left_margin_ratio: 0.15,
      right_margin_ratio: 0.39,
    },
    cached: false,
    ...over,
  };
}

describe("automatic head framing UI integration (S1)", () => {
  beforeEach(() => {
    holder.characters.current = baseStore();
    holder.framingEntries = {};
    useCoverFramingStore.setState({ entries: {} });
    useCoverHeadStore.setState({ results: {} });
  });

  it("wall 4:5, detail and square references use auto only for reliable single-face results", () => {
    holder.characters.current = baseStore({
      characters: [
        char({ name: "Alice", cover_hash: "h-alice" }),
        char({ name: "Other", cover_hash: "h-other" }),
      ],
    });
    useCoverHeadStore.setState({
      results: {
        [autoHeadKey("Alice", "h-alice")]: { status: "ready", result: autoResult() },
        [autoHeadKey("Other", "h-other")]: {
          status: "ready",
          result: autoResult({ reliable: false, reason_code: "multiple_faces", face_count: 2 }),
        },
      },
    });
    const wall = renderToStaticMarkup(<Characters />);
    const alice = cardFragment(wall, "Alice");
    expect(alice).toContain('data-cover-mode="auto"');
    expect(alice).toContain('data-cover-shape="portrait"');
    expect(alice).toContain("object-fit:cover");
    expect(alice).toContain("object-position:10.00% 20.00%");
    expect(alice).toContain("scale(1.25)");
    expect(alice).toContain('data-cover-head-reason="reliable_single"');
    const other = cardFragment(wall, "Other");
    expect(other).toContain('data-cover-mode="contain"');
    expect(other).toContain("object-fit:contain");
    expect(other).toContain('data-cover-head-reason="multiple_faces"');
    expect(other).not.toContain("scale(1.25)");

    // Detail cover + framing bar (portrait shape) show the auto status copy.
    holder.characters.current = baseStore({
      detailName: "Alice",
      detail: char({ name: "Alice", count: 1, cover_hash: "h-alice" }),
      detailAssets: [asset({ id: 1 })],
      detailTotal: 1,
    });
    const detail = renderToStaticMarkup(<Characters />);
    expect(detail).toContain('data-cover-mode="auto"');
    expect(detail).toContain("object-position:10.00% 20.00%");
    expect(detail).toContain("自动头部构图（头顶留白）");
    expect(detail).toMatch(/data-testid="cover-framing-bar"[^>]*data-framing-mode="auto"/);
    expect(detail).toMatch(/data-testid="cover-framing-reset" disabled=""/);

    // Square reference cards + avatar use the 1:1 auto geometry.
    const info: ReferenceStatus = {
      state: "ready",
      action: "none",
      message: null,
      usable: true,
      total: 2,
      affected: 0,
      examples: [],
      images: 2,
      chars: 2,
      skipped: 0,
      created_at: 1,
      details_available: true,
      sample_limit: 24,
      people: [
        { name: "Alice", cover_hash: "h-alice", library: 2, same_sample: true, snapshot: { used: 1, skipped: 0, failed: 0 } },
        { name: "Other", cover_hash: "h-other", library: 2, same_sample: true, snapshot: { used: 1, skipped: 0, failed: 0 } },
      ],
    };
    const refs = renderToStaticMarkup(<ReferencePeople info={info} />);
    expect(refs.match(/data-cover-mode="auto"/g)?.length ?? 0).toBe(1);
    expect(refs.match(/data-cover-mode="contain"/g)?.length ?? 0).toBe(1);
    expect(refs).toContain("object-position:15.00% 25.00%");
    expect(refs).toContain("scale(1.05)");
    expect(refs).toContain('data-cover-shape="square"');

    const avatar = renderToStaticMarkup(<CharacterAvatar name="Alice" hash="h-alice" />);
    expect(avatar).toContain('data-cover-mode="auto"');
    expect(avatar).toContain('data-cover-shape="square"');
    expect(avatar).toContain("object-position:15.00% 25.00%");
    expect(avatar).toContain("scale(1.05)");
    const avatarOther = renderToStaticMarkup(<CharacterAvatar name="Other" hash="h-other" />);
    expect(avatarOther).toContain('data-cover-mode="contain"');
  });

  it("manual fill wins over auto, stale manual falls back to auto, reset returns to auto", () => {
    useCoverHeadStore.setState({
      results: {
        [autoHeadKey("Alice", "h-alice")]: { status: "ready", result: autoResult() },
      },
    });
    holder.characters.current = baseStore({
      detailName: "Alice",
      detail: char({ name: "Alice", count: 1, cover_hash: "h-alice" }),
      detailAssets: [asset({ id: 1 })],
      detailTotal: 1,
    });
    useCoverFramingStore.setState({
      entries: {
        Alice: { mode: "fill", x: 0.25, y: 0.6, zoom: 1.2, coverHash: "h-alice" },
      },
    });
    const manual = renderToStaticMarkup(<Characters />);
    expect(manual).toContain('data-cover-mode="fill"');
    expect(manual).not.toContain('data-cover-mode="auto"');
    expect(manual).toContain("手调填充 · 焦点 25% / 60% · 放大 1.20×");
    expect(manual).toContain("object-position:25.00% 60.00%");
    expect(manual).toContain("scale(1.2)");
    expect(manual).not.toMatch(/data-testid="cover-framing-reset" disabled=""/);

    // Stale manual entry for an old cover no longer hides the reliable auto box.
    useCoverFramingStore.setState({
      entries: {
        Alice: { mode: "fill", x: 0.25, y: 0.6, zoom: 1.2, coverHash: "h-old" },
      },
    });
    const stale = renderToStaticMarkup(<Characters />);
    expect(stale).toContain('data-cover-mode="auto"');
    expect(stale).toContain("自动头部构图（头顶留白）");
    expect(stale).not.toContain("scale(1.2)");

    // Reset (entry cleared) returns to automatic head framing.
    useCoverFramingStore.setState({ entries: {} });
    const reset = renderToStaticMarkup(<Characters />);
    expect(reset).toContain('data-cover-mode="auto"');
    expect(reset).toContain("自动头部构图（头顶留白）");
    expect(reset).toMatch(/data-testid="cover-framing-reset" disabled=""/);
    expect(reset).toMatch(/data-testid="cover-framing-bar"[^>]*data-framing-mode="auto"/);
  });

  it("unreliable result or missing auto fields keep contain (safe default)", () => {
    useCoverHeadStore.setState({
      results: {
        [autoHeadKey("Alice", "h-alice")]: {
          status: "ready",
          result: autoResult({ reliable: false, reason_code: "no_face" }),
        },
        [autoHeadKey("Other", "h-other")]: {
          status: "ready",
          result: autoResult({ reliable: true, auto_portrait: null, auto_square: null }),
        },
      },
    });
    holder.characters.current = baseStore({
      detailName: "Alice",
      detail: char({ name: "Alice", count: 1, cover_hash: "h-alice" }),
      detailAssets: [asset({ id: 1 })],
      detailTotal: 1,
    });
    const detail = renderToStaticMarkup(<Characters />);
    expect(detail).toContain('data-cover-mode="contain"');
    expect(detail).toContain("完整显示（安全默认，不裁头）");
    expect(detail).toContain("object-fit:contain");
    expect(detail).toMatch(/data-testid="cover-framing-bar"[^>]*data-framing-mode="contain"/);

    const wall = renderToStaticMarkup(
      <CharacterAvatar name="Other" hash="h-other" />,
    );
    expect(wall).toContain('data-cover-mode="contain"');
  });
});
