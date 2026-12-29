# Only on a disposable, GitHub-hosted VM. Never run installation on a developer profile.
$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or $env:GITHUB_EVENT_NAME -ne 'workflow_dispatch') { throw 'Hosted test only' }

$dir = (Resolve-Path .agent-tmp/packages).Path
$dest = Join-Path $env:LOCALAPPDATA 'AIImageManager Public'
$app = Join-Path $dest 'aiimage-public.exe'
$synthetic = Join-Path $env:RUNNER_TEMP ([guid]::NewGuid())
$profile = Join-Path $env:APPDATA 'com.clanceypang.aiimagemanager.public'
$otherId = 'com.'+'aiimage.'+'manager'
$otherProfile = Join-Path $env:APPDATA $otherId
if ((Test-Path $dest) -or (Test-Path $profile) -or (Test-Path $otherProfile)) { throw 'Profile already in use' }
$fresh = Join-Path $synthetic 'fresh'
$legacy = Join-Path $synthetic 'marked'
$marker = Join-Path $legacy '_docs'
New-Item -Path $fresh,$marker,$otherProfile -ItemType Directory -Force | Out-Null
$sentinel = Join-Path $otherProfile 'sentinel.txt'
Set-Content -LiteralPath $sentinel -Value 'other profile'
Set-Content -LiteralPath (Join-Path $marker 'test.txt') -Value 'unchanged'
Add-Type -AssemblyName System.Drawing
foreach ($root in @($fresh,$legacy)) {
    $image = [Drawing.Bitmap]::new(64,48)
    $image.SetPixel(2,3,[Drawing.Color]::Coral)
    $image.Save((Join-Path $root 'sample.png'),[Drawing.Imaging.ImageFormat]::Png)
    $image.Dispose()
}
function Get-FixtureDigest {
    ((Get-ChildItem $synthetic,$otherProfile -Recurse -File | Sort-Object FullName | ForEach-Object {
        $_.FullName + (Get-FileHash -LiteralPath $_.FullName).Hash
    }) -join '|')
}
$before = Get-FixtureDigest
$otherLock = [Threading.Mutex]::new($true, "$otherId-sim")
[Environment]::SetEnvironmentVariable(('AI'+'IMAGE_DATA_DIR'),$otherProfile,'Process')
$env:WEBVIEW2_USER_DATA_FOLDER = $otherProfile
function Invoke-SetupCheck([string]$file) {
    $proc = Start-Process -FilePath $file -ArgumentList '/S' -WindowStyle Hidden -PassThru
    if (!$proc.WaitForExit(240000) -or $proc.ExitCode -ne 0) { throw 'NSIS failed or timed out' }
}
function Invoke-GalleryCheck([string]$stage) {
    $runtimeVersion = @(
        foreach ($hive in @('HKLM:\SOFTWARE\WOW6432Node','HKCU:\SOFTWARE','HKLM:\SOFTWARE')) {
            Get-ItemPropertyValue "$hive\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}" -Name pv -ErrorAction SilentlyContinue
        }
    ) | Where-Object { $_ -match '^\d+[.]\d+[.]\d+[.]\d+$' -and $_ -ne '0.0.0.0' }
    if (!$runtimeVersion) { throw 'Missing WebView2 registration after setup' }
    Write-Host "Installed WebView2 $runtimeVersion"
    $proc = Start-Process -FilePath $app -WindowStyle Hidden -PassThru
    try {
        powershell.exe -NoProfile -NonInteractive -File scripts/windows/inspect-ui.ps1 -AppPid $proc.Id -Stage $stage
        if ($LASTEXITCODE -ne 0 -or $proc.HasExited) { throw 'Installed interface verification failed' }
        if (!(Test-Path "$profile/app.db")) { throw 'Missing isolated database' }
        if ((Get-FixtureDigest) -ne $before) { throw 'Fixture or other profile changed' }
    } finally {
        if (!$proc.HasExited) {
            $proc.Refresh()
            $null = $proc.CloseMainWindow()
            if (!$proc.WaitForExit(15000)) { throw 'Application did not close' }
        }
    }
}
function Test-Database([string]$phase) {
    python scripts/windows/fixture.py $phase $legacy
    if ($LASTEXITCODE) { throw 'Database check failed' }
}
try {
    # Keep the decoy WebView profile restricted to the tested app process.
    Remove-Item Env:WEBVIEW2_USER_DATA_FOLDER
    Invoke-SetupCheck "$dir/setup.exe"
    if (!(Test-Path $app)) { throw 'No current-user install' }
    if (Test-Path "$dest/ai_public_runtime") { throw 'Unexpected bundled runtime' }
    $env:WEBVIEW2_USER_DATA_FOLDER = $otherProfile
    Invoke-GalleryCheck 'first'
    Test-Database 'seed'
    Remove-Item Env:WEBVIEW2_USER_DATA_FOLDER
    Invoke-SetupCheck "$dir/setup.exe"
    if (!(Test-Path "$profile/app.db")) { throw 'Reinstall erased profile' }
    Test-Database reinstall
    Expand-Archive -LiteralPath "$dir/runtime.zip" -DestinationPath $dest
    $runtime = Join-Path $dest 'ai_public_runtime'
    $forbidden = Get-ChildItem $runtime -Recurse -File | Where-Object {
        $_.Name -match '^(msvc[pr]|vcruntime|concrt|vcomp|vccorlib|vcamp|ucrtbase|api-ms-win-|ext-ms-win-).*\.dll$|\.(onnx|pt|npz|npy|jpg|png|pkl|db|sqlite)$'
    }
    if ($forbidden) { throw 'Unexpected data or VC runtime in ZIP' }
    $savedPath = $env:Path
    try {
        $env:Path = "$env:SystemRoot\System32;$env:SystemRoot"
        $result = '{"id":1,"cmd":"runtime_check"}' | & "$runtime/ai_public_runtime.exe"  | ConvertFrom-Json
        if (!$result.ok -or $result.data.square -ne 9 -or $result.data.clusters -ne 2) { throw 'CPU runtime self-test failed' }
        Write-Host 'CPU runtime passed with system-only PATH'
    } finally { $env:Path = $savedPath }
    $env:WEBVIEW2_USER_DATA_FOLDER = $otherProfile
    Invoke-GalleryCheck 'again'
    Remove-Item Env:WEBVIEW2_USER_DATA_FOLDER
    Test-Database reopened
    Invoke-SetupCheck "$dest/uninstall.exe"
    for ($i=0; $i -lt 60 -and (Test-Path $app); $i++) { Start-Sleep -Seconds 1 }
    if ((Test-Path $app) -or !(Test-Path "$profile/app.db") -or (Get-FixtureDigest) -ne $before) { throw 'Uninstall preservation check failed' }
    Test-Database uninstall
    Write-Host 'NSIS install, same-version reinstall and uninstall preserved external synthetic data and other profile.'
} finally { $otherLock.Dispose() }
