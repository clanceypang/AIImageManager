# 构建和验证 · Build and verify

Use a Windows x64 developer shell with Visual Studio C++ Build Tools, Windows SDK, Rust MSVC (1.87 or newer), Node 22+, pnpm 10.34.10 and WebView2. Optional runtime builds use 64-bit Python 3.11. Start at the root of a new checkout. Only use synthetic test libraries. Install the Microsoft Visual C++ v14 x64 Redistributable separately if necessary.

## Desktop

```powershell
pnpm.cmd install --frozen-lockfile
pnpm.cmd typecheck
pnpm.cmd exec eslint src
pnpm.cmd exec vitest run --dir src
$env:RUSTFLAGS = "--remap-path-prefix=$PWD=. --remap-path-prefix=$HOME=/build"
cargo test --locked --manifest-path src-tauri/Cargo.toml
pnpm.cmd tauri build --bundles nsis -- --locked
```

The installer is under the Cargo target directory in `release/bundle/nsis`. Use build paths without spaces for the example Rust flags. Remap any additional toolchain or dependency roots, then inspect the unpacked installer for path leaks. The project icon is generated from app-icon.svg with the Tauri icon command. Only icon.ico and icon.png are used.

## Optional AI runtime

```powershell
py -3.11 -m venv .agent-tmp/venv
$python = ".agent-tmp/venv/Scripts/python.exe"
& $python -m pip install -r sidecar/requirements-build.txt
& $python -m unittest discover -s sidecar/ai_sidecar
& $python -m PyInstaller --clean --distpath .agent-tmp/runtime --workpath .agent-tmp/pybuild sidecar/ai_sidecar.spec
```

Prepare the distribution directory `ai_public_runtime` with LICENSE (as LICENSE.txt), MODELS.md, PRIVACY.md, sidecar/THIRD_PARTY.txt and sidecar/requirements-build.txt. Preserve the top-level directory in the ZIP. Do not include models or sample datasets. Verify notices, DLL rights and the entire ZIP before distributing. Keep the pinned NumPy 2.4.6 wheel. The packaging step redirects its two unsigned extension copies to the standard system MSVCP140 import and checks both import tables. Re-audit if the wheel changes. For a smoke test, place the compiled public_runtime integration-test executable beside the extracted runtime directory and run it with `--ignored --test-threads=1`. The opt-in large-image tests accept synthetic paths in AIMP_TEST_PNG (16384 × 11040) and AIMP_TEST_JPEG (10240 × 17664).

## Release checks

Use a disposable Windows VM. Verify the unsigned warning, per-user installation, missing and present WebView2, a separate profile and process, no-model browsing, optional runtime detection, write rejection on a marked test root, normal editing on a separate copy, upgrade and both uninstall choices. Check that the external image tree and any other app profiles remain intact. Review the matching dependency inventory, metadata and hashes for each version. Never publish the build workspace or temporary evidence.

