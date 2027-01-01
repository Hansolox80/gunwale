# What the browser takes with no tab open: its processes, by kind, and its memory, on Windows.
#
#   benchmarks/idle.ps1 -Binary target/release/gunwale.exe [-Rounds 3] [-Wait 30] [-Most 6]
#
# Each round starts the program with a clean profile that already saw the welcome page, waits $Wait
# seconds with the New Tab page open and nobody using it, and reads the whole process tree:
#
#   RAM            private working set: in RAM, and shared with nobody (what the Task Manager shows)
#   private bytes  what the processes asked for, also when Windows has moved it to the disk
#   working sets   RAM with what they share. Adding these up counts a shared page once for each process,
#                  so the sum is far more than the browser takes. Some programs show it anyway.
#
# One view of WebView2 needs six processes, also in an empty program: the browser of the engine, its crash
# handler, the graphics card, the network, the storage and the page. More than $Most is an error: something
# of ours stays without need.
param(
    [Parameter(Mandatory)][string]$Binary,
    [int]$Rounds = 3,
    [int]$Wait = 30,
    [int]$Most = 6
)
$ErrorActionPreference = "Stop"
$Binary = (Resolve-Path -LiteralPath $Binary).Path

# The engine names the profile in the command line of its processes. That finds them also where they don't
# hang under the browser: Windows starts them through the Explorer for an administrator without questions.
function Get-Tree([int]$Root, [string]$Mark) {
    $all = @(Get-CimInstance Win32_Process | Where-Object { $_.Name -ne "conhost.exe" })
    $ids = @($Root) + @($all | Where-Object { $_.CommandLine -like "*$Mark*" } | ForEach-Object { $_.ProcessId })
    do {
        $more = @($all | Where-Object { $ids -contains $_.ParentProcessId -and $ids -notcontains $_.ProcessId })
        $ids += @($more | ForEach-Object { $_.ProcessId })
    } while ($more.Count -gt 0)
    $all | Where-Object { $ids -contains $_.ProcessId }
}

function Get-Kind($Process, [int]$Root) {
    if ($Process.ProcessId -eq $Root) { return "own" }
    if ($Process.CommandLine -match '--utility-sub-type=(\w+)') { return $Matches[1] }
    if ($Process.CommandLine -match '--type=([\w-]+)') { return $Matches[1] }
    if ($Process.Name -eq "msedgewebview2.exe") { return "browser" }
    $Process.Name
}

function Get-Median($Values) {
    $sorted = @($Values | Sort-Object)
    $sorted[[math]::Floor($sorted.Count / 2)]
}

$results = foreach ($round in 1..$Rounds) {
    $mark = "gunwale-idle-" + [guid]::NewGuid().ToString("N")
    $home_ = Join-Path ([IO.Path]::GetTempPath()) $mark
    New-Item -ItemType Directory -Path "$home_\config" | Out-Null
    '{"onboardingCompleted":true,"updates":{"autoCheck":false}}' | Set-Content -LiteralPath "$home_\config\config.json"
    $env:MB_PROFILE_DIR = $home_
    $started = Start-Process -FilePath $Binary -PassThru
    # The first start on a slow computer can take longer than $Wait: without a page yet, it waits once more.
    foreach ($try in 1..6) {
        Start-Sleep -Seconds $Wait
        if ($started.HasExited) { throw "the browser ended with code $($started.ExitCode)" }
        $tree = @(Get-Tree $started.Id $mark)
        if ($tree | Where-Object { (Get-Kind $_ $started.Id) -eq "renderer" }) { break }
        "round {0}  no page after {1} s" -f $round, ($try * $Wait) | Out-Host
    }
    $sets = @{}
    Get-CimInstance Win32_PerfFormattedData_PerfProc_Process | ForEach-Object { $sets[[int]$_.IDProcess] = $_ }
    $rows = $tree | ForEach-Object {
        [pscustomobject]@{
            kind    = Get-Kind $_ $started.Id
            ram     = $sets[[int]$_.ProcessId].WorkingSetPrivate / 1MB
            private = $sets[[int]$_.ProcessId].PrivateBytes / 1MB
            working = $sets[[int]$_.ProcessId].WorkingSet / 1MB
        }
    }
    foreach ($row in $rows | Sort-Object kind) {
        "round {0}  {1,-18} RAM {2,6:N1} MB  private bytes {3,6:N1} MB  working set {4,6:N1} MB" -f `
            $round, $row.kind, $row.ram, $row.private, $row.working | Out-Host
    }
    $sum = { param($name) ($rows | Measure-Object $name -Sum).Sum }
    $engine = @($tree | Where-Object { $_.Name -eq "msedgewebview2.exe" }).Count
    [pscustomobject]@{ engine = $engine; ram = & $sum ram; private = & $sum private; working = & $sum working }

    $null = $started.CloseMainWindow()
    if (-not $started.WaitForExit(10000)) { $tree | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue } }
    Start-Sleep -Seconds 2
    Remove-Item -LiteralPath $home_ -Recurse -Force -ErrorAction SilentlyContinue
}
"no tab open, {0} s after the start, median of {1}: {2} processes of the engine, RAM {3:N1} MB, private bytes {4:N1} MB, sum of the working sets {5:N1} MB" -f `
    $Wait, $Rounds, (Get-Median $results.engine), (Get-Median $results.ram), (Get-Median $results.private), (Get-Median $results.working)
$count = $results.engine | Measure-Object -Minimum -Maximum
if ($count.Minimum -lt 1) { "a window without an engine: nothing was measured"; exit 1 }
if ($count.Maximum -gt $Most) { "more than $Most processes of the engine"; exit 1 }
