# Windows benchmark: memory of the browser process tree (idle New Tab, five
# tabs) and cold start until the window shows pixels.
#
#   powershell -ExecutionPolicy Bypass -File benchmarks\run_bench.ps1 -Binary target\release\mbrowser.exe -Label phase2
#
# What it measures (same definitions as bench.py, see benchmarks/README.md):
#   * memory = the browser process plus EVERY descendant process (msedgewebview2.exe
#     helpers), summed. Windows has no PSS, so the headline figure is the sum of
#     the private working sets ("Working Set - Private" counter); the plain
#     working-set sum is reported next to it (it counts shared pages once per
#     process, so it over-reports).
#   * cold start = process start until a pixel of the omnibox fill colour is seen
#     on screen inside the window.
#
# Status: written for Windows 10/11 + WebView2 Runtime. It could NOT be run in
# the Linux container this project was developed in (no Windows there), so it is
# untested; if it fails, the error text says why. The Linux numbers come from
# bench.py. Page-load timing needs bench.py's local server (python is required
# for -PageLoad) and is optional.
param(
    [Parameter(Mandatory = $true)][string]$Binary,
    [string]$Label = "current",
    [int]$Runs = 5,
    [int]$SettleSeconds = 6,
    [ValidateSet("on", "off")][string]$HardwareAcceleration = "on",
    [ValidateSet("on", "off")][string]$AdBlocker = "on"
)

$ErrorActionPreference = "Stop"
# Run from any folder: paths are resolved against the repository root.
$RepoRoot = Split-Path -Parent $PSScriptRoot
if (-not (Test-Path -LiteralPath $Binary)) {
    $Binary = Join-Path $RepoRoot $Binary
}
if (-not (Test-Path -LiteralPath $Binary)) {
    throw "Binary not found: $Binary. Build it first with: cargo build --release"
}
$Binary = (Resolve-Path -LiteralPath $Binary).Path
Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName System.Windows.Forms
Add-Type @"
using System; using System.Runtime.InteropServices;
public static class Win { [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; } }
"@

$BgSurface = [System.Drawing.Color]::FromArgb(0x16, 0x19, 0x1F)

function Get-Descendants([int]$RootPid) {
    $all = Get-CimInstance Win32_Process | Select-Object ProcessId, ParentProcessId
    $found = @($RootPid)
    do {
        $kids = $all | Where-Object { $found -contains $_.ParentProcessId -and $found -notcontains $_.ProcessId }
        $found += @($kids | ForEach-Object { $_.ProcessId })
    } while ($kids)
    $found
}

function Get-Memory([int]$RootPid) {
    $ids = Get-Descendants $RootPid
    $private = 0.0; $ws = 0.0; $n = 0
    foreach ($id in $ids) {
        $p = Get-Process -Id $id -ErrorAction SilentlyContinue
        if (-not $p) { continue }
        $n++
        $ws += $p.WorkingSet64
        $inst = Get-CimInstance Win32_PerfFormattedData_PerfProc_Process -Filter "IDProcess = $id" -ErrorAction SilentlyContinue
        if ($inst) { $private += $inst.WorkingSetPrivate } else { $private += $p.PrivateMemorySize64 }
    }
    [pscustomobject]@{ processes = $n; private_mb = [math]::Round($private / 1MB, 1); working_set_mb = [math]::Round($ws / 1MB, 1) }
}

function Start-Browser([string]$Session) {
    # MB_PROFILE_DIR moves ALL browser data (settings, session, history, web
    # profile) into this throw-away folder, so every run starts clean and your
    # real profile is never touched or measured.
    $home_ = Join-Path $env:TEMP ("mb-bench-" + [guid]::NewGuid().ToString("N"))
    New-Item -ItemType Directory -Path "$home_\config" -Force | Out-Null
    $cfg = @{ performance = @{ hardwareAcceleration = ($HardwareAcceleration -eq "on") }; privacy = @{ adBlocker = ($AdBlocker -eq "on") } }
    # UTF-8 WITHOUT a byte-order mark: Windows PowerShell 5.1's "-Encoding UTF8" adds
    # one, and the browser's JSON parser would reject the file and use defaults.
    $noBom = New-Object System.Text.UTF8Encoding($false)
    [System.IO.File]::WriteAllText("$home_\config\config.json", ($cfg | ConvertTo-Json -Depth 5), $noBom)
    if ($Session) { [System.IO.File]::WriteAllText("$home_\config\session.json", $Session, $noBom) }
    $env:MB_PROFILE_DIR = $home_
    $t0 = [Diagnostics.Stopwatch]::StartNew()
    $proc = Start-Process -FilePath $Binary -PassThru
    [pscustomobject]@{ Proc = $proc; Home = $home_; Clock = $t0 }
}

function Wait-Painted($b, [int]$TimeoutMs = 20000) {
    while ($b.Clock.ElapsedMilliseconds -lt $TimeoutMs) {
        $b.Proc.Refresh()
        if ($b.Proc.MainWindowHandle -ne 0) {
            $r = New-Object Win+RECT
            [void][Win]::GetWindowRect($b.Proc.MainWindowHandle, [ref]$r)
            $bmp = New-Object System.Drawing.Bitmap 1, ($r.B - $r.T)
            $g = [System.Drawing.Graphics]::FromImage($bmp)
            $g.CopyFromScreen(($r.L + [int](($r.R - $r.L) / 2)), $r.T, 0, 0, $bmp.Size)
            for ($y = 0; $y -lt $bmp.Height; $y++) {
                $c = $bmp.GetPixel(0, $y)
                if ([math]::Abs($c.R - $BgSurface.R) -le 3 -and [math]::Abs($c.G - $BgSurface.G) -le 3 -and [math]::Abs($c.B - $BgSurface.B) -le 3) {
                    $g.Dispose(); $bmp.Dispose(); return $b.Clock.ElapsedMilliseconds
                }
            }
            $g.Dispose(); $bmp.Dispose()
        }
        Start-Sleep -Milliseconds 5
    }
    $null
}

function Stop-Browser($b) {
    Get-Descendants $b.Proc.Id | Sort-Object -Descending | ForEach-Object { Stop-Process -Id $_ -Force -ErrorAction SilentlyContinue }
    Start-Sleep -Milliseconds 500
    Remove-Item -Recurse -Force $b.Home -ErrorAction SilentlyContinue
}

$startup = @()
for ($i = 0; $i -le $Runs; $i++) {
    $b = Start-Browser $null
    try {
        $ms = Wait-Painted $b
        Start-Sleep -Seconds $SettleSeconds
        $mem = Get-Memory $b.Proc.Id
    } finally { Stop-Browser $b }
    if ($null -eq $ms) {
        throw "The window never showed the New Tab page within 20 s (run $i). Is the WebView2 Runtime installed, and is the screen unlocked and not minimised? No result file was written."
    }
    if ($i -eq 0) { Write-Host "  warm-up run discarded"; continue }
    Write-Host ("  run {0}: painted {1} ms, private {2} MB, working set {3} MB, {4} processes" -f $i, $ms, $mem.private_mb, $mem.working_set_mb, $mem.processes)
    $startup += [pscustomobject]@{ painted_ms = $ms; memory = $mem }
}

function Median($values) { $s = $values | Sort-Object; $s[[int][math]::Floor(($s.Count - 1) / 2)] }
$result = [ordered]@{
    label = $Label; platform = "windows"; hardware_acceleration = $HardwareAcceleration; ad_blocker = $AdBlocker
    date = (Get-Date -Format "yyyy-MM-dd HH:mm:ss")
    host = [ordered]@{ os = (Get-CimInstance Win32_OperatingSystem).Caption; build = [Environment]::OSVersion.Version.ToString(); cpus = $env:NUMBER_OF_PROCESSORS }
    binary_mb = [math]::Round((Get-Item $Binary).Length / 1MB, 2)
    startup = [ordered]@{
        runs = $startup
        painted_ms = Median ($startup | ForEach-Object { $_.painted_ms })
        private_mb = Median ($startup | ForEach-Object { $_.memory.private_mb })
        working_set_mb = Median ($startup | ForEach-Object { $_.memory.working_set_mb })
        processes = Median ($startup | ForEach-Object { $_.memory.processes })
    }
}
$out = Join-Path $RepoRoot "benchmarks\results\$Label-windows-hwaccel-$HardwareAcceleration.json"
New-Item -ItemType Directory -Path (Split-Path $out) -Force | Out-Null
($result | ConvertTo-Json -Depth 6) | Set-Content -Encoding UTF8 $out
Write-Host "wrote $out"
Write-Host "Compare: python benchmarks\compare.py `"$out`""
