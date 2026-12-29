# AI Image Manager

[中文](README.md) · [Models](MODELS.md) · [Privacy and uninstall](PRIVACY.md) · [Build](BUILD.md)

A local Windows x64 gallery for browsing, comparing, culling, rating, keeping, deduplicating and archiving photos. The basic gallery works without accounts or model downloads. The optional CPU runtime supports reference matching and grouping.

## Download & first use

- **Ready out of the box (~5.2 MB, no ZIP needed):** Download only `AIImageManager-Public_0.1.0_x64-setup.exe` (~5.2 MB) from the Releases page for full local browsing, comparison, culling, rating, deduplication, and archiving — **no ZIP package is required**.
- **Optional offline AI:** Download `AIImageManager-Public_0.1.0_x64-AI.zip` (extract next to `aiimage-public.exe`) and supply your own authorized model weights only if you want optional local offline AI recognition, reference matching, and grouping. See [Models](MODELS.md).

1. Check the publisher, version and SHA-256 against `SHA256SUMS.txt` before running the per-user installer `AIImageManager-Public_0.1.0_x64-setup.exe`. This pre-release is unsigned. Windows may warn about an unknown publisher. Keep security protections enabled. The installer needs Internet access if WebView2 is missing.
2. Start with a backup copy in a new directory. Use first-level folders for people and an optional folder named 未命名 for unlabeled images. Leave the model path blank for basic use.
3. Preview the selected files before confirming a move, import or deletion. Back up before emptying the trash.
4. Recognized legacy libraries open for browsing only. Copy just the photos into an independent folder before organizing them. Marker detection cannot identify every old gallery. Avoid shared, nested or linked libraries.

## Limits

Version 0.1.0 is a pre-release. Automated checks on GitHub-hosted `windows-2025` (default runner identity) passed — covering Windows UI Automation, NSIS install/reinstall/uninstall with synthetic library preservation, and system-only `PATH` CPU AI runtime checks — while standard non-elevated user end-to-end verification has not yet been completed due to runner policy limits. Removing application data clears local state. The runtime does not supply recognition weights. Check separate licensing for each model. Review suggestions carefully, particularly for multiple faces, occlusions, side profiles and changes in style.

Original code and the [icon](app-icon.svg) by Clancey are [MIT licensed](LICENSE). See [desktop dependencies and sources](THIRD_PARTY.txt), [runtime notices](sidecar/THIRD_PARTY.txt) and [distribution notes](NOTICES.md).
