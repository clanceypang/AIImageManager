import { describe, expect, it } from "vitest";
import type { AiIdentifyResult } from "@/lib/ipc";
import {
  decodeFailureText,
  emptyClusterIssues,
  identifyErrorText,
  identifyOutcome,
  mergeDecodeFailures,
  mergeIdList,
  splitIdentifyCandidates,
  summarizeIdentifyResults,
} from "./aiStatus";

function result(over: Partial<AiIdentifyResult> = {}): AiIdentifyResult {
  return {
    id: 1,
    face: true,
    candidates: [{ char: "Alice", score: 0.9 }],
    ...over,
  };
}

describe("identify outcome classification", () => {
  it("distinguishes sidecar read/decode errors from true no-face even when face is false", () => {
    const error = result({
      id: 7,
      face: false,
      status: "error",
      candidates: [],
      error: { code: "DECOMPRESSION_BOMB", message: "图片过大" },
    });
    expect(identifyOutcome(error)).toBe("error");
    expect(identifyErrorText(error)).toBe("DECOMPRESSION_BOMB：图片过大");

    const noFace = result({ id: 8, face: false, status: "no_face", candidates: [] });
    expect(identifyOutcome(noFace)).toBe("no_face");

    const ok = result({ id: 9, status: "ok" });
    expect(identifyOutcome(ok)).toBe("ok");
  });

  it("keeps legacy results without status/error compatible", () => {
    expect(identifyOutcome(result({ face: true }))).toBe("ok");
    expect(identifyOutcome(result({ face: false, candidates: [] }))).toBe(
      "no_face",
    );
    expect(
      identifyOutcome(result({ status: "error", face: false, error: "decode failed" })),
    ).toBe("error");
    expect(
      identifyErrorText(result({ status: "error", face: false, error: "decode failed" })),
    ).toBe("decode failed");
    expect(
      identifyErrorText(result({ status: "error", face: false, error: null })),
    ).toContain("不等同于无人脸");
  });

  it("summarizes decode failures, true no-face, low-score and zero-candidate ok separately", () => {
    const summary = summarizeIdentifyResults([
      result({ id: 1, status: "error", face: false, candidates: [] }),
      result({ id: 2, status: "no_face", face: false, candidates: [] }),
      result({ id: 3, face: false, candidates: [] }), // legacy no-face
      result({ id: 4, status: "ok", face: true, candidates: [] }),
      result({ id: 5, status: "ok", face: true }),
      result({
        id: 6,
        status: "ok",
        face: true,
        candidates: [{ char: "Bob", score: 0.31 }],
      }),
    ]);
    expect(summary).toEqual({
      total: 6,
      ok: 3,
      actionable: 1,
      lowScore: 1,
      noFace: 2,
      error: 1,
      zeroCandidates: 1,
    });
  });

  it("splits candidates by 0.45 review floor and 0.70/0.08 high-confidence gate", () => {
    const hi = splitIdentifyCandidates([
      { char: "Alice", score: 0.82 },
      { char: "Bob", score: 0.61 },
      { char: "Carol", score: 0.32 },
    ]);
    expect(hi.usable.map((c) => c.char)).toEqual(["Alice", "Bob"]);
    expect(hi.low.map((c) => c.char)).toEqual(["Carol"]);
    expect(hi.highConfidence).toBe(true);

    const mid = splitIdentifyCandidates([
      { char: "Alice", score: 0.62 },
      { char: "Bob", score: 0.41 },
    ]);
    expect(mid.usable.map((c) => c.char)).toEqual(["Alice"]);
    expect(mid.low.map((c) => c.char)).toEqual(["Bob"]);
    expect(mid.highConfidence).toBe(false);

    const low = splitIdentifyCandidates([{ char: "Alice", score: 0.44 }]);
    expect(low.usable).toEqual([]);
    expect(low.low).toHaveLength(1);
    expect(low.highConfidence).toBe(false);
  });
});

describe("batch status merging", () => {
  it("dedupes ids and decode failures across batches", () => {
    expect(mergeIdList([1, 2], [2, 3])).toEqual([1, 2, 3]);
    expect(mergeIdList([1], undefined)).toEqual([1]);
    const merged = mergeDecodeFailures(
      [{ id: 1, code: "A", reason: "bad" }],
      [
        { id: 1, code: "A", reason: "bad" },
        { id: 2, code: "B", reason: "too big" },
      ],
    );
    expect(merged).toHaveLength(2);
    expect(decodeFailureText(merged[1])).toBe("#2 B · too big");
    expect(decodeFailureText({ id: 3 })).toBe("#3 读取或解码失败");
    expect(emptyClusterIssues()).toEqual({
      noFace: [],
      decodeFailed: [],
      doubtful: [],
      reported: false,
    });
  });
});
