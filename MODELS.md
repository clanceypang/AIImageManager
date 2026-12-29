# 可选 AI · Optional models

基础图库、手动挑选与浏览无需 AI。公开版不附带业务模型，不自动获取权重。应用的 MIT 许可仅覆盖原创软件。第三方权重、训练数据、转换版本各有条款。无合法授权时请继续使用基础图库。

## 系统要求 / System requirements

运行组件使用系统提供的 Microsoft Visual C++ v14 x64 运行库，ZIP 不分发 VC DLL，也不会自动安装。如果缺失或版本过旧，请从[微软官方下载页](https://learn.microsoft.com/en-us/cpp/windows/latest-supported-vc-redist)手动选择最新 x64 版本，安装后重启应用。不要单独下载 DLL。

The CPU runtime requires the Microsoft Visual C++ v14 x64 Redistributable. Install or update it manually from the [official Microsoft download page](https://learn.microsoft.com/en-us/cpp/windows/latest-supported-vc-redist) if missing. The ZIP does not ship these Microsoft runtime DLLs.

## 手动配置

1. 从本项目对应版本发行页获取 Windows x64 AI 运行组件 ZIP。核对 SHA-256，关闭应用。将 ZIP 内整个 `ai_public_runtime` 目录放在 `aiimage-public.exe` 旁，保留 `_internal` 和声明文件。不要将来路不明的可执行文件放入这里。
2. 用你有权使用的 ONNX 文件配置模型。默认人脸适配器需要一个独立绝对路径目录，在设置的模型目录选择它。目录直接包含 `face_detect_best_s.onnx` 和 `insight_w600k_r50.onnx`。文件名仅为接口约定，改名无法保证兼容。运行组件不提供这些文件。
3. 其他模型通过设置中的模型管理导入本地目录或 ZIP。根目录放 `model-package.json`。清单版本 `schema_version` 为 1，字段包括唯一 `id`、`name`、`kind`、`preprocess_version`、`embed_dim` 和 `files`。每个文件指定 `role`（embed 或 detector）、相对 `path`、实际字节 `size` 和 `sha256`。详情见 src-tauri/src/core/ai_models.rs。通过路径、大小、哈希和形状检查不能证明来源可信或识别有效。只导入可信来源，切换后按界面提示建立参照。

| 适配器 | 输入与输出 | 权重说明 |
| --- | --- | --- |
| arcface | arcface-crop112-m020-v1，112×112，512 维，另需 640 检测器 | [InsightFace 条款](https://github.com/deepinsight/insightface/blob/master/python-package/docs/model_zoo.md)将官方预训练模型限制于非商业研究，手动下载同样受限。普通用途和商用应另行取得明确授权。现有检测器上游权属未核清，不提供下载。 |
| ccip | ccip-384-clip-v1，384×384，768 维 | 特定 ONNX 版本与 OpenRAIL 具体条款未核实，不提供下载。 |
| dinov2 | dinov2-224-imagenet-v1，224×224，384 维 | [Meta DINOv2 Small 原权重](https://huggingface.co/facebook/dinov2-small/tree/main)标为 Apache-2.0。自行核对条款并手动获取，需另行导出并验证符合接口的 ONNX。原始文件不能直接导入，未验证第三方转换包。 |

缺少组件或权重时 AI 显示不可用，人物封面按完整图片显示。模型状态检查不等于准确率验证。人物可能错认，移动文件前请逐一确认。卸下组件时先关闭程序，只移除你自己安装的组件目录，保留照片与外部模型。

**English.** Install the matching optional CPU runtime by extracting the entire `ai_public_runtime/` directory next to the public app executable. No weights are included or downloaded automatically. Use an authorized local pair of detector and encoder files in Settings or import a trusted package with the manifest above. InsightFace pretrained models are for non-commercial research only. Detector provenance and exact CCIP terms are unresolved. The linked DINOv2 Small weights require separate ONNX conversion and validation. Verify model rights, dimensions and results before use.
