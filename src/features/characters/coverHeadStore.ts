import { create } from "zustand";
import { coverHeadBox, type CoverHeadBoxResult } from "@/lib/ipc";

/**
 * In-memory automatic cover head framing store (supplement S1).
 *
 * Geometry-only results are fetched lazily by visible `CoverImage`s through a
 * shared queue capped at `AUTO_HEAD_MAX_CONCURRENT` in-flight requests. Keys
 * include both character name and cover hash, so cover replacement / rename
 * never reuses an old box. Negative results (no face, multiple faces, low
 * confidence, missing model, IPC error) are cached in memory too, preventing
 * repeated detector spawns; `reset()` (library switch) bumps the epoch and
 * clears everything so late responses from the previous library are dropped.
 * Nothing is persisted here: no manual framing entry is ever touched.
 */

export const AUTO_HEAD_MAX_CONCURRENT = 2;
export const AUTO_HEAD_MAX_CACHE = 512;

export interface AutoHeadEntry {
  status: "ready" | "error";
  result: CoverHeadBoxResult | null;
  error?: string;
}

export function autoHeadKey(name: string, hash: string): string {
  return `${name}\u0000${hash}`;
}

interface QueueItem {
  key: string;
  name: string;
  hash: string;
  epoch: number;
  token: string;
}

interface AutoHeadState {
  generation: number;
  results: Record<string, AutoHeadEntry>;
  request: (name: string, hash: string) => void;
  reset: () => void;
}

let epoch = 0;
let active = 0;
let queue: QueueItem[] = [];
const queued = new Set<string>();

function commit(key: string, entry: AutoHeadEntry) {
  const current = useCoverHeadStore.getState().results;
  const next: Record<string, AutoHeadEntry> = { ...current, [key]: entry };
  const keys = Object.keys(next);
  if (keys.length > AUTO_HEAD_MAX_CACHE) {
    for (const old of keys.slice(0, keys.length - AUTO_HEAD_MAX_CACHE)) {
      delete next[old];
    }
  }
  useCoverHeadStore.setState({ results: next });
}

function pump() {
  while (active < AUTO_HEAD_MAX_CONCURRENT && queue.length > 0) {
    const item = queue.shift()!;
    if (item.epoch !== epoch) {
      queued.delete(item.token);
      continue;
    }
    active++;
    void (async () => {
      try {
        const res = await coverHeadBox(item.name, item.hash);
        if (item.epoch === epoch) {
          if (res && typeof res === "object") {
            commit(item.key, { status: "ready", result: res });
          } else {
            commit(item.key, {
              status: "error",
              result: null,
              error: "invalid_result",
            });
          }
        }
      } catch (e) {
        if (item.epoch === epoch) {
          commit(item.key, { status: "error", result: null, error: String(e) });
        }
      } finally {
        queued.delete(item.token);
        active--;
        pump();
      }
    })();
  }
}

export const useCoverHeadStore = create<AutoHeadState>((set, get) => ({
  generation: 0,
  results: {},

  request: (name, hash) => {
    if (!name || !hash) return;
    const key = autoHeadKey(name, hash);
    if (get().results[key]) return;
    const token = `${epoch}|${key}`;
    if (queued.has(token)) return;
    queued.add(token);
    queue.push({ key, name, hash, epoch, token });
    pump();
  },

  reset: () => {
    epoch++;
    queue = [];
    queued.clear();
    // In-flight requests still count against concurrency until they settle,
    // but their results are dropped because the epoch no longer matches.
    set({ generation: get().generation + 1, results: {} });
  },
}));
