param([switch]$StandardUser, [switch]$Preflight)
# Only on a disposable, GitHub-hosted VM. Never run installation on a developer profile.
$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or $env:GITHUB_EVENT_NAME -ne 'workflow_dispatch') { throw 'Hosted test only' }

$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
$admin = [Security.Principal.WindowsPrincipal]::new($identity).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
if (!$StandardUser -and $admin) {
    # Use Windows' built-in Basic User level, with no alternate account.
    $levels = runas.exe /showtrustlevels
    $status = $LASTEXITCODE
    $available = [regex]::Matches(($levels -join ' '), '0[xX][0-9a-fA-F]+').Value
    Write-Host "Windows trust level query returned $status, available levels $available"
    if ($status -or !($available -match '^0x0*20000$')) { throw 'Basic User level unavailable' }
    $env:AIMP_CHECK_USER = $identity.User.Value
    $env:AIMP_CHECK_LOCAL = $env:LOCALAPPDATA
    $env:AIMP_CHECK_ROAMING = $env:APPDATA
    $env:AIMP_PHASE = if ($Preflight) { 'preflight' } else { 'test' }
    $state = Join-Path $env:LOCALAPPDATA ('.agent-tmp\' + [guid]::NewGuid())
    New-Item -ItemType Directory -Path $state -Force | Out-Null
    $env:AIMP_TEST_STATE = $state
    if ($PSScriptRoot -notmatch '^[A-Za-z]:[\\A-Za-z0-9_.-]+$') { throw 'Unexpected runner path' }
    $job = Start-Process -FilePath "$env:SystemRoot\System32\runas.exe" -ArgumentList ('/trustlevel:0x20000 "pwsh.exe -NoProfile -NonInteractive -File ' + $PSScriptRoot + '\basic-user.ps1"') -WindowStyle Hidden -PassThru
    if (!$job.WaitForExit(30000) -or $job.ExitCode -ne 0) { throw 'Unable to start the Windows Basic User check' }
    $timeout = if ($Preflight) { 45 } else { 900 }
    for ($i=0; $i -lt $timeout -and !(Test-Path "$state/result"); $i++) { Start-Sleep -Seconds 1 }
    if (Test-Path "$state/report") { Get-Content "$state/report" }
    if (!(Test-Path "$state/result") -or (Get-Content "$state/result" -Raw).Trim() -ne 'passed') { throw 'Basic User acceptance failed or timed out' }
    return
}
# Do not inherit the elevated parent console or print identity information.
function Invoke-CheckProcess([string]$Executable, [string[]]$Arguments, [string]$Line) {
    $si = [Diagnostics.ProcessStartInfo]::new($Executable)
    $si.UseShellExecute = $false
    $si.WorkingDirectory = $env:LOCALAPPDATA
    $si.CreateNoWindow = $false
    $si.RedirectStandardInput = $true
    $si.RedirectStandardOutput = $true
    $si.RedirectStandardError = $true
    foreach ($arg in $Arguments) { $si.ArgumentList.Add($arg) }
    try { $child = [Diagnostics.Process]::Start($si) }
    catch {
        $reason = $_.Exception.GetBaseException()
        throw "Cannot start $(Split-Path -Leaf $Executable) (Windows error $($reason.NativeErrorCode))"
    }
    try {
        $out = $child.StandardOutput.ReadToEndAsync()
        $err = $child.StandardError.ReadToEndAsync()
        if ($Line) { $child.StandardInput.WriteLine($Line) }
        $child.StandardInput.Close()
        if (!$child.WaitForExit(180000)) { throw 'Test command timed out' }
        if ($child.ExitCode -ne 0) {
            if ($Executable -like '*node.exe') { Write-Host $out.Result; Write-Host $err.Result }
            throw "Check process exited with $($child.ExitCode)"
        }
        $out.Result
    } finally { $child.Dispose() }
}
Write-Host "Starting account checks, elevated role $admin"
if ($Preflight) {
    $node = (Get-Command node.exe).Source
    $probe = Start-Process -FilePath $node -ArgumentList '--version' -WorkingDirectory $env:LOCALAPPDATA -WindowStyle Hidden -PassThru
    if (!$probe.WaitForExit(15000) -or $probe.ExitCode) { throw 'Node cannot run from the current profile' }
    Write-Host 'Standard account started Node from LocalAppData'
}
$groups = Invoke-CheckProcess "$env:SystemRoot\System32\whoami.exe" @('/groups','/fo','csv')
if ($admin -or !($groups -match 'S-1-16-8192"')) { throw 'Require a medium-integrity standard account' }
if ($StandardUser -and ($env:AIMP_CHECK_USER -ne $identity.User.Value -or $env:AIMP_CHECK_LOCAL -ne $env:LOCALAPPDATA -or $env:AIMP_CHECK_ROAMING -ne $env:APPDATA)) { throw 'Test user or profile changed' }
Write-Host 'Same user and profile, medium integrity, administrator role disabled'
if ($Preflight) {

    Invoke-CheckProcess (Get-Command node.exe).Source @('--version')
    if (!(Test-Path scripts/windows/check-ui.mjs)) { throw 'No access to testing scripts' }
    return
}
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
    $listener = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback,0)
    $listener.Start()
    $port = $listener.LocalEndpoint.Port
    $listener.Stop()
    $env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = "--remote-debugging-port=$port --remote-debugging-address=127.0.0.1 --disable-gpu --disable-backgrounding-occluded-windows"
    $proc = Start-Process -FilePath $app -WindowStyle Hidden -PassThru
    try {
        for ($attempt=0; $attempt -lt 30; ++$attempt) {
            $proc.Refresh()
            if ($proc.HasExited) { throw "Application startup failed with exit code $($proc.ExitCode)" }
            if ($proc.MainWindowHandle -and (Test-Path "$profile/app.db")) { break }
            Start-Sleep -Milliseconds 500
        }
        $owner = Invoke-CimMethod -InputObject (Get-CimInstance Win32_Process -Filter "ProcessId=$($proc.Id)") -MethodName GetOwnerSid
        if ($owner.Sid -ne $identity.User.Value) { throw 'Application has an unexpected owner' }
        $children = @(Get-CimInstance Win32_Process -Filter "ParentProcessId=$($proc.Id) AND Name='msedgewebview2.exe'")
        $requested = @($children | Where-Object { $_.CommandLine -like "*--remote-debugging-port=$port*" })
        Write-Host "Window $([bool]$proc.MainWindowHandle), profile $(Test-Path "$profile/app.db"), WebView2 children $($children.Count), debug flag $($requested.Count)"
        Invoke-CheckProcess (Get-Command node.exe).Source @((Resolve-Path scripts/windows/check-ui.mjs).Path, $port, $fresh, $legacy, $stage)
        if ($proc.HasExited) { throw "Application stopped unexpectedly with exit code $($proc.ExitCode)" }
        if ((Get-FixtureDigest) -ne $before) { throw 'Fixture or other profile changed' }
    } finally {
        if (!$proc.HasExited) {
            $proc.Refresh()
            $null = $proc.CloseMainWindow()
            if (!$proc.WaitForExit(12000)) { throw 'App did not close cleanly' }
        }
        Remove-Item Env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS
    }
}
try {
    # Keep the decoy WebView profile restricted to the tested app process.
    Remove-Item Env:WEBVIEW2_USER_DATA_FOLDER
    Invoke-SetupCheck "$dir/setup.exe"
    if (!(Test-Path $app)) { throw 'No current-user install' }
    if (Test-Path "$dest/ai_public_runtime") { throw 'Unexpected bundled runtime' }
    $env:WEBVIEW2_USER_DATA_FOLDER = $otherProfile
    Invoke-GalleryCheck 'first'
    Remove-Item Env:WEBVIEW2_USER_DATA_FOLDER
    Invoke-SetupCheck "$dir/setup.exe"
    if (!(Test-Path "$profile/app.db")) { throw 'Reinstall erased profile' }
    Expand-Archive -LiteralPath "$dir/runtime.zip" -DestinationPath $dest
    $runtime = Join-Path $dest 'ai_public_runtime'
    $forbidden = Get-ChildItem $runtime -Recurse -File | Where-Object {
        $_.Name -match '^(msvc[p,r]|vcruntime|concrt|vcomp|vccorlib|vcamp|ucrtbase|api-ms-win-crt-).*\.dll$|\.(onnx|pt|npz|npy|jpg|png|pkl|db|sqlite)$'
    }
    if ($forbidden) { throw 'Unexpected data or VC runtime in ZIP' }
    $savedPath = $env:Path
    try {
        $env:Path = "$env:SystemRoot\System32;$env:SystemRoot"
        $result = Invoke-CheckProcess "$runtime/ai_public_runtime.exe" @() '{"id":1,"cmd":"runtime_check"}' | ConvertFrom-Json
        if (!$result.ok -or $result.data.square -ne 9 -or $result.data.clusters -ne 2) { throw 'CPU runtime self-test failed' }
        Write-Host 'CPU runtime passed with system-only PATH'
    } finally { $env:Path = $savedPath }
    $env:WEBVIEW2_USER_DATA_FOLDER = $otherProfile
    Invoke-GalleryCheck 'again'
    Remove-Item Env:WEBVIEW2_USER_DATA_FOLDER
    Invoke-SetupCheck "$dest/uninstall.exe"
    for ($i=0; $i -lt 60 -and (Test-Path $app); $i++) { Start-Sleep -Seconds 1 }
    if ((Test-Path $app) -or !(Test-Path "$profile/app.db") -or (Get-FixtureDigest) -ne $before) { throw 'Uninstall preservation check failed' }
    Write-Host 'NSIS install, same-version reinstall and uninstall preserved external synthetic data and other profile.'
} finally { $otherLock.Dispose() }
