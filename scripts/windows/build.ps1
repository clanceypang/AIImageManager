# Optional fallback when draft assets cannot be read by a read-only Actions token.
$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted') { throw 'Use the hosted workflow' }
$PSNativeCommandUseErrorActionPreference = $true
$dir = (New-Item -ItemType Directory -Path .agent-tmp/packages).FullName
$env:RUSTFLAGS = "--remap-path-prefix=$PWD=. --remap-path-prefix=$HOME=/build"
npm.cmd install --prefix .agent-tmp/tools --no-audit --no-fund pnpm@10.34.10
$env:Path = "$PWD\.agent-tmp\tools\node_modules\.bin;$env:Path"
pnpm.cmd install --frozen-lockfile
pnpm.cmd tauri build --bundles nsis -- --locked
Copy-Item src-tauri/target/release/bundle/nsis/*-setup.exe "$dir/setup.exe"
python -m venv .agent-tmp/venv
$python = '.agent-tmp/venv/Scripts/python.exe'
& $python -m pip install -r sidecar/requirements-build.txt
& $python -m PyInstaller --distpath .agent-tmp/runtime --workpath .agent-tmp/build sidecar/ai_sidecar.spec
$runtime = (Resolve-Path .agent-tmp/runtime/ai_public_runtime).Path
Copy-Item LICENSE "$runtime/LICENSE.txt"
Copy-Item sidecar/THIRD_PARTY.txt,MODELS.md,PRIVACY.md,sidecar/requirements-build.txt $runtime
[IO.Compression.ZipFile]::CreateFromDirectory($runtime, "$dir/runtime.zip", 'Optimal', $true)
Get-FileHash "$dir/setup.exe","$dir/runtime.zip" | ForEach-Object { Write-Host $_.Hash }
