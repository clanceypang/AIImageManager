import { beforeEach, expect, it, vi } from "vitest";
import { useAiStore as store } from "@/features/ai/aiStore";
const api = vi.hoisted(() => ({
  assetsList: vi.fn(), aiIdentify: vi.fn(), aiFeedbackAdd: vi.fn(),
  aiFeedbackStats: vi.fn(), opsAssign: vi.fn(), aiCluster: vi.fn(),
  aiCalibrate: vi.fn(),
}));
vi.mock("@/lib/ipc", () => api);

const pool = Array.from({length: 501}, (_, i) => ({
  id: i+1, filename: String(i+1)+".png", folder: "未命名", rel_path: "未命名/"+(i+1)+".png",
  path: "test/"+(i+1)+".png", ext: "png", size: 11, mtime: 1, width: 10,
  height: 10, content_hash: "test"+i, rating: 0, favorite: 0,
}));
const row = (id:number) => ({ id, face:true, candidates:[{char:"Alice",score:0.85}] });

beforeEach(() => {
  vi.resetAllMocks();
  api.assetsList.mockImplementation(async ({limit,offset})=>({
    items:pool.slice(offset,offset+limit),total:pool.length
  }));
  api.aiIdentify.mockImplementation(async (ids:number[])=>({results:ids.map(row),assets:{}}));
  api.aiFeedbackAdd.mockResolvedValue(undefined);
  api.aiFeedbackStats.mockResolvedValue({total:0});
  store.setState({...store.getInitialState()});
});

it("after rejecting the first 500, an explicit range run must reach image 501 without resubmitting rejected items", async ()=>{
  await store.getState().loadScope();
  await store.getState().runIdentify(store.getState().assets.map((a) => a.id));
  const first = store.getState().results.slice(0,500);
  expect(first.length).toBe(500);
  for(const r of first) await store.getState().rejectOne(r.id,"Alice",0.85);
  await store.getState().loadScope();
  const remaining = store.getState().assets
    .filter((a) => !store.getState().rejected[a.id]?.length)
    .map((a) => a.id);
  expect(remaining).toEqual([501]);
  await store.getState().runIdentify(remaining);
  const ids = api.aiIdentify.mock.calls.at(-1)?.[0] as number[];
  expect({saw501:ids.includes(501),repeated:ids.filter(id=>id<=500).length}).toEqual({saw501:true,repeated:0});
});

it("refuses to run identify or cluster without an explicit selection/range", async ()=>{
  await store.getState().loadScope();
  await store.getState().runIdentify([]);
  expect(api.aiIdentify).not.toHaveBeenCalled();
  expect(store.getState().error).toContain("请先勾选图片");
  store.setState({ error: null });
  await store.getState().runCluster([]);
  expect(api.aiCluster).not.toHaveBeenCalled();
  expect(store.getState().error).toContain("未命名");
  store.setState({ error: null });
  // Selected-only-assigned must also be refused for cluster.
  store.setState({ assets: [{...pool[0], id: 7, folder: "Alice"}, {...pool[1], id: 8, folder: "Bob"}] });
  await store.getState().runCluster([7, 8]);
  expect(api.aiCluster).not.toHaveBeenCalled();
  expect(store.getState().error).toContain("只处理「未命名」");
});

it("reject write failure must not be announced as saved", async ()=>{
  store.setState({assets:[pool[0]],results:[row(1)]});
  api.aiFeedbackAdd.mockRejectedValueOnce(new Error("write failed"));
  await store.getState().rejectOne(1,"Alice",0.85);
  const s=store.getState();
  expect({message:s.message, error:s.error, visible:s.results.length}).not.toEqual({message:"已记录拒绝", error:null, visible:0});
});

it("two-item group with one failed assignment must report a failure or keep the unresolved item visible for review",async ()=>{
  store.setState({assets:pool.slice(0,2), poolTotal:2,groups:[{items:[1,2],size:2}]});
  api.opsAssign.mockResolvedValue({op_id:"test",moved:1,moved_ids:[1],failed_ids:[2],failed:["图片已被占用"],skipped_ids:[],skipped:[]});
  await store.getState().assignGroup([1,2],"Alice");
  const s=store.getState();
  expect(api.aiFeedbackAdd).toHaveBeenCalledTimes(1);
  expect(api.aiFeedbackAdd.mock.calls[0][0]).toBe(1);
  const visible=s.groups.some(g=>g.items.includes(2))||s.results.some(r=>r.id===2);
  expect({visible,error:s.error,message:s.message}).not.toEqual({visible:false,error:null,message:"已指派 1 张到 Alice"});
});

it("cannot identify previous folder while the next scope is loading", async ()=>{
  store.setState({scope:"folder",scopeFolder:"Alice",assets:[{...pool[0],folder:"Alice",id:999}]});
  let release:(v:unknown)=>void=()=>{};
  api.assetsList.mockImplementationOnce(()=>new Promise(r=>{release=r}));
  const pending=store.getState().setScope("unnamed");
  expect(store.getState().scopeLoading).toBe(true);
  const run=store.getState().runIdentify([999]);
  release({items:[pool[1]],total:1});
  await Promise.all([pending,run]);
  expect(api.aiIdentify.mock.calls.flatMap(c=>c[0])).not.toContain(999);
});

it("successful scope change must not leave an actionable previous-folder prediction",async ()=>{
  store.setState({scope:"folder",scopeFolder:"Alice",assets:[{...pool[0],folder:"Alice",id:999}],results:[row(999)]});
  await store.getState().setScope("unnamed");
  const s=store.getState();
  expect(s.scope).toBe("unnamed");
  expect(s.results.map(r=>r.id)).not.toContain(999);
});


it("identifies all 501 selected items once in bounded requests within one series", async () => {
  await store.getState().loadScope();
  const ids = store.getState().assets.map((a) => a.id);
  await store.getState().runIdentify(ids);
  const calls = api.aiIdentify.mock.calls;
  expect(calls.every(([sent]) => sent.length <= 24)).toBe(true);
  expect(calls.flatMap(([sent]) => sent)).toEqual(pool.map((a) => a.id));
  expect(new Set(calls.map((call) => call[2])).size).toBe(1);
  expect(calls[0][2]).toBeTruthy();
});

it("locks cluster mode to unnamed scope and excludes assigned-character assets", async () => {
  store.setState({
    scope: "all",
    scopeFolder: null,
    assets: [
      { ...pool[0], id: 1, folder: "未命名" },
      { ...pool[1], id: 2, folder: "Alice" },
      { ...pool[2], id: 3, folder: "未命名" },
    ],
  });
  store.getState().setMode("cluster");
  await vi.waitFor(() => {
    expect(store.getState().scope).toBe("unnamed");
  });
  // Attempting to switch scope away from unnamed while in cluster mode is ignored/locked.
  await store.getState().setScope("all");
  expect(store.getState().scope).toBe("unnamed");
  await store.getState().setScope("folder", "Alice");
  expect(store.getState().scope).toBe("unnamed");

  // Defense-in-depth: even if assigned IDs are passed explicitly, runCluster only sends unnamed IDs.
  api.aiCluster.mockResolvedValueOnce({ groups: [], assets: {} });
  store.setState({
    mode: "cluster",
    assets: [
      { ...pool[0], id: 1, folder: "未命名" },
      { ...pool[1], id: 2, folder: "Alice" },
      { ...pool[2], id: 3, folder: "未命名" },
    ],
    selectedIds: [1, 2, 3],
  });
  await store.getState().runCluster([1, 2, 3]);
  expect(api.aiCluster).toHaveBeenCalledWith([1, 3], 2);
});

it("calibrate ignores selected ids and range, and only reads samples", async ()=>{
  store.setState({ assets: pool.slice(0, 3), selectedIds: [1], mode: "calibrate" });
  api.aiCalibrate.mockResolvedValueOnce({ total: 4, chars: 2, top1: 1, top3: 1, per_char: [], curve: [] });
  await store.getState().runCalibrate();
  expect(api.aiCalibrate).toHaveBeenCalledWith(24);
  expect(api.opsAssign).not.toHaveBeenCalled();
  expect(store.getState().selectedIds).toEqual([1]);
});

it("scope switch and library reset bump isolation tokens and clear selection/results/groups for R1 isolation", async ()=>{
  await store.getState().loadScope();
  store.setState({
    selectedIds: [1],
    results: [row(1)],
    groups: [{ items: [1, 2], size: 2 }],
    calibration: { total: 1, chars: 1, top1: 1, top3: 1, per_char: [], curve: [] },
  });
  const before = store.getState();
  await store.getState().setScope("all");
  const after = store.getState();
  expect(after.scope).toBe("all");
  expect(after.selectedIds).toEqual([]);
  expect(after.results).toEqual([]);
  expect(after.groups).toEqual([]);
  expect(after.epoch).toBeGreaterThan(before.epoch);
  expect(after.resultsToken).toBeGreaterThan(before.resultsToken);
  expect(after.groupsToken).toBeGreaterThan(before.groupsToken);

  store.setState({ selectedIds: [1], results: [row(1)], groups: [{ items: [1, 2], size: 2 }] });
  const beforeReset = store.getState();
  store.getState().reset();
  const afterReset = store.getState();
  expect(afterReset.selectedIds).toEqual([]);
  expect(afterReset.results).toEqual([]);
  expect(afterReset.groups).toEqual([]);
  expect(afterReset.epoch).toBeGreaterThan(beforeReset.epoch);
  expect(afterReset.resultsToken).toBeGreaterThan(beforeReset.resultsToken);
  expect(afterReset.groupsToken).toBeGreaterThan(beforeReset.groupsToken);
});

it("selectMany adds only currently loaded pool ids and keeps existing selection", async ()=>{
  await store.getState().loadScope();
  store.setState({ selectedIds: [1] });
  store.getState().selectMany([2, 9999]);
  expect(store.getState().selectedIds).toEqual([1, 2]);
});
