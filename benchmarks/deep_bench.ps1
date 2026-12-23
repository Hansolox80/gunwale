# Deep Performance Benchmark Harness for Gunwale (Windows)
# Produces complete per-process breakdowns, cold start (1 warm-up + 5 runs),
# local navigation timing (simple.html & heavy.html), CPU/GPU (idle, tab switch, scroll),
# 50-tab churn, binary size, and embedded asset size breakdown.
#
# Usage:
#   powershell -ExecutionPolicy Bypass -File benchmarks\deep_bench.ps1 -Binary target\release\gunwale.exe -OutPath benchmarks\results\deep-opt-before.json -Label deep-opt-before

param(
    [Parameter(Mandatory = $true)][string]$Binary,
    [Parameter(Mandatory = $true)][string]$OutPath,
    [string]$Label = "deep-opt-before",
    [int]$ColdRuns = 5,
    [int]$SettleSeconds = 6,
    [int]$SampleSeconds = 10
)

$ErrorActionPreference = "Stop"
$Binary = (Resolve-Path $Binary).Path
$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$PagesDir = Join-Path $PSScriptRoot "pages"
$Utf8NoBom = New-Object System.Text.UTF8Encoding($false)

Add-Type -AssemblyName System.Drawing
Add-Type @"
using System;
using System.Runtime.InteropServices;
using System.Text;

public static class DeepBenchWin {
    public delegate bool EnumProc(IntPtr h, IntPtr l);
    [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc p, IntPtr l);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr h, out RECT r);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowText(IntPtr h, StringBuilder sb, int n);
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr hdc, uint flags);
    [DllImport("user32.dll")] public static extern bool EnumChildWindows(IntPtr parent, EnumProc p, IntPtr l);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetClassName(IntPtr h, StringBuilder sb, int n);
    [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint msg, IntPtr wParam, IntPtr lParam);
    [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr h);
    [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr value);
    public static void MakeDpiAware() {
        try { SetProcessDpiAwarenessContext(new IntPtr(-4)); } catch {}
    }

    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }

    public static IntPtr FindMainWindow(uint target) {
        IntPtr found = IntPtr.Zero;
        int bestArea = 0;
        EnumWindows((h, l) => {
            uint pid;
            GetWindowThreadProcessId(h, out pid);
            if (pid == target && IsWindowVisible(h)) {
                var t = new StringBuilder(256);
                GetWindowText(h, t, 256);
                RECT r;
                if (GetWindowRect(h, out r)) {
                    int w = r.R - r.L, ht = r.B - r.T;
                    if (w >= 400 && ht >= 300 && t.ToString().IndexOf("Gunwale", StringComparison.OrdinalIgnoreCase) >= 0) {
                        if (w * ht > bestArea) { bestArea = w * ht; found = h; }
                    }
                }
            }
            return true;
        }, IntPtr.Zero);
        return found;
    }

    public static IntPtr FindTopBarRender(IntPtr parent) {
        IntPtr best = IntPtr.Zero;
        int minH = int.MaxValue;
        EnumChildWindows(parent, (h, l) => {
            var cls = new StringBuilder(128);
            GetClassName(h, cls, 128);
            if (cls.ToString() == "Chrome_RenderWidgetHostHWND" && IsWindowVisible(h)) {
                RECT r;
                if (GetWindowRect(h, out r)) {
                    int ht = r.B - r.T;
                    if (ht >= 30 && ht < minH) { minH = ht; best = h; }
                }
            }
            return true;
        }, IntPtr.Zero);
        return best;
    }

    public static IntPtr FindActiveTabRender(IntPtr parent) {
        IntPtr best = IntPtr.Zero;
        int maxH = 0;
        EnumChildWindows(parent, (h, l) => {
            var cls = new StringBuilder(128);
            GetClassName(h, cls, 128);
            if (cls.ToString() == "Chrome_RenderWidgetHostHWND" && IsWindowVisible(h)) {
                RECT r;
                if (GetWindowRect(h, out r)) {
                    int ht = r.B - r.T;
                    if (ht > maxH) { maxH = ht; best = h; }
                }
            }
            return true;
        }, IntPtr.Zero);
        return best;
    }

    public static void ClickTopBarLogical(IntPtr hwnd, double lx, double ly) {
        IntPtr target = FindTopBarRender(hwnd);
        if (target == IntPtr.Zero) return;
        uint dpi = GetDpiForWindow(hwnd);
        double scale = dpi > 0 ? dpi / 96.0 : 1.0;
        int x = (int)Math.Round(lx * scale);
        int y = (int)Math.Round(ly * scale);
        IntPtr lp = new IntPtr((y << 16) | (x & 0xFFFF));
        PostMessage(target, 0x0200, IntPtr.Zero, lp);
        System.Threading.Thread.Sleep(15);
        PostMessage(target, 0x0201, new IntPtr(1), lp);
        System.Threading.Thread.Sleep(25);
        PostMessage(target, 0x0202, IntPtr.Zero, lp);
    }

    public static void MiddleClickTopBarLogical(IntPtr hwnd, double lx, double ly) {
        IntPtr target = FindTopBarRender(hwnd);
        if (target == IntPtr.Zero) return;
        uint dpi = GetDpiForWindow(hwnd);
        double scale = dpi > 0 ? dpi / 96.0 : 1.0;
        int x = (int)Math.Round(lx * scale);
        int y = (int)Math.Round(ly * scale);
        IntPtr lp = new IntPtr((y << 16) | (x & 0xFFFF));
        PostMessage(target, 0x0200, IntPtr.Zero, lp);
        System.Threading.Thread.Sleep(10);
        PostMessage(target, 0x0207, new IntPtr(0x10), lp);
        System.Threading.Thread.Sleep(20);
        PostMessage(target, 0x0208, IntPtr.Zero, lp);
    }

    public static void ScrollAtClientCenter(IntPtr hwnd, int delta) {
        IntPtr target = FindActiveTabRender(hwnd);
        if (target == IntPtr.Zero) return;
        RECT r;
        if (!GetWindowRect(target, out r)) return;
        int sx = (r.L + r.R) / 2;
        int sy = (r.T + r.B) / 2;
        IntPtr wp = new IntPtr(unchecked((int)(((uint)(ushort)(short)delta) << 16)));
        IntPtr lp = new IntPtr(((sy & 0xFFFF) << 16) | (sx & 0xFFFF));
        PostMessage(target, 0x020A, wp, lp);
    }

    public static double ClientLogicalWidth(IntPtr hwnd) {
        RECT cr;
        if (!GetClientRect(hwnd, out cr)) return 1280.0;
        uint dpi = GetDpiForWindow(hwnd);
        double scale = dpi > 0 ? dpi / 96.0 : 1.0;
        return (cr.R - cr.L) / scale;
    }
}
"@

$LogicalCores = [Environment]::ProcessorCount
[DeepBenchWin]::MakeDpiAware()

# Accept both old (#16191F) and new (#141820 / #1C212B / #151922) chrome surface colors
$SurfaceColors = @(
    [System.Drawing.Color]::FromArgb(0x16, 0x19, 0x1F),
    [System.Drawing.Color]::FromArgb(0x14, 0x18, 0x20),
    [System.Drawing.Color]::FromArgb(0x1C, 0x21, 0x2B),
    [System.Drawing.Color]::FromArgb(0x13, 0x17, 0x1F),
    [System.Drawing.Color]::FromArgb(0x15, 0x19, 0x22)
)

function Color-NearAny($c, $targets, [int]$tol = 6) {
    foreach ($target in $targets) {
        if ([math]::Abs($c.R - $target.R) -le $tol -and
            [math]::Abs($c.G - $target.G) -le $tol -and
            [math]::Abs($c.B - $target.B) -le $tol) {
            return $true
        }
    }
    return $false
}

function Classify-Process([int]$PidVal, [int]$RootPid, [string]$Name, [string]$CmdLine) {
    if ($PidVal -eq $RootPid) { return "browser-rust" }
    if (-not $CmdLine) { return "engine-other" }
    if ($CmdLine -match '--type=gpu-process') { return "gpu-process" }
    if ($CmdLine -match '--type=renderer') { return "renderer" }
    if ($CmdLine -match '--type=utility') {
        if ($CmdLine -match 'network\.mojom\.NetworkService') { return "utility-network" }
        if ($CmdLine -match 'storage\.mojom\.StorageService') { return "utility-storage" }
        if ($CmdLine -match 'audio\.mojom\.AudioService') { return "utility-audio" }
        return "utility-other"
    }
    if ($CmdLine -match '--type=crashpad-handler') { return "crashpad" }
    if ($Name -match 'msedgewebview2') { return "webview2-manager" }
    return "child-other"
}

function Get-DescendantsInfo([int]$RootPid) {
    $all = Get-CimInstance Win32_Process | Select-Object ProcessId, ParentProcessId, Name, CommandLine
    $found = [System.Collections.Generic.HashSet[int]]::new()
    [void]$found.Add($RootPid)
    $added = $true
    while ($added) {
        $added = $false
        foreach ($p in $all) {
            $pidInt = [int]$p.ProcessId
            $ppidInt = [int]$p.ParentProcessId
            if ($found.Contains($ppidInt) -and -not $found.Contains($pidInt)) {
                [void]$found.Add($pidInt)
                $added = $true
            }
        }
    }
    $all | Where-Object { $found.Contains([int]$_.ProcessId) }
}

function Get-DetailedMemory([int]$RootPid) {
    $procs = @(Get-DescendantsInfo $RootPid)
    $ids = @($procs | ForEach-Object { [int]$_.ProcessId })
    $perf = Get-CimInstance Win32_PerfFormattedData_PerfProc_Process | Where-Object { $ids -contains [int]$_.IDProcess }
    $perfMap = @{}
    foreach ($item in $perf) {
        $perfMap[[int]$item.IDProcess] = $item
    }
    $browserPriv = 0.0; $enginePriv = 0.0
    $totalPriv = 0.0; $totalWs = 0.0; $totalPrivateBytes = 0.0; $totalCommit = 0.0
    $breakdown = @()
    foreach ($info in $procs) {
        $id = [int]$info.ProcessId
        $p = Get-Process -Id $id -ErrorAction SilentlyContinue
        if (-not $p) { continue }
        $pf = $perfMap[$id]
        $wsPriv = if ($pf) { [double]$pf.WorkingSetPrivate } else { [double]$p.PrivateMemorySize64 }
        $ws = [double]$p.WorkingSet64
        $privBytes = if ($pf) { [double]$pf.PrivateBytes } else { [double]$p.PrivateMemorySize64 }
        $commit = [double]$p.PagedMemorySize64
        $role = Classify-Process $id $RootPid $info.Name $info.CommandLine
        $totalPriv += $wsPriv
        $totalWs += $ws
        $totalPrivateBytes += $privBytes
        $totalCommit += $commit
        if ($id -eq $RootPid) { $browserPriv += $wsPriv } else { $enginePriv += $wsPriv }
        $breakdown += [ordered]@{
            pid                   = $id
            name                  = $info.Name
            role                  = $role
            working_set_private_mb = [math]::Round($wsPriv / 1MB, 2)
            working_set_mb        = [math]::Round($ws / 1MB, 2)
            private_bytes_mb      = [math]::Round($privBytes / 1MB, 2)
            commit_size_mb        = [math]::Round($commit / 1MB, 2)
        }
    }
    [ordered]@{
        processes          = $breakdown.Count
        browser_private_mb = [math]::Round($browserPriv / 1MB, 2)
        engine_private_mb  = [math]::Round($enginePriv / 1MB, 2)
        private_mb         = [math]::Round($totalPriv / 1MB, 2)
        working_set_mb     = [math]::Round($totalWs / 1MB, 2)
        private_bytes_mb   = [math]::Round($totalPrivateBytes / 1MB, 2)
        commit_size_mb     = [math]::Round($totalCommit / 1MB, 2)
        breakdown          = $breakdown
    }
}

function Get-CpuTimes([int]$RootPid) {
    $ids = @(Get-DescendantsInfo $RootPid | ForEach-Object { [int]$_.ProcessId })
    $map = @{}
    foreach ($id in $ids) {
        $p = Get-Process -Id $id -ErrorAction SilentlyContinue
        if ($p) { try { $map[$id] = $p.TotalProcessorTime.TotalSeconds } catch {} }
    }
    $map
}

function Sample-GpuSnapshot([int[]]$Pids) {
    $util = 0.0; $dedBytes = 0.0
    $pidSet = @{}
    foreach ($id in $Pids) { $pidSet[$id] = $true }
    try {
        $samples = (Get-Counter '\GPU Engine(*)\Utilization Percentage' -ErrorAction SilentlyContinue).CounterSamples
        foreach ($s in $samples) {
            if ($s.Path -match 'pid_(\d+)_' -and $pidSet.ContainsKey([int]$Matches[1])) {
                $util += [double]$s.CookedValue
            }
        }
    } catch {}
    try {
        $msamples = (Get-Counter '\GPU Process Memory(*)\Dedicated Usage' -ErrorAction SilentlyContinue).CounterSamples
        foreach ($s in $msamples) {
            if ($s.Path -match 'pid_(\d+)_' -and $pidSet.ContainsKey([int]$Matches[1])) {
                $dedBytes += [double]$s.CookedValue
            }
        }
    } catch {}
    [pscustomobject]@{ gpu_pct = $util; dedicated_mb = $dedBytes / 1MB }
}

function Measure-CpuGpuWindow([int]$RootPid, [int]$Seconds, [scriptblock]$Activity = $null) {
    $t0 = Get-CpuTimes $RootPid
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $gpuUtils = @(); $gpuMems = @()
    $nextGpu = 0
    while ($sw.Elapsed.TotalSeconds -lt $Seconds) {
        if ($Activity) { & $Activity }
        if ($sw.ElapsedMilliseconds -ge $nextGpu) {
            $ids = @(Get-DescendantsInfo $RootPid | ForEach-Object { [int]$_.ProcessId })
            $snap = Sample-GpuSnapshot $ids
            $gpuUtils += $snap.gpu_pct
            $gpuMems += $snap.dedicated_mb
            $nextGpu = $sw.ElapsedMilliseconds + 1000
        }
        if (-not $Activity) { Start-Sleep -Milliseconds 150 }
    }
    $elapsed = $sw.Elapsed.TotalSeconds
    $t1 = Get-CpuTimes $RootPid
    $totalDelta = 0.0; $browserDelta = 0.0
    foreach ($kv in $t1.GetEnumerator()) {
        $prev = if ($t0.ContainsKey($kv.Key)) { $t0[$kv.Key] } else { 0.0 }
        $d = [math]::Max(0.0, $kv.Value - $prev)
        $totalDelta += $d
        if ($kv.Key -eq $RootPid) { $browserDelta += $d }
    }
    $avgGpu = if ($gpuUtils.Count -gt 0) { ($gpuUtils | Measure-Object -Average).Average } else { 0.0 }
    $avgVram = if ($gpuMems.Count -gt 0) { ($gpuMems | Measure-Object -Average).Average } else { 0.0 }
    [ordered]@{
        seconds          = [math]::Round($elapsed, 2)
        total_cpu_pct    = [math]::Round(($totalDelta / ($elapsed * $LogicalCores)) * 100.0, 2)
        browser_cpu_pct  = [math]::Round(($browserDelta / ($elapsed * $LogicalCores)) * 100.0, 2)
        gpu_util_pct     = [math]::Round($avgGpu, 2)
        gpu_dedicated_mb = [math]::Round($avgVram, 1)
    }
}

function Capture-Window($hwnd) {
    $r = New-Object DeepBenchWin+RECT
    if (-not [DeepBenchWin]::GetWindowRect($hwnd, [ref]$r)) { return $null }
    $w = $r.R - $r.L; $h = $r.B - $r.T
    if ($w -le 0 -or $h -le 0) { return $null }
    $bmp = New-Object System.Drawing.Bitmap $w, $h
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $hdc = $g.GetHdc()
    try { $ok = [DeepBenchWin]::PrintWindow($hwnd, $hdc, 2) } finally { $g.ReleaseHdc($hdc); $g.Dispose() }
    if (-not $ok) { $bmp.Dispose(); return $null }
    $bmp
}

function Wait-Painted($proc, $sw, [int]$TimeoutMs = 20000) {
    $windowMs = $null; $topBarMs = $null
    $hwnd = [IntPtr]::Zero
    while ($sw.ElapsedMilliseconds -lt $TimeoutMs) {
        if ($proc.HasExited) { break }
        if ($hwnd -eq [IntPtr]::Zero) {
            $hwnd = [DeepBenchWin]::FindMainWindow([uint32]$proc.Id)
            if ($hwnd -ne [IntPtr]::Zero) { $windowMs = $sw.ElapsedMilliseconds }
        }
        if ($hwnd -ne [IntPtr]::Zero) {
            $bmp = Capture-Window $hwnd
            if ($bmp) {
                try {
                    $cx = [int]($bmp.Width / 2)
                    $maxY = [math]::Min(140, $bmp.Height)
                    for ($y = 0; $y -lt $maxY; $y++) {
                        if (Color-NearAny ($bmp.GetPixel($cx, $y)) $SurfaceColors 6) {
                            $topBarMs = $sw.ElapsedMilliseconds; break
                        }
                    }
                } finally { $bmp.Dispose() }
                if ($null -ne $topBarMs) { break }
            }
        }
        Start-Sleep -Milliseconds 10
    }
    [pscustomobject]@{ hwnd = $hwnd; window_ms = $windowMs; top_bar_ms = $topBarMs }
}

function Stop-BrowserTree($proc) {
    if ($proc) {
        @(Get-DescendantsInfo $proc.Id | ForEach-Object { [int]$_.ProcessId }) | Sort-Object -Descending | ForEach-Object {
            Stop-Process -Id $_ -Force -ErrorAction SilentlyContinue
        }
        Start-Sleep -Milliseconds 600
    }
}

function Median($values) {
    $clean = @($values | Where-Object { $null -ne $_ } | Sort-Object)
    if ($clean.Count -eq 0) { return $null }
    $clean[[int][math]::Floor(($clean.Count - 1) / 2)]
}

function Measure-AssetSizes() {
    $dirs = @("ui\chrome", "ui\pages", "ui\shared", "ui\overlay", "ui\locales", "assets\icons", "filters")
    $map = [ordered]@{}
    $uiTotal = 0
    foreach ($d in $dirs) {
        $full = Join-Path $RepoRoot $d
        if (Test-Path $full) {
            $bytes = (Get-ChildItem -Path $full -File -Recurse | Measure-Object -Property Length -Sum).Sum
            if (-not $bytes) { $bytes = 0 }
            $map[$d] = [ordered]@{ bytes = [int64]$bytes; kb = [math]::Round($bytes / 1KB, 2) }
            if ($d -like "ui\*") { $uiTotal += $bytes }
        }
    }
    $map["ui_total"] = [ordered]@{ bytes = [int64]$uiTotal; kb = [math]::Round($uiTotal / 1KB, 2) }
    $map
}

# Backup real Gunwale profile dirs
$RoamingDir = Join-Path $env:APPDATA "Gunwale Project"
$LocalDir   = Join-Path $env:LOCALAPPDATA "Gunwale Project"
$BackupTag  = "gw-deepbench-backup-" + [guid]::NewGuid().ToString("N")
$BackupRoot = Join-Path $env:TEMP $BackupTag
$HadRoaming = Test-Path $RoamingDir
$HadLocal   = Test-Path $LocalDir
$CfgDir     = Join-Path $RoamingDir "Gunwale\config"

# Width of a tab that is not active: the active one never goes below 144 px.
function Get-IdleTabWidth([double]$Available, [int]$Count) {
    $even = ($Available - 2.0 * ($Count - 1)) / $Count
    if ($even -lt 144.0) { $even = ($Available - 144.0 - 2.0 * ($Count - 1)) / ($Count - 1) }
    return [math]::Min(200.0, [math]::Max(96.0, $even))
}

# Click position of tab $Index (1-based) while the tab right before it is the active one.
function Get-NextTabX([int]$Index, [double]$IdleWidth) {
    $active = [math]::Max(144.0, $IdleWidth)
    return 8.0 + (($Index - 2) * ($IdleWidth + 2.0)) + $active + 2.0 + ($IdleWidth * 0.4)
}

function Reset-CleanProfile([hashtable]$ConfigObj, [hashtable]$SessionObj = $null) {
    if (Test-Path $RoamingDir) { Remove-Item -Recurse -Force $RoamingDir -ErrorAction SilentlyContinue }
    if (Test-Path $LocalDir)   { Remove-Item -Recurse -Force $LocalDir -ErrorAction SilentlyContinue }
    New-Item -ItemType Directory -Path $CfgDir -Force | Out-Null
    [System.IO.File]::WriteAllText((Join-Path $CfgDir "config.json"), ($ConfigObj | ConvertTo-Json -Depth 6), $Utf8NoBom)
    if ($SessionObj) {
        [System.IO.File]::WriteAllText((Join-Path $CfgDir "session.json"), ($SessionObj | ConvertTo-Json -Depth 6), $Utf8NoBom)
    }
}

# Local Python HTTP server supporting /report POST + ad/tracker paths with optional delay
$HitsFile   = Join-Path $env:TEMP ("gw-hits-" + [guid]::NewGuid().ToString("N") + ".txt")
$ReportFile = Join-Path $env:TEMP ("gw-rep-" + [guid]::NewGuid().ToString("N") + ".jsonl")
$PortFile   = Join-Path $env:TEMP ("gw-port-" + [guid]::NewGuid().ToString("N") + ".txt")
$SrvScript  = Join-Path $env:TEMP ("gw-srv-" + [guid]::NewGuid().ToString("N") + ".py")
@'
import os, sys, time, threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

pages_dir, port_file, hits_file, report_file = Path(sys.argv[1]), Path(sys.argv[2]), Path(sys.argv[3]), Path(sys.argv[4])
lock = threading.Lock()

def svg_img(path, w, h):
    hue = sum(path.encode()) % 360
    return f'<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}"><rect width="100%" height="100%" fill="hsl({hue},40%,70%)"/></svg>'.encode()

class H(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    def log_message(self, *a): pass
    def do_POST(self):
        n = int(self.headers.get("Content-Length", "0"))
        body = self.rfile.read(n).decode("utf-8", errors="replace")
        if self.path == "/report":
            with lock:
                with open(report_file, "a", encoding="utf-8") as f:
                    f.write(body.strip() + "\n")
        self.send_response(204); self.send_header("Content-Length", "0"); self.end_headers()
    def do_GET(self):
        path, _, query = self.path.partition("?")
        params = dict(p.split("=", 1) for p in query.split("&") if "=" in p)
        delay_ms = int(params.get("delay", "0"))
        if delay_ms > 0:
            time.sleep(min(delay_ms, 2000) / 1000.0)
        if path.endswith(".html") and not path.startswith("/ads/"):
            with lock:
                with open(hits_file, "a", encoding="utf-8") as f:
                    f.write(self.path + "\n")
        if path.startswith("/img/"):
            body = svg_img(path, int(params.get("w", "64")), int(params.get("h", "64")))
            self.send_response(200); self.send_header("Content-Type", "image/svg+xml"); self.send_header("Content-Length", str(len(body))); self.end_headers(); self.wfile.write(body); return
        if path.startswith("/pagead/") or path.endswith("analytics.js") or path.startswith("/gtag/"):
            body = b"window.__adLoaded = (window.__adLoaded || 0) + 1;"
            self.send_response(200); self.send_header("Content-Type", "text/javascript"); self.send_header("Content-Length", str(len(body))); self.end_headers(); self.wfile.write(body); return
        if path.startswith("/ads/"):
            body = b"<!doctype html><html><body>ad</body></html>"
            self.send_response(200); self.send_header("Content-Type", "text/html"); self.send_header("Content-Length", str(len(body))); self.end_headers(); self.wfile.write(body); return
        if path.startswith("/track/"):
            body = b"GIF89a\x01\x00\x01\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff!\xf9\x04\x01\x00\x00\x00\x00,\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02D\x01\x00;"
            self.send_response(200); self.send_header("Content-Type", "image/gif"); self.send_header("Content-Length", str(len(body))); self.end_headers(); self.wfile.write(body); return
        name = path.lstrip("/") or "simple.html"
        fp = (pages_dir / name).resolve()
        if not fp.is_file():
            self.send_response(404); self.send_header("Content-Length", "0"); self.end_headers(); return
        body = fp.read_bytes().replace(b"{PORT}", str(self.server.server_port).encode())
        ct = {"html": "text/html; charset=utf-8", "css": "text/css", "js": "text/javascript"}.get(fp.suffix.lstrip("."), "application/octet-stream")
        self.send_response(200); self.send_header("Content-Type", ct); self.send_header("Content-Length", str(len(body))); self.end_headers(); self.wfile.write(body)

srv = ThreadingHTTPServer(("127.0.0.1", 0), H)
port_file.write_text(str(srv.server_address[1]), encoding="utf-8")
srv.serve_forever()
'@ | Set-Content -Path $SrvScript -Encoding UTF8

$SrvProc = Start-Process -FilePath "python" -ArgumentList @("`"$SrvScript`"", "`"$PagesDir`"", "`"$PortFile`"", "`"$HitsFile`"", "`"$ReportFile`"") -PassThru -WindowStyle Hidden
for ($i = 0; $i -lt 50; $i++) {
    if (Test-Path $PortFile) { break }
    Start-Sleep -Milliseconds 100
}
$Port = [int](Get-Content $PortFile -Raw).Trim()
Write-Host "Local benchmark server: http://127.0.0.1:$Port"

try {
    New-Item -ItemType Directory -Path $BackupRoot -Force | Out-Null
    if ($HadRoaming) { Move-Item -Path $RoamingDir -Destination (Join-Path $BackupRoot "roaming") -Force }
    if ($HadLocal)   { Move-Item -Path $LocalDir   -Destination (Join-Path $BackupRoot "local")   -Force }

    $binBytes = (Get-Item $Binary).Length
    $binMb = [math]::Round($binBytes / 1MB, 2)
    $assets = Measure-AssetSizes
    Write-Host ("=== [{0}] Binary: {1} MB ({2} B) | UI assets: {3} KB ===" -f $Label, $binMb, $binBytes, $assets["ui_total"].kb)

    # 1. Cold start (1 warm-up + $ColdRuns runs)
    $coldResults = @()
    for ($i = 0; $i -le $ColdRuns; $i++) {
        Reset-CleanProfile @{ onboardingCompleted = $true; performance = @{ hardwareAcceleration = $true; memorySaver = $true }; privacy = @{ adBlocker = $true }; updates = @{ autoCheck = $false } }
        $sw = [Diagnostics.Stopwatch]::StartNew()
        $p = Start-Process -FilePath $Binary -PassThru
        try {
            $pt = Wait-Painted $p $sw 20000
            if ($i -eq 0) {
                Write-Host ("  cold warm-up: window={0}ms top_bar={1}ms" -f $pt.window_ms, $pt.top_bar_ms)
            } else {
                Write-Host ("  cold run {0}: window={1}ms top_bar={2}ms" -f $i, $pt.window_ms, $pt.top_bar_ms)
                $coldResults += [ordered]@{ window_ms = $pt.window_ms; top_bar_ms = $pt.top_bar_ms }
            }
        } finally { Stop-BrowserTree $p }
    }

    # 2. Local navigation timing (simple.html and heavy.html, 3 runs each)
    $navTimings = [ordered]@{}
    foreach ($pgName in @("simple.html", "heavy.html")) {
        $dcls = @(); $loads = @(); $resList = @()
        for ($r = 1; $r -le 3; $r++) {
            if (Test-Path $ReportFile) { Remove-Item $ReportFile -Force }
            $url = "http://127.0.0.1:$Port/$pgName"
            Reset-CleanProfile @{ onboardingCompleted = $true; performance = @{ hardwareAcceleration = $true; memorySaver = $true; restoreTabs = $true }; privacy = @{ adBlocker = $true }; updates = @{ autoCheck = $false } } @{ tabs = @(@{ url = $url; title = $pgName; pinned = $false }); activeIndex = 0 }
            $p = Start-Process -FilePath $Binary -PassThru
            try {
                for ($w = 0; $w -lt 120; $w++) {
                    if (Test-Path $ReportFile) {
                        $line = Get-Content $ReportFile -Raw
                        if ($line -and $line.Trim().Length -gt 0) {
                            $rep = $line.Trim().Split("`n")[0] | ConvertFrom-Json
                            $dcls += [math]::Round([double]$rep.dcl, 1)
                            $loads += [math]::Round([double]$rep.load, 1)
                            $resList += [int]$rep.resources
                            break
                        }
                    }
                    Start-Sleep -Milliseconds 100
                }
            } finally { Stop-BrowserTree $p }
        }
        $navTimings[$pgName] = [ordered]@{
            dcl_ms    = Median $dcls
            load_ms   = Median $loads
            resources = Median $resList
            runs_dcl  = $dcls
            runs_load = $loads
        }
        Write-Host ("  nav {0}: dcl={1}ms load={2}ms resources={3}" -f $pgName, $navTimings[$pgName].dcl_ms, $navTimings[$pgName].load_ms, $navTimings[$pgName].resources)
    }

    # 3. 0 tabs idle (detailed per-process breakdown + 10s CPU/GPU)
    Write-Host "--- Scenario: 0 tabs (idle) ---"
    Reset-CleanProfile @{ onboardingCompleted = $true; performance = @{ hardwareAcceleration = $true; memorySaver = $true }; privacy = @{ adBlocker = $true }; updates = @{ autoCheck = $false } }
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $p = Start-Process -FilePath $Binary -PassThru
    try {
        $null = Wait-Painted $p $sw 20000
        Start-Sleep -Seconds $SettleSeconds
        $idle0Mem = Get-DetailedMemory $p.Id
        $idle0Cg  = Measure-CpuGpuWindow $p.Id $SampleSeconds
        Write-Host ("  0 tabs idle: priv={0}MB (rust={1}MB, eng={2}MB) ws={3}MB procs={4} | cpu={5}% (rust={6}%) | gpu={7}% vram={8}MB" -f `
            $idle0Mem.private_mb, $idle0Mem.browser_private_mb, $idle0Mem.engine_private_mb, $idle0Mem.working_set_mb, $idle0Mem.processes, `
            $idle0Cg.total_cpu_pct, $idle0Cg.browser_cpu_pct, $idle0Cg.gpu_util_pct, $idle0Cg.gpu_dedicated_mb)
    } finally { Stop-BrowserTree $p }

    # 4. 5 active tabs (detailed breakdown + idle CPU/GPU + tab switch + scroll)
    Write-Host "--- Scenario: 5 active tabs ---"
    if (Test-Path $HitsFile) { Remove-Item $HitsFile -Force }
    $tabs5 = @()
    for ($k = 1; $k -le 5; $k++) {
        $tabs5 += @{ url = "http://127.0.0.1:$Port/tab$k.html?t=$k"; title = "Tab $k"; pinned = $false }
    }
    Reset-CleanProfile @{ onboardingCompleted = $true; performance = @{ hardwareAcceleration = $true; memorySaver = $false; restoreTabs = $true }; privacy = @{ adBlocker = $true }; updates = @{ autoCheck = $false } } @{ tabs = $tabs5; activeIndex = 0 }
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $p = Start-Process -FilePath $Binary -PassThru
    try {
        $pt = Wait-Painted $p $sw 20000
        Start-Sleep -Seconds 2
        $lw5 = [DeepBenchWin]::ClientLogicalWidth($pt.hwnd)
        $avail5 = $lw5 - 114.0 - 148.0
        $tabW5 = Get-IdleTabWidth $avail5 5
        for ($k = 2; $k -le 5; $k++) {
            $tx = Get-NextTabX $k $tabW5
            [DeepBenchWin]::ClickTopBarLogical($pt.hwnd, $tx, 20.0)
            Start-Sleep -Milliseconds 1300
        }
        [DeepBenchWin]::ClickTopBarLogical($pt.hwnd, 8.0 + ($tabW5 * 0.45), 20.0)
        Start-Sleep -Seconds $SettleSeconds
        $hits5 = if (Test-Path $HitsFile) { ((Get-Content $HitsFile) | Select-Object -Unique).Count } else { 0 }
        $mem5 = Get-DetailedMemory $p.Id
        $idle5Cg = Measure-CpuGpuWindow $p.Id $SampleSeconds
        Write-Host ("  5 tabs ({0}/5 loaded): priv={1}MB (rust={2}MB) ws={3}MB procs={4} | idle cpu={5}% gpu={6}%" -f `
            $hits5, $mem5.private_mb, $mem5.browser_private_mb, $mem5.working_set_mb, $mem5.processes, $idle5Cg.total_cpu_pct, $idle5Cg.gpu_util_pct)

        # Tab switching latency + CPU/GPU (10s)
        $hwndRef = $pt.hwnd
        $script:swIdx = 0
        $script:switchSamples = @()
        $switchCg = Measure-CpuGpuWindow $p.Id $SampleSeconds {
            $tSw = [Diagnostics.Stopwatch]::StartNew()
            $script:swIdx = ($script:swIdx + 1) % 5
            $tx = 8.0 + ($script:swIdx * ($tabW5 + 2.0)) + ($tabW5 * 0.45)
            [DeepBenchWin]::ClickTopBarLogical($hwndRef, $tx, 20.0)
            $script:switchSamples += $tSw.Elapsed.TotalMilliseconds
            Start-Sleep -Milliseconds 380
        }
        $avgSwitchMs = if ($script:switchSamples.Count -gt 0) { [math]::Round(($script:switchSamples | Measure-Object -Average).Average, 2) } else { 0 }
        Write-Host ("  5 tabs switching (10s): cpu={0}% gpu={1}% vram={2}MB avg_click={3}ms" -f $switchCg.total_cpu_pct, $switchCg.gpu_util_pct, $switchCg.gpu_dedicated_mb, $avgSwitchMs)

        # Continuous scrolling (10s)
        [DeepBenchWin]::ClickTopBarLogical($pt.hwnd, 8.0 + ($tabW5 * 0.45), 20.0)
        Start-Sleep -Milliseconds 250
        $script:scrollStep = 0
        $scrollCg = Measure-CpuGpuWindow $p.Id $SampleSeconds {
            $dir = if (($script:scrollStep % 40) -lt 20) { -240 } else { 240 }
            $script:scrollStep++
            [DeepBenchWin]::ScrollAtClientCenter($hwndRef, $dir)
            Start-Sleep -Milliseconds 45
        }
        Write-Host ("  continuous scroll (10s): cpu={0}% (rust={1}%) gpu={2}%" -f $scrollCg.total_cpu_pct, $scrollCg.browser_cpu_pct, $scrollCg.gpu_util_pct)
    } finally { Stop-BrowserTree $p }

    # 5. 10 active tabs -> Sleep Now
    Write-Host "--- Scenario: 10 active tabs -> Sleep Now ---"
    if (Test-Path $HitsFile) { Remove-Item $HitsFile -Force }
    $tabs10 = @()
    for ($k = 1; $k -le 10; $k++) {
        $pg = (($k - 1) % 5) + 1
        $tabs10 += @{ url = "http://127.0.0.1:$Port/tab$pg.html?t=$k"; title = "Tab $k"; pinned = $false }
    }
    Reset-CleanProfile @{
        onboardingCompleted = $true
        appearance  = @{ showMemoryIndicator = $true; layout = "standard"; density = "comfortable" }
        performance = @{ hardwareAcceleration = $true; memorySaver = $true; sleepAfter = "1h"; restoreTabs = $true }
        privacy     = @{ adBlocker = $true }
        updates     = @{ autoCheck = $false }
    } @{ tabs = $tabs10; activeIndex = 0 }
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $p = Start-Process -FilePath $Binary -PassThru
    try {
        $pt = Wait-Painted $p $sw 20000
        Start-Sleep -Seconds 2
        $lw = [DeepBenchWin]::ClientLogicalWidth($pt.hwnd)
        $avail = $lw - 114.0 - 148.0
        $tabW = Get-IdleTabWidth $avail 10
        for ($k = 2; $k -le 10; $k++) {
            $tx = Get-NextTabX $k $tabW
            [DeepBenchWin]::ClickTopBarLogical($pt.hwnd, $tx, 20.0)
            Start-Sleep -Milliseconds 1100
        }
        [DeepBenchWin]::ClickTopBarLogical($pt.hwnd, 8.0 + ($tabW * 0.38), 20.0)
        Start-Sleep -Seconds $SettleSeconds
        $hits10 = if (Test-Path $HitsFile) { ((Get-Content $HitsFile) | Select-Object -Unique).Count } else { 0 }
        $mem10 = Get-DetailedMemory $p.Id
        Write-Host ("  10 tabs ({0}/10 loaded): priv={1}MB (rust={2}MB) ws={3}MB procs={4}" -f `
            $hits10, $mem10.private_mb, $mem10.browser_private_mb, $mem10.working_set_mb, $mem10.processes)

        # Click Sleep Now pill just left of frameless window controls
        [DeepBenchWin]::ClickTopBarLogical($pt.hwnd, $lw - 169.0, 20.0)
        Start-Sleep -Seconds $SettleSeconds
        $mem10Sleep = Get-DetailedMemory $p.Id
        Write-Host ("  10 tabs after Sleep Now: priv={0}MB (rust={1}MB) ws={2}MB procs={3}" -f `
            $mem10Sleep.private_mb, $mem10Sleep.browser_private_mb, $mem10Sleep.working_set_mb, $mem10Sleep.processes)
    } finally { Stop-BrowserTree $p }

    # 6. 50-tab open/close churn
    Write-Host "--- Scenario: 50-tab open/close churn ---"
    Reset-CleanProfile @{ onboardingCompleted = $true; performance = @{ hardwareAcceleration = $true; memorySaver = $true }; privacy = @{ adBlocker = $true }; updates = @{ autoCheck = $false } }
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $p = Start-Process -FilePath $Binary -PassThru
    try {
        $pt = Wait-Painted $p $sw 20000
        Start-Sleep -Seconds 3
        $churnBefore = Get-DetailedMemory $p.Id
        for ($c = 1; $c -le 50; $c++) {
            [DeepBenchWin]::ClickTopBarLogical($pt.hwnd, 229.0, 20.0)
            Start-Sleep -Milliseconds 45
            [DeepBenchWin]::MiddleClickTopBarLogical($pt.hwnd, 300.0, 20.0)
            Start-Sleep -Milliseconds 45
        }
        Start-Sleep -Seconds 4
        $churnAfter = Get-DetailedMemory $p.Id
        $churnDelta = [math]::Round($churnAfter.browser_private_mb - $churnBefore.browser_private_mb, 2)
        Write-Host ("  50-tab churn: rust priv {0}MB -> {1}MB (delta {2}MB) | total priv {3}MB -> {4}MB" -f `
            $churnBefore.browser_private_mb, $churnAfter.browser_private_mb, $churnDelta, `
            $churnBefore.private_mb, $churnAfter.private_mb)
    } finally { Stop-BrowserTree $p }

    $result = [ordered]@{
        label        = $Label
        date         = (Get-Date -Format "yyyy-MM-dd HH:mm:ss")
        binary_bytes = $binBytes
        binary_mb    = $binMb
        assets       = $assets
        cold_start   = [ordered]@{
            window_ms  = Median ($coldResults | ForEach-Object { $_.window_ms })
            top_bar_ms = Median ($coldResults | ForEach-Object { $_.top_bar_ms })
            runs       = $coldResults
        }
        navigation   = $navTimings
        idle_0_tabs  = [ordered]@{
            memory  = $idle0Mem
            cpu_gpu = $idle0Cg
        }
        active_5_tabs = [ordered]@{
            loaded        = "$hits5/5"
            memory        = $mem5
            idle_cg       = $idle5Cg
            switch_cg     = $switchCg
            avg_switch_ms = $avgSwitchMs
            scroll_cg     = $scrollCg
        }
        active_10_tabs = [ordered]@{
            loaded          = "$hits10/10"
            memory          = $mem10
            after_sleep_now = $mem10Sleep
        }
        churn_50_tabs = [ordered]@{
            before        = $churnBefore
            after         = $churnAfter
            rust_delta_mb = $churnDelta
        }
    }

    New-Item -ItemType Directory -Path (Split-Path -Parent $OutPath) -Force | Out-Null
    [System.IO.File]::WriteAllText($OutPath, ($result | ConvertTo-Json -Depth 10), $Utf8NoBom)
    Write-Host "=== Saved results to $OutPath ==="
} finally {
    if ($SrvProc -and -not $SrvProc.HasExited) { Stop-Process -Id $SrvProc.Id -Force -ErrorAction SilentlyContinue }
    Remove-Item -Force $HitsFile, $ReportFile, $PortFile, $SrvScript -ErrorAction SilentlyContinue
    if (Test-Path $RoamingDir) { Remove-Item -Recurse -Force $RoamingDir -ErrorAction SilentlyContinue }
    if (Test-Path $LocalDir)   { Remove-Item -Recurse -Force $LocalDir -ErrorAction SilentlyContinue }
    if ($HadRoaming -and (Test-Path (Join-Path $BackupRoot "roaming"))) {
        Move-Item -Path (Join-Path $BackupRoot "roaming") -Destination $RoamingDir -Force
    }
    if ($HadLocal -and (Test-Path (Join-Path $BackupRoot "local"))) {
        Move-Item -Path (Join-Path $BackupRoot "local") -Destination $LocalDir -Force
    }
    Remove-Item -Recurse -Force $BackupRoot -ErrorAction SilentlyContinue
}
