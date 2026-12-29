# -*- mode: python ; coding: utf-8 -*-
from PyInstaller.utils.hooks import collect_all

datas = []
binaries = []
hiddenimports = []
tmp_ret = collect_all('onnxruntime', include_py_files=False, filter_submodules=lambda m: not m.startswith(('onnxruntime.quantization', 'onnxruntime.transformers', 'onnxruntime.tools', 'onnxruntime.datasets')))
datas += tmp_ret[0]; binaries += tmp_ret[1]; hiddenimports += tmp_ret[2]
tmp_ret = collect_all('sklearn', include_py_files=False, filter_submodules=lambda m: '.tests' not in m and '.datasets' not in m)
datas += tmp_ret[0]; binaries += tmp_ret[1]; hiddenimports += tmp_ret[2]
# Sibling module imported by main.py; listed explicitly so both the packaged
# exe and source launches resolve it.
hiddenimports.append('conservative_groups')


a = Analysis(
    ['ai_sidecar/main.py'],
    pathex=[],
    binaries=binaries,
    datas=datas,
    hiddenimports=hiddenimports,
    hookspath=[],
    hooksconfig={},
    runtime_hooks=[],
    excludes=[],
    noarchive=False,
    optimize=0,
)
# Neither model weights nor third-party demo/training datasets belong in the runtime.
def runtime_file(entry):
    path = "/" + entry[0].replace(chr(92), "/").lower()
    return not ("/datasets/" in path or "/tests/" in path or
                path.endswith((".lib", ".onnx", ".jpg", ".jpeg", ".png", ".npz", ".npy", ".csv", ".pkl", ".db")))

a.datas = [x for x in a.datas if runtime_file(x)]
a.pure = [x for x in a.pure if ".tests." not in x[0]]
# Microsoft redistributables are installed by the user at system level.
def non_vc(entry):
    filename = entry[0].replace(chr(92), "/").rsplit("/", 1)[-1].lower()
    return not (filename.endswith(".dll") and filename.startswith(
        ("msvcp", "msvcr", "vcruntime", "concrt", "vcomp", "vccorlib", "vcamp", "ucrtbase", "api-ms-win-crt-")))

import sys
sys.path.insert(0, SPECPATH)
from windows_runtime import system_runtime
a.binaries = list(system_runtime(a.binaries, workpath))
a.datas = [x for x in a.datas if non_vc(x)]
# Replace the wheel-only .libs preloader via the distributor initialization slot.
from pathlib import Path
module = "sklearn._distributor_init"
assert sum(n == module for n, _, _ in a.pure) == 1
a.pure = [(n, str(Path(SPECPATH) / "system_vc.py") if n == module else p, kind)
          for n, p, kind in a.pure]
pyz = PYZ(a.pure)

exe = EXE(
    pyz,
    a.scripts,
    [],
    exclude_binaries=True,
    name='ai_public_runtime',
    debug=False,
    bootloader_ignore_signals=False,
    strip=False,
    upx=False,
    console=True,
    disable_windowed_traceback=False,
    argv_emulation=False,
    target_arch=None,
    codesign_identity=None,
    entitlements_file=None,
)
coll = COLLECT(
    exe,
    a.binaries,
    a.datas,
    strip=False,
    upx=False,
    upx_exclude=[],
    name='ai_public_runtime',
)
