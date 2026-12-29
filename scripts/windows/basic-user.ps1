# This entry point is called only by the disposable hosted workflow.
$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or $env:GITHUB_EVENT_NAME -ne 'workflow_dispatch') { throw 'Hosted test only' }
$state = $env:AIMP_TEST_STATE
$phase = $env:AIMP_PHASE
if (!$state -or $phase -notin @('preflight','test')) { throw 'Missing test context' }
Set-Location (Join-Path $PSScriptRoot '../..')
$result = 'failed'
try {
    & ./scripts/windows/verify.ps1 -StandardUser -Preflight:($phase -eq 'preflight') *>&1 | ForEach-Object {
        if ("$_" -match '^(Starting account|Same user|Installed WebView2|Window |CDP |Installed UI|Passed |CPU runtime|NSIS install|v\d+\.)') {
            Add-Content -LiteralPath "$state/report" -Value "$_"
        }
    }
    $result = 'passed'
} catch {
    $line = $_.InvocationInfo.ScriptLineNumber
    Add-Content -LiteralPath "$state/report" -Value "Verification failed at line $line ($($_.CategoryInfo.Category))"
} finally {
    Set-Content -LiteralPath "$state/result" -Value $result
}
