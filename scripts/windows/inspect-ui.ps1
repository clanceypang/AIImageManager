# Windows PowerShell provides the desktop UI Automation assemblies.
param([int]$AppPid, [string]$Stage)
$ErrorActionPreference = 'Stop'
if ($env:RUNNER_ENVIRONMENT -ne 'github-hosted') { throw 'Disposable VM only' }
Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes,WindowsBase,System.Drawing
if (!$AppPid) {
    if (![Windows.Automation.AutomationElement]::RootElement) { throw 'UI Automation unavailable' }
    Write-Output 'Windows desktop accessibility API is available'
    return
}
$app = Get-Process -Id $AppPid
if ($app.ProcessName -ne 'aiimage-public') { throw 'Unexpected app' }
$timer = [Diagnostics.Stopwatch]::StartNew()
$found = $false
$hasControl = $false
do {
    Start-Sleep -Milliseconds 800
    $app.Refresh()
    if ($app.HasExited) { throw 'Application stopped' }
    if (!$app.MainWindowHandle) { continue }
    try {
        $root = [Windows.Automation.AutomationElement]::FromHandle($app.MainWindowHandle)
        $nodes = $root.FindAll([Windows.Automation.TreeScope]::Descendants,[Windows.Automation.Condition]::TrueCondition)
        foreach ($node in $nodes) {
            $info = $node.Current
            if ($info.IsOffscreen -or $info.BoundingRectangle.Width -lt 2 -or $info.BoundingRectangle.Height -lt 2) { continue }
            if ($info.ControlType -eq [Windows.Automation.ControlType]::Button -and $info.IsEnabled -and $info.Name -match '选择图库|收藏|设置|筛选|扫描|导入|保存|对比') { $hasControl = $true }
            if ($Stage -eq 'first' -and $info.Name -match '欢迎使用 AI 图管家|选择图库文件夹并扫描|基础图库无需模型') { $found = $true }
            if ($Stage -eq 'again' -and $info.Name -match '当前图库只读|发现旧版管理记录') { $found = $true }
        }
    } catch [Windows.Automation.ElementNotAvailableException] { continue }
    if ($found -and $hasControl) {
        Write-Output "UIA verified $Stage page content and visible enabled controls"
        exit 0
    }
} while ($timer.Elapsed.TotalSeconds -lt 45)
throw "Expected visible app content $Stage (text=$found, controls=$hasControl, nodes=$($nodes.Count))"
