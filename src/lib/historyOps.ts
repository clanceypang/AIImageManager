import {
  opsRedo,
  opsRedoLatest,
  opsUndo,
  opsUndoLatest,
  type OpLogDto,
} from "@/lib/ipc";
import { refreshAll } from "./refreshAll";

/** Serialize undo/redo: holding Ctrl+Z or double-tapping must not run two
 * overlapping operations; the backend additionally validates the latest step
 * inside one protected write transaction. */
let historyBusy = false;

async function runExclusive(fn: () => Promise<string>): Promise<string> {
  if (historyBusy) return "上一步撤销/重做仍在进行中…";
  historyBusy = true;
  try {
    return await fn();
  } catch (e) {
    // A partial undo still changed some files/rows; refresh the views.
    refreshAll();
    throw e;
  } finally {
    historyBusy = false;
  }
}

/** Undo the single newest undoable step of the active library. The backend
 * picks and validates the step (never a 500-row UI scan). */
export async function undoLatestOp(): Promise<string> {
  return runExclusive(async () => {
    const res = await opsUndoLatest();
    refreshAll();
    return `已撤销：${res.summary}`;
  });
}

/** Redo the most recently undone step in strict reverse order. */
export async function redoLatestOp(): Promise<string> {
  return runExclusive(async () => {
    const res = await opsRedoLatest();
    refreshAll();
    return `已重做：${res.summary}`;
  });
}

/** Undo a specific (toast) operation; the backend refuses unless it is the
 * latest undoable step of the active library and still matches. */
export async function undoOp(op: OpLogDto): Promise<string> {
  return runExclusive(async () => {
    await opsUndo(op.id);
    refreshAll();
    return `已撤销：${op.summary}`;
  });
}

export async function redoOp(op: OpLogDto): Promise<string> {
  return runExclusive(async () => {
    await opsRedo(op.id);
    refreshAll();
    return `已重做：${op.summary}`;
  });
}
