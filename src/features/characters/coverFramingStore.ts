import { create } from "zustand";
import { getSetting, setSetting, setupState } from "@/lib/ipc";
import {
  FRAMING_SETTINGS_PREFIX,
  framingSettingsKey,
  parseFramingMap,
  sanitizeFraming,
  serializeFramingMap,
  type StoredFraming,
} from "./coverFraming";

/**
 * Per-library manual cover framing persisted through the existing `settings`
 * table via `get_setting` / `set_setting` (zero new migrations / IPC).
 *
 * Key: `characters.cover_framing.v1:root-<active_root_id>`; value: JSON map of
 * character name -> framing bound to the cover content hash. Switching the
 * active library resets this store and loads another root's key on demand.
 * Missing or corrupt values silently fall back to the safe contain default.
 */

let loadEpoch = 0;
let inflight: { epoch: number; promise: Promise<void> } | null = null;
let writeChain: Promise<void> = Promise.resolve();

function enqueueWrite(key: string, snapshot: Record<string, StoredFraming>): Promise<void> {
  const payload = serializeFramingMap(snapshot);
  const run = writeChain.catch(() => {}).then(() => setSetting(key, payload));
  writeChain = run;
  return run;
}

interface CoverFramingState {
  rootKey: string | null;
  entries: Record<string, StoredFraming>;
  loaded: boolean;
  loading: boolean;
  error: string | null;
  ensureLoaded: () => Promise<void>;
  reset: () => void;
  save: (name: string, framing: StoredFraming) => Promise<void>;
  clear: (name: string) => Promise<void>;
  move: (oldName: string, newName: string) => Promise<void>;
  drop: (name: string) => Promise<void>;
}

export const useCoverFramingStore = create<CoverFramingState>((set, get) => {
  const persist = async (
    previous: Record<string, StoredFraming>,
    next: Record<string, StoredFraming>,
  ): Promise<void> => {
    const { rootKey } = get();
    set({ entries: next, error: null });
    if (!rootKey || rootKey === "none") return;
    if (rootKey === "unavailable") {
      const message = "构图设置暂不可用，当前仅本次会话生效";
      set({ entries: previous, error: message });
      throw new Error(message);
    }
    try {
      await enqueueWrite(FRAMING_SETTINGS_PREFIX + rootKey, next);
    } catch (e) {
      // Roll back only if the store still belongs to the same library.
      if (get().rootKey === rootKey) {
        set({ entries: previous, error: String(e) });
      }
      throw e;
    }
  };

  return {
    rootKey: null,
    entries: {},
    loaded: false,
    loading: false,
    error: null,

    ensureLoaded: () => {
      if (get().loaded) return Promise.resolve();
      if (inflight && inflight.epoch === loadEpoch) return inflight.promise;
      const myEpoch = loadEpoch;
      const promise: Promise<void> = (async () => {
        set({ loading: true, error: null });
        try {
          const setup = await setupState();
          if (myEpoch !== loadEpoch) return;
          const rootId = setup?.active_root_id ?? null;
          const rootKey = rootId == null ? "none" : `root-${rootId}`;
          let raw: string | null = null;
          let readError: string | null = null;
          try {
            raw = await getSetting(framingSettingsKey(rootId));
          } catch (e) {
            readError = String(e);
          }
          if (myEpoch !== loadEpoch) return;
          set({
            rootKey,
            entries: readError ? {} : parseFramingMap(raw),
            loaded: true,
            loading: false,
            error: readError,
          });
        } catch (e) {
          if (myEpoch !== loadEpoch) return;
          // IPC missing / non-Tauri test environment: stay in safe contain mode.
          set({
            rootKey: "unavailable",
            entries: {},
            loaded: true,
            loading: false,
            error: String(e),
          });
        } finally {
          if (inflight?.epoch === myEpoch) inflight = null;
        }
      })();
      inflight = { epoch: myEpoch, promise };
      return promise;
    },

    reset: () => {
      loadEpoch++;
      inflight = null;
      set({
        rootKey: null,
        entries: {},
        loaded: false,
        loading: false,
        error: null,
      });
    },

    save: async (name, framing) => {
      if (!name) throw new Error("人物名称为空");
      const clean = sanitizeFraming(framing);
      if (!clean) throw new Error("构图设置无效");
      await get().ensureLoaded();
      const previous = get().entries;
      const next = { ...previous, [name]: clean };
      await persist(previous, next);
    },

    clear: async (name) => {
      await get().ensureLoaded();
      const previous = get().entries;
      if (!(name in previous)) return;
      const next = { ...previous };
      delete next[name];
      await persist(previous, next);
    },

    move: async (oldName, newName) => {
      if (!oldName || !newName || oldName === newName) return;
      await get().ensureLoaded();
      const previous = get().entries;
      if (!(oldName in previous)) return;
      const next = { ...previous, [newName]: previous[oldName] };
      delete next[oldName];
      await persist(previous, next);
    },

    drop: async (name) => {
      await get().ensureLoaded();
      const previous = get().entries;
      if (!(name in previous)) return;
      const next = { ...previous };
      delete next[name];
      await persist(previous, next);
    },
  };
});
