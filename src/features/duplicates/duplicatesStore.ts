import { create } from "zustand";
import {
  dupsDetect,
  dupsList,
  dupsProcess,
  dupsSetIgnored,
  dupsSetKeeper,
  opsUndo,
  trashAssets,
  trashRestore,
  type DupGroup,
  type DupRunDto,
} from "@/lib/ipc";

interface DuplicatesState {
  groups: DupGroup[];
  run: DupRunDto | null;
  kind: "exact" | "near";
  threshold: number;
  selectedGroupIds: number[];
  loading: boolean;
  error: string | null;
  lastRun: { groups: number; assets: number } | null;
  /** Run id for which the default "select all groups" was already applied. */
  initializedRunId: number | null;
  toast: { message: string; opId: string | null; kind?: "ops" | "trash" } | null;
  /** Result of the most recent detection (e.g. zero groups completed). */
  notice: string | null;
  reset: () => void;
  setKind: (k: "exact" | "near") => void;
  setThreshold: (n: number) => void;
  detect: () => Promise<void>;
  load: () => Promise<void>;
  setKeeper: (groupId: number, assetId: number) => Promise<void>;
  setIgnored: (groupId: number, ignored: boolean) => Promise<void>;
  toggleGroup: (groupId: number) => void;
  selectAllGroups: () => void;
  invertGroupSelection: () => void;
  clearGroupSelection: () => void;
  trashAsset: (assetId: number) => Promise<void>;
  processSelected: () => Promise<void>;
  processAll: () => Promise<void>;
  undoLast: () => Promise<void>;
  dismissToast: () => void;
  clearError: () => void;
}

/** Monotonic guard: late detection/load responses after a library switch or a
 * newer request are discarded. */
let dupSeq = 0;

export const useDuplicatesStore = create<DuplicatesState>((set, get) => ({
  groups: [],
  run: null,
  kind: "exact",
  threshold: 6,
  selectedGroupIds: [],
  loading: false,
  error: null,
  lastRun: null,
  initializedRunId: null,
  toast: null,
  notice: null,

  reset: () => {
    dupSeq++;
    set({
      groups: [],
      run: null,
      selectedGroupIds: [],
      loading: false,
      error: null,
      lastRun: null,
      initializedRunId: null,
      toast: null,
      notice: null,
    });
  },

  setKind: (kind) => set({ kind, notice: null }),
  setThreshold: (threshold) => set({ threshold }),

  detect: async () => {
    const { kind, threshold } = get();
    const seq = ++dupSeq;
    set({ loading: true, error: null, selectedGroupIds: [], notice: null });
    try {
      const res = await dupsDetect(kind, kind === "near" ? threshold : undefined);
      if (seq !== dupSeq) return;
      set({
        lastRun: { groups: res.group_count, assets: res.asset_count },
        notice:
          res.group_count === 0
            ? "检测完成：未发现重复组，旧结果已清空"
            : null,
      });
      await get().load();
      if (seq === dupSeq) set({ loading: false });
    } catch (e) {
      if (seq === dupSeq) set({ error: String(e), loading: false });
    }
  },

  load: async () => {
    const seq = dupSeq;
    try {
      const res = await dupsList();
      if (seq !== dupSeq) return;
      const runId = res.run?.id ?? null;
      const ids = new Set(res.groups.map((g) => g.id));
      let selected = get().selectedGroupIds.filter((id) => ids.has(id));
      const isNewRun = get().initializedRunId !== runId;
      if (isNewRun) {
        // Default-select all groups once per new detection run only; after
        // that, an intentionally cleared/partial selection is preserved
        // across ignore/process/undo refreshes.
        selected = res.groups.map((g) => g.id);
      }
      set({
        groups: res.groups,
        run: res.run,
        selectedGroupIds: selected,
        initializedRunId: runId,
      });
    } catch (e) {
      if (seq === dupSeq) set({ error: String(e) });
    }
  },

  setKeeper: async (groupId, assetId) => {
    try {
      await dupsSetKeeper(groupId, assetId);
      set({
        groups: get().groups.map((g) =>
          g.id === groupId
            ? {
                ...g,
                keeper_asset_id: assetId,
                assets: g.assets.map((a) => ({
                  ...a,
                  is_keeper: a.asset_id === assetId,
                })),
              }
            : g,
        ),
      });
    } catch (e) {
      set({ error: String(e) });
    }
  },

  setIgnored: async (groupId, ignored) => {
    try {
      await dupsSetIgnored(groupId, ignored);
      await get().load();
    } catch (e) {
      set({ error: String(e) });
    }
  },

  toggleGroup: (groupId) => {
    const cur = get().selectedGroupIds;
    set({
      selectedGroupIds: cur.includes(groupId)
        ? cur.filter((id) => id !== groupId)
        : [...cur, groupId],
    });
  },

  selectAllGroups: () => set({ selectedGroupIds: get().groups.map((g) => g.id) }),
  invertGroupSelection: () => {
    const cur = new Set(get().selectedGroupIds);
    set({
      selectedGroupIds: get()
        .groups.filter((g) => !g.stale && !cur.has(g.id))
        .map((g) => g.id),
    });
  },
  clearGroupSelection: () => set({ selectedGroupIds: [] }),

  trashAsset: async (assetId) => {
    set({ loading: true, error: null });
    try {
      const opId = await trashAssets([assetId]);
      set({
        loading: false,
        toast: { message: "已将 1 张图片移入回收站", opId, kind: "trash" },
      });
      await get().load();
    } catch (e) {
      set({ error: String(e), loading: false });
    }
  },

  processSelected: async () => {
    const { groups, selectedGroupIds } = get();
    const fresh = new Set(groups.filter((g) => !g.stale).map((g) => g.id));
    const ids = selectedGroupIds.filter((id) => fresh.has(id));
    if (ids.length === 0) {
      if (groups.some((g) => g.stale)) {
        set({ error: "所选重复组已过期（成员内容或位置已变化），请重新检测后再处理" });
      }
      return;
    }
    await runProcess(ids, set, get);
  },

  processAll: async () => {
    const { groups } = get();
    const ids = groups.filter((g) => !g.stale).map((g) => g.id);
    if (ids.length === 0) {
      if (groups.some((g) => g.stale)) {
        set({ error: "存在已过期的重复组，请重新检测后再处理" });
      }
      return;
    }
    await runProcess(ids, set, get);
  },

  undoLast: async () => {
    const { toast } = get();
    if (!toast?.opId) return;
    set({ loading: true, error: null });
    try {
      if (toast.kind === "trash") {
        await trashRestore(toast.opId);
      } else {
        await opsUndo(toast.opId);
      }
      set({ loading: false, toast: null });
      await get().load();
    } catch (e) {
      set({ error: String(e), loading: false });
    }
  },

  dismissToast: () => set({ toast: null }),
  clearError: () => set({ error: null }),
}));

async function runProcess(
  ids: number[],
  set: (partial: Partial<DuplicatesState>) => void,
  get: () => DuplicatesState,
) {
  set({ loading: true, error: null });
  try {
    const res = await dupsProcess(ids);
    const extra = res.messages && res.messages.length > 0 ? `；${res.messages.join("；")}` : "";
    set({
      loading: false,
      error: null,
      toast: {
        message:
          res.recycled > 0
            ? `已回收 ${res.recycled} 张到回收站${
                res.skipped ? `（跳过 ${res.skipped}）` : ""
              }${extra}`
            : `未自动清理任何图片${res.skipped ? `（保留 ${res.skipped} 张）` : ""}${extra}`,
        opId: res.op_id || null,
      },
    });
    await get().load();
    set({ lastRun: null });
  } catch (e) {
    set({ error: String(e), loading: false });
  }
}
