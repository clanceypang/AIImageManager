import { describe, expect, it, vi } from "vitest";
import { renderToStaticMarkup } from "react-dom/server";
import type { AiCalibration, AiModelsInfo, AiModelView, AiSwitchState } from "@/lib/ipc";

vi.mock("@/lib/ipc", () => ({}));
vi.mock("@/components/ConfirmDialog", () => ({ requestConfirm: vi.fn().mockResolvedValue(true) }));

import { ModelManagerView, type ModelManagerViewProps } from "./ModelManager";
import {
  formatModelBytes,
  isSwitchRunning,
  modelKindLabel,
  referenceStateLabel,
  shortFingerprint,
  switchPercent,
  switchStateLabel,
} from "./modelManagerUtils";
import CalibrationPanel, {
  CALIBRATION_DATA_GAP_NOTE,
  CALIBRATION_UPGRADE_GATE_NOTE,
} from "@/features/ai/CalibrationPanel";

function baseModel(over: Partial<AiModelView> = {}): AiModelView {
  return {
    id: "arcface-default",
    name: "ArcFace 人脸识别（内置默认）",
    kind: "arcface",
    preprocess_version: "arcface-crop112-m020-v1",
    embed_dim: 512,
    fingerprint: "a".repeat(64),
    fingerprint_short: "aaaaaaaaaaaa",
    builtin: true,
    source: "builtin",
    ready: true,
    active: true,
    total_size: 174_383_860 + 44_584_381,
    files: [
      { role: "embed", path: "insight_w600k_r50.onnx", exists: true, size: 174_383_860, sha256: "b".repeat(64) },
      { role: "detector", path: "face_detect_best_s.onnx", exists: true, size: 44_584_381, sha256: "c".repeat(64) },
    ],
    reference: {
      state: "ready",
      usable: true,
      message: null,
      images: 5,
      chars: 2,
      created_at: 1_700_000_000,
    },
    ...over,
  };
}

function ccipModel(over: Partial<AiModelView> = {}): AiModelView {
  return baseModel({
    id: "ccip-test",
    name: "CCIP 整图特征",
    kind: "ccip",
    preprocess_version: "ccip-384-clip-v1",
    embed_dim: 768,
    fingerprint: "d".repeat(64),
    fingerprint_short: "dddddddddddd",
    builtin: false,
    source: "imported",
    active: false,
    total_size: 150_248_245,
    files: [{ role: "embed", path: "weights/ccip_feat.onnx", exists: true, size: 150_248_245, sha256: "e".repeat(64) }],
    reference: { state: "missing", usable: false, message: "参照库尚未构建", images: 0, chars: 0, created_at: 0 },
    license: "test-only",
    version: "1.0",
    notes: "synthetic package",
    ...over,
  });
}

function baseInfo(over: Partial<AiModelsInfo> = {}): AiModelsInfo {
  const builtin = baseModel({ active: false });
  const ccip = ccipModel({ active: true });
  return {
    models: [builtin, ccip],
    active_id: "ccip-test",
    previous_id: "arcface-default",
    previous: builtin,
    switch: null,
    supported_kinds: ["arcface", "ccip", "dinov2"],
    supported_preprocess: ["arcface-crop112-m020-v1", "ccip-384-clip-v1", "dinov2-224-imagenet-v1"],
    ...over,
  };
}

function renderView(over: Partial<ModelManagerViewProps> = {}) {
  const props: ModelManagerViewProps = {
    info: baseInfo(),
    loading: false,
    working: false,
    switching: false,
    error: null,
    notice: null,
    pathInput: "",
    switchState: null,
    evalLoadingId: null,
    evalResult: null,
    onPathChange: () => {},
    onImport: () => {},
    onSwitch: () => {},
    onRestorePrevious: () => {},
    onDelete: () => {},
    onEvaluate: () => {},
    onRefresh: () => {},
    ...over,
  };
  return renderToStaticMarkup(<ModelManagerView {...props} />).replace(/<!-- -->/g, "");
}

const calibration: AiCalibration = {
  total: 12,
  chars: 3,
  top1: 0.75,
  top3: 1,
  per_char: [],
  curve: [],
  model_id: "ccip-test",
  model_name: "CCIP 整图特征",
  model_kind: "ccip",
  model_fingerprint: "d".repeat(64),
  model_embed_dim: 768,
};

describe("ModelManager helpers", () => {
  it("formats kinds, reference states, sizes, fingerprints and progress", () => {
    expect(modelKindLabel("arcface")).toContain("ArcFace");
    expect(modelKindLabel("ccip")).toContain("CCIP");
    expect(modelKindLabel("dinov2")).toContain("DINOv2");
    expect(modelKindLabel("other")).toBe("other");
    expect(referenceStateLabel("ready")).toBe("已就绪");
    expect(referenceStateLabel("missing")).toBe("未构建");
    expect(referenceStateLabel("stale", true)).toContain("旧参照仍可用");
    expect(shortFingerprint("0123456789abcdef")).toBe("0123456789ab");
    expect(shortFingerprint("")).toBe("—");
    expect(formatModelBytes(512)).toBe("512 B");
    expect(formatModelBytes(2048)).toBe("2.0 KB");
    expect(formatModelBytes(5 * 1024 * 1024)).toBe("5.0 MB");
    expect(isSwitchRunning({ state: "preparing" })).toBe(true);
    expect(isSwitchRunning({ state: "rebuilding" })).toBe(true);
    expect(isSwitchRunning({ state: "failed" })).toBe(false);
    expect(switchPercent({ state: "rebuilding", done: 3, total: 10, percent: 30 })).toBe(30);
    expect(switchPercent({ state: "rebuilding", done: 1, total: 4 })).toBe(25);
    expect(switchPercent(null)).toBe(0);
    expect(switchStateLabel("rebuilding")).toContain("重建");
    expect(switchStateLabel("failed")).toContain("保留原模型");
  });
});

describe("ModelManagerView", () => {
  it("shows active model identity, reference status, available models and actions", () => {
    const html = renderView({
      notice: "已导入模型包：CCIP 整图特征",
      evalResult: {
        modelId: "ccip-test",
        data: calibration,
      },
    });
    expect(html).toContain("AI 模型管理");
    expect(html).toContain('data-active-model="true"');
    expect(html).toContain('data-model-id="ccip-test"');
    expect(html).toContain("CCIP 整图特征");
    expect(html).toContain("768 维");
    expect(html).toContain("ccip-384-clip-v1");
    expect(html).toContain("dddddddddddd");
    expect(html).toContain("已就绪");
    expect(html).toContain("2 人 / 5 张特征");
    expect(html).toContain('data-model-action="evaluate"');
    expect(html).toContain('data-model-action="switch"');
    expect(html).toContain('data-model-action="delete"');
    expect(html).toContain("切换到此模型");
    expect(html).toContain("当前使用");
    expect(html).toContain('data-model-action="restore-previous"');
    expect(html).toContain("恢复上一模型（ArcFace 人脸识别（内置默认））");
    expect(html).toContain("导入本地模型包");
    expect(html).toContain("model-package.json");
    expect(html).toContain("只读评估结果：CCIP 整图特征");
    expect(html).toContain("Top-1 75.0%");
    expect(html).toContain("不自动应用阈值");
    expect(html).toContain("错认率不升、混组率不升");
    expect(html).toContain("数据缺口");
    expect(html).toContain("保留 ArcFace 默认模型");
    expect(html).toContain("data-model-notice");
    // Active model delete button is disabled; built-in has no delete button.
    const builtinItem = html.slice(html.indexOf('data-model-item-id="arcface-default"'), html.indexOf('data-model-item-id="ccip-test"'));
    expect(builtinItem).not.toContain('data-model-action="delete"');
    const activeItem = html.slice(html.indexOf('data-model-item-id="ccip-test"'));
    expect(activeItem).toContain('data-model-action="delete" disabled=""');
  });

  it("shows background rebuild progress with phase/counts/percent and errors", () => {
    const sw: AiSwitchState = {
      state: "rebuilding",
      phase: "重建参照",
      target_id: "arcface-default",
      target_name: "ArcFace 人脸识别（内置默认）",
      from_name: "CCIP 整图特征",
      done: 3,
      total: 10,
      percent: 30,
    };
    const html = renderView({
      info: baseInfo({
        active_id: "ccip-test",
        models: [baseModel({ active: false }), ccipModel({ active: true })],
        switch: sw,
      }),
      switching: true,
      switchState: sw,
      error: "模型切换/重建进行中",
    });
    expect(html).toContain('data-switch-state="rebuilding"');
    expect(html).toContain("后台重建参照中");
    expect(html).toContain("重建参照");
    expect(html).toContain("3 / 10（30%）");
    expect(html).toContain("width:30.0%");
    expect(html).toContain("模型切换/重建进行中");
    expect(html).toContain("切换到此模型");
  });

  it("shows failed switch error while keeping the previous active model usable", () => {
    const sw: AiSwitchState = {
      state: "failed",
      phase: "failed",
      target_id: "ccip-test",
      target_name: "CCIP 整图特征",
      from_name: "ArcFace 人脸识别（内置默认）",
      error: "参照库重建失败：发布参照文件失败",
    };
    const html = renderView({
      info: baseInfo({
        active_id: "arcface-default",
        previous_id: "ccip-test",
        previous: ccipModel(),
        models: [baseModel({ active: true }), ccipModel({ active: false, ready: false })],
        switch: sw,
      }),
      switchState: sw,
    });
    expect(html).toContain('data-model-id="arcface-default"');
    expect(html).toContain("切换失败（已保留原模型）");
    expect(html).toContain('data-model-switch-error');
    expect(html).toContain("发布参照文件失败");
    expect(html).toContain("文件未就绪");
    // failed switch is not shown as running
    expect(html).not.toContain("data-model-switch-bar");
  });
});

describe("CalibrationPanel active model and data gap notes", () => {
  it("explains current model, read-only evaluation, upgrade gate and data gap before running", () => {
    const html = renderToStaticMarkup(<CalibrationPanel calibration={null} />).replace(/<!-- -->/g, "");
    expect(html).toContain("按当前激活模型");
    expect(html).toContain(CALIBRATION_UPGRADE_GATE_NOTE);
    expect(html).toContain(CALIBRATION_DATA_GAP_NOTE);
    expect(html).toContain("保留 ArcFace 默认模型");
    expect(html).toContain("不会自动应用");
  });

  it("displays the active model metadata alongside calibration results", () => {
    const html = renderToStaticMarkup(<CalibrationPanel calibration={calibration} />).replace(/<!-- -->/g, "");
    expect(html).toContain("CCIP 整图特征");
    expect(html).toContain("ccip · 768 维");
    expect(html).toContain("dddddddddddd");
    expect(html).toContain("只读，不移动图片、不切换模型、不自动应用阈值");
    expect(html).toContain("至少提高 5 个百分点");
    expect(html).toContain("缺少可合法使用的隔离国漫标注集");
    expect(html).toContain("Top-1 准确率");
    expect(html).toContain("75.0%");
  });
});
