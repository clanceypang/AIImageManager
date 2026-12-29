import { describe, expect, it, vi } from "vitest";
import { renderToStaticMarkup } from "react-dom/server";

vi.mock("@/lib/ipc", () => ({
  aiReferenceStatus: vi.fn(),
  aiStatus: vi.fn(),
  jobCancel: vi.fn(),
  thumbUrl: (hash: string, size: number) => `http://thumb.localhost/${hash}_${size}.jpg`,
}));

import { ReferencePanelBody, type ReferenceBuildOutcome } from "./ReferencePanel";
import {
  decodeCodeLabel,
  formatReferenceFormat,
  formatRelativeTime,
} from "./referenceMeta";
import type { AiStatus, ReferenceStatus } from "@/lib/ipc";

const FIXED_NOW_MS = 1_800_000_000_000;
const FIXED_NOW_SEC = Math.floor(FIXED_NOW_MS / 1000);

function baseAiStatus(over: Partial<AiStatus> = {}): AiStatus {
  return {
    available: true,
    python: "python",
    models: "E:/models",
    reason: null,
    model_version: "w600k_r50-f32-v2",
    model_files: [
      {
        role: "detect",
        label: "人脸检测模型",
        filename: "face_detect_best_s.onnx",
        exists: true,
        size: 12_345_678,
      },
      {
        role: "embed",
        label: "人脸识别模型",
        filename: "insight_w600k_r50.onnx",
        exists: true,
        size: 174_000_000,
      },
    ],
    ...over,
  };
}

function baseRefStatus(over: Partial<ReferenceStatus> = {}): ReferenceStatus {
  return {
    state: "ready",
    action: "none",
    message: null,
    usable: true,
    total: 189,
    affected: 0,
    examples: [],
    images: 2726,
    chars: 182,
    skipped: 23,
    created_at: FIXED_NOW_SEC - 3 * 86400,
    planned_images: 2802,
    classified_images: 5236,
    manifest_model_version: "w600k_r50-f32-v2",
    current_model_version: "w600k_r50-f32-v2",
    reference_file_exists: true,
    reference_file_size: 5_637_884,
    reference_format: "incremental",
    decode_failed_count: 0,
    decode_failed_examples: [],
    ...over,
  };
}

function renderPanel({
  privacy = false,
  info,
  aiInfo = baseAiStatus(),
  problem = "",
  outcome = null,
}: {
  info?: ReferenceStatus;
  aiInfo?: AiStatus;
  problem?: string;
  outcome?: ReferenceBuildOutcome | null;
  privacy?: boolean;
}) {
  return renderToStaticMarkup(
    <ReferencePanelBody
      privacy={privacy}
      info={info}
      aiInfo={aiInfo}
      problem={problem}
      outcome={outcome}
      active={null}
      loading={false}
      running={false}
      job={null}
      onRefresh={() => {}}
      onRun={() => {}}
      onCancelJob={() => {}}
      onNavigate={() => {}}
      nowMs={FIXED_NOW_MS}
    />,
  ).replace(/<!-- -->/g, "");
}

describe("referenceMeta helpers", () => {
  it("formats relative durations accurately across ranges", () => {
    expect(formatRelativeTime(0, FIXED_NOW_MS)).toBe("尚未构建");
    expect(formatRelativeTime(FIXED_NOW_SEC - 15, FIXED_NOW_MS)).toBe("刚刚");
    expect(formatRelativeTime(FIXED_NOW_SEC - 5 * 60, FIXED_NOW_MS)).toBe("5 分钟前");
    expect(formatRelativeTime(FIXED_NOW_SEC - 4 * 3600, FIXED_NOW_MS)).toBe("4 小时前");
    expect(formatRelativeTime(FIXED_NOW_SEC - 3 * 86400, FIXED_NOW_MS)).toBe("3 天前");
    expect(formatRelativeTime(FIXED_NOW_SEC - 65 * 86400, FIXED_NOW_MS)).toBe("约 2 个月前");
    expect(formatRelativeTime(FIXED_NOW_SEC - 400 * 86400, FIXED_NOW_MS)).toBe("约 1 年前");
  });

  it("maps decode error codes and formats to readable labels", () => {
    expect(decodeCodeLabel("IMAGE_TOO_LARGE")).toBe("超尺寸/超体积");
    expect(decodeCodeLabel("IMAGE_MISSING")).toBe("文件缺失");
    expect(decodeCodeLabel("IMAGE_DECODE_ERROR")).toBe("读取/解码损坏");
    expect(formatReferenceFormat("incremental")).toBe("增量格式 (v3)");
    expect(formatReferenceFormat("legacy")).toBe("旧版格式 (v2)");
    expect(formatReferenceFormat("none")).toBe("无文件");
  });
});

describe("ReferencePanelBody states", () => {
  it("shows only a cover, name and two counts per card, including a confirmed zero", () => {
    const html = renderPanel({ info: baseRefStatus({ details_available: true, people: [
      { name: "完整", cover_hash: "abc", library: 30, same_sample: true, snapshot: { used: 21, skipped: 3, failed: 1 } },
      { name: "无脸", library: 2, same_sample: true, snapshot: { used: 0, skipped: 2, failed: 0 } },
    ] }) });
    expect(html).toContain("http://thumb.localhost/abc_320.jpg");
    expect(html).toContain('loading="lazy"');
    expect(html).toContain('aria-label="暂无封面"');
    expect(html).toContain("当前图库 <b>30 张</b>");
    expect(html).toContain("生效用图 <b>21 张</b>");
    expect(html).toContain("生效用图 <b>0 张</b>");
    expect(html).not.toMatch(/role="table"|未纳入|构建跳过|未检出人脸 2/);
  });

  it("separates unknown from zero and retains only confirmed snapshot counts on stale cards", () => {
    const html = renderPanel({ info: baseRefStatus({ state: "stale", details_available: true, people: [
      { name: "已变", library: 1, same_sample: false, snapshot: { used: 20, skipped: 4, failed: null } },
      { name: "新增", library: 7, same_sample: false, snapshot: null },
      { name: "已移除", library: 0, same_sample: false, snapshot: { used: 3, skipped: null, failed: null } },
    ] }) });
    expect(html).toContain("生效用图 <b>20 张</b>");
    expect(html).toContain("生效用图 <b>—</b>");
    expect(html).toContain("当前图库 <b>0 张</b>");
    expect(html).toContain("生效用图 <b>3 张</b>");
    expect(html).toContain("仍在使用旧参照");
    expect(html).not.toContain("生效用图 <b>0 张</b>");
  });

  it("limits DOM rows and omits names, private paths and search in privacy mode", () => {
    const info = baseRefStatus({ people: Array.from({ length: 6000 }, (_, i) => ({
      name: "Private" + i, cover_hash: "private-cover", library: 30, same_sample: null, snapshot: null,
    })), reference_format: "legacy", examples: ["Private0"], affected: 1 });
    const html = renderPanel({ info });
    expect(html.match(/data-ref-person/g)).toHaveLength(24);
    expect(html).toContain("旧版清单没有可核对的逐人记录");
    expect(html).toContain("生效用图 <b>—</b>");
    const hidden = renderPanel({ info, privacy: true });
    expect(hidden).not.toMatch(/Private|private-cover|E:\/models|搜索人物/);
    expect(hidden).toContain("隐私模式已隐藏逐人明细");
  });

  it("renders relative time, library sample scale, model files and stale usable badge", () => {
    const html = renderPanel({
      info: baseRefStatus({
        state: "stale",
        action: "rebuild",
        usable: true,
        affected: 7,
        examples: ["Alpha", "Beta"],
        reference_format: "legacy",
        message: "旧版参照库已过期，首次更新需核对全部人物样本",
      }),
    });
    expect(html).toContain("3 天前");
    expect(html).toContain("data-ref-stale-usable");
    expect(html).toContain("旧参照仍可用于识图");
    expect(html).toContain("参考 182 位人物");
    expect(html).toContain("有效特征 2,726 条");
    expect(html).toContain("旧版格式 (v2)");
    expect(html).toContain("已归类 189 位人物");
    expect(html).toContain("预计抽样 2,802 张");
    expect(html).toContain("5,236 张归类图");
    expect(html).toContain("w600k_r50-f32-v2");
    expect(html).toContain("face_detect_best_s.onnx");
    expect(html).toContain("insight_w600k_r50.onnx");
  });

  it("renders missing state with explicit unbuilt placeholder and model readiness", () => {
    const html = renderPanel({
      info: baseRefStatus({
        state: "missing",
        action: "build",
        usable: false,
        message: "参照库尚未构建",
        created_at: 0,
        chars: 0,
        images: 0,
        skipped: 0,
        reference_file_exists: false,
        reference_file_size: 0,
        reference_format: "none",
        manifest_model_version: null,
      }),
    });
    expect(html).toContain("尚未构建");
    expect(html).toContain("暂无已构建的参照文件");
    expect(html).toContain("模型就绪");
    expect(html).toContain("预计抽样 2,802 张");
  });

  it("highlights model version mismatch when old manifest version differs", () => {
    const html = renderPanel({
      info: baseRefStatus({
        state: "stale",
        action: "rebuild",
        usable: false,
        manifest_model_version: "w600k_r50-f32-v1",
        current_model_version: "w600k_r50-f32-v2",
        message: "参照库模型版本或模型文件已变化",
      }),
    });
    expect(html).toContain("版本不一致：旧参照为 w600k_r50-f32-v1，当前运行 w600k_r50-f32-v2");
  });

  it("shows prominent failure alert preserving old reference reassurance on build error", () => {
    const html = renderPanel({
      info: baseRefStatus({
        state: "stale",
        action: "update",
        usable: true,
        affected: 1,
        examples: ["Alpha"],
      }),
      outcome: {
        ok: false,
        message: "大面积样本读取失败（5/10 张），未替换原有参照库",
        decodeFailedCount: 0,
        decodeFailedExamples: [],
      },
    });
    expect(html).toContain("data-ref-error-card");
    expect(html).toContain("人物参照更新失败");
    expect(html).toContain("大面积样本读取失败");
    expect(html).toContain("原有参照未被替换");
    expect(html).toContain("3 天前");
  });

  it("shows warning card with expandable decode failure details on tolerated build", () => {
    const html = renderPanel({
      info: baseRefStatus({
        state: "ready",
        decode_failed_count: 1,
        decode_failed_examples: [
          {
            id: 42,
            filename: "broken.jpg",
            code: "IMAGE_DECODE_ERROR",
            reason: "图片读取或解码失败",
          },
        ],
      }),
      outcome: {
        ok: true,
        message: "已更新 189 个人物 · 2790 条特征",
        warning: "已容错跳过 1 张无法读取样本",
        decodeFailedCount: 1,
        decodeFailedExamples: [
          {
            id: 42,
            filename: "broken.jpg",
            code: "IMAGE_DECODE_ERROR",
            reason: "图片读取或解码失败",
          },
        ],
      },
    });
    expect(html).toContain("data-ref-warning-card");
    expect(html).toContain("容错跳过 1 张无法读取样本");
    expect(html).toContain("broken.jpg");
    expect(html).toContain("读取/解码损坏");
  });
});
