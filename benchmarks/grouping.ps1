# Where Windows puts the processes of the engine (#61), for an administrator and for a person without those rights.
#
#   benchmarks/grouping.ps1 -Binary target/release/gunwale.exe -Bare target/debug/examples/bare.exe
#
# `bare.rs` is a window with an empty page: what Windows does with it too is not ours.
# Only for a computer that nobody uses: it makes an account, and takes it away again. For each of them:
#
#   parent   the process that started the engine. The Task Manager groups by it.
#   owner    the program that the engine itself names ("Work Unit" counters): the icon and the name of a row.
#   groups   what the Task Manager really shows, read through the accessibility interface.
param([Parameter(Mandatory)][string]$Binary, [Parameter(Mandatory)][string]$Bare)
$ErrorActionPreference = "Stop"
$Binary, $Bare = $Binary, $Bare | ForEach-Object { (Resolve-Path -LiteralPath $_).Path }
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes

function Get-Rows {
    $tool = Start-Process taskmgr -PassThru
    Start-Sleep -Seconds 12
    $root = [Windows.Automation.AutomationElement]::RootElement
    $here = [Windows.Automation.TreeScope]::Children
    $all = [Windows.Automation.Condition]::TrueCondition
    $walker = [Windows.Automation.TreeWalker]::ControlViewWalker
    foreach ($window in $root.FindAll($here, $all)) {
        if ($window.Current.Name -notmatch "Task Manager") { continue }
        foreach ($row in $window.FindAll([Windows.Automation.TreeScope]::Descendants, $all)) {
            if ($row.Current.Name -notmatch "gunwale|webview2|^bare") { continue }
            # The rows that hold it, up to the window.
            $path = @("$($row.Current.Name) [$($row.Current.LocalizedControlType)]")
            for ($up = $walker.GetParent($row); $up -and $up -ne $window; $up = $walker.GetParent($up)) {
                if ($up.Current.Name) { $path += "$($up.Current.Name) [$($up.Current.LocalizedControlType)]" }
            }
            $path -join " < "
        }
    }
    Stop-Process -Name taskmgr -Force -ErrorAction SilentlyContinue
}

function Show-Case([string]$Name, [string]$Program, [hashtable]$As) {
    $mark = "gunwale-group-" + [guid]::NewGuid().ToString("N")
    $folder = Join-Path $env:PUBLIC $mark
    New-Item -ItemType Directory -Path "$folder\config" | Out-Null
    '{"onboardingCompleted":true,"updates":{"autoCheck":false}}' | Set-Content -LiteralPath "$folder\config\config.json"
    icacls $folder /grant "*S-1-5-32-545:(OI)(CI)F" /q | Out-Null
    $copy = Join-Path $folder (Split-Path $Program -Leaf)
    Copy-Item -LiteralPath $Program -Destination $copy
    $started = Start-Process $copy -WorkingDirectory $folder -PassThru -Environment @{ MB_PROFILE_DIR = $folder } @As
    Start-Sleep -Seconds 25
    $all = @(Get-CimInstance Win32_Process)
    $engine = $all | Where-Object { $_.Name -eq "msedgewebview2.exe" -and $_.CommandLine -notmatch "--type=" } |
        Where-Object { $_.CommandLine -like "*$mark*" } | Select-Object -First 1
    $parent = $all | Where-Object { $_.ProcessId -eq $engine.ParentProcessId } | Select-Object -First 1
    $counters = Get-Counter "\Work Unit(*)\App Owner Process ID" -ErrorAction SilentlyContinue
    $owners = $counters.CounterSamples | Where-Object { $_.CookedValue -gt 0 } | ForEach-Object { [int]$_.CookedValue }
    $names = $owners | Sort-Object -Unique | ForEach-Object { $id = $_; ($all | Where-Object { $_.ProcessId -eq $id }).Name }
    "{0}: parent of the engine: {1}, owner that the engine names: {2} ({3} units)" -f $Name, $parent.Name, ($names -join ", "), @($owners).Count
    Get-Rows | ForEach-Object { "{0}: group or row: {1}" -f $Name, $_ }
    $all | Where-Object { $_.ProcessId -eq $started.Id -or $_.CommandLine -like "*$mark*" } |
        ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
    Start-Sleep -Seconds 2
    Remove-Item -LiteralPath $folder -Recurse -Force -ErrorAction SilentlyContinue
}

Show-Case "administrator" $Binary @{}
Show-Case "administrator, bare" $Bare @{}
$word = ConvertTo-SecureString ([guid]::NewGuid().ToString() + "aA1!") -AsPlainText -Force
New-LocalUser "gw-person" -Password $word | Out-Null
try {
    Add-LocalGroupMember -SID "S-1-5-32-545" -Member "gw-person" -ErrorAction SilentlyContinue
    $as = @{ Credential = [pscredential]::new("$env:COMPUTERNAME\gw-person", $word); LoadUserProfile = $true }
    Show-Case "person" $Binary $as
    Show-Case "person, bare" $Bare $as
} finally {
    Remove-LocalUser "gw-person"
}
