# Phase 3 Full Benchmark Harness (Windows)
# Measures: Binary MB, Cold Start (window_ms, top_bar_ms, new_tab_ms),
# RAM (Private WS & Total WS) at 0 tabs, 5 active tabs, 10 active tabs, and 10 tabs after Sleep Now,
# CPU (% avg over 10s) at 0 tabs idle, 5 tabs idle, and continuous scrolling,
# GPU (% avg & Dedicated VRAM MB over 10s) at 0 tabs idle and switching tabs/UI.
#
# Usage:
#   powershell -ExecutionPolicy Bypass -File benchmarks\phase3_bench.ps1 -Binary target\release\mbrowser.exe -Label phase2-baseline
param(
    [Parameter(Mandatory = $true)][string]$Binary,
    [string]$Label = "phase2-baseline",
    [int]$ColdRuns = 3,
    [int]$SettleSeconds = 8,
    [int]$SampleSeconds = 10,
    [switch]$OnlyTenTabs
)

$ErrorActionPreference = "Stop"
$Binary = (Resolve-Path $Binary).Path
$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$PagesDir = Join-Path $PSScriptRoot "pages"

Add-Type -AssemblyName System.Drawing
Add-Type @"
using System;
using System.Runtime.InteropServices;
using System.Text;

public static class WinBench3 {
    public delegate bool EnumProc(IntPtr h, IntPtr l);
    [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc p, IntPtr l);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr h, ref POINT p);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowText(IntPtr h, StringBuilder sb, int n);
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr hdc, uint flags);
    [DllImport("user32.dll")] public static extern bool EnumChildWindows(IntPtr parent, EnumProc p, IntPtr l);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetClassName(IntPtr h, StringBuilder sb, int n);
    [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint msg, IntPtr wParam, IntPtr lParam);
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
    [DllImport("user32.dll")] public static extern bool BringWindowToTop(IntPtr h);
    [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int nCmdShow);
    [DllImport("user32.dll")] public static extern bool SetCursorPos(int X, int Y);
    [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr h);
    [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr value);
    public static void MakeDpiAware() {
        try { SetProcessDpiAwarenessContext(new IntPtr(-4)); } catch {}
    }
    [DllImport("user32.dll")] public static extern void mouse_event(uint dwFlags, int dx, int dy, int dwData, UIntPtr dwExtraInfo);
    [DllImport("user32.dll")] public static extern void keybd_event(byte bVk, byte bScan, uint dwFlags, UIntPtr dwExtraInfo);

    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
    [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X, Y; }

    public const uint KEYEVENTF_KEYUP = 0x0002;
    public const uint MOUSEEVENTF_LEFTDOWN = 0x0002;
    public const uint MOUSEEVENTF_LEFTUP = 0x0004;
    public const uint MOUSEEVENTF_WHEEL = 0x0800;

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
                    if (w >= 400 && ht >= 300 && t.ToString().IndexOf("mBrowser", StringComparison.OrdinalIgnoreCase) >= 0) {
                        if (w * ht > bestArea) { bestArea = w * ht; found = h; }
                    }
                }
            }
            return true;
        }, IntPtr.Zero);
        return found;
    }

    public static void FocusWindow(IntPtr hwnd) {
        ShowWindow(hwnd, 9);
        BringWindowToTop(hwnd);
        SetForegroundWindow(hwnd);
    }

    public static void SendCtrlKey(byte vk) {
        keybd_event(0x11, 0, 0, UIntPtr.Zero); // VK_CONTROL
        System.Threading.Thread.Sleep(25);
        keybd_event(vk, 0, 0, UIntPtr.Zero);
        System.Threading.Thread.Sleep(25);
        keybd_event(vk, 0, KEYEVENTF_KEYUP, UIntPtr.Zero);
        System.Threading.Thread.Sleep(25);
        keybd_event(0x11, 0, KEYEVENTF_KEYUP, UIntPtr.Zero);
    }

    public static void SendCtrlTab() {
        SendCtrlKey(0x09); // VK_TAB
    }

    public static void ClickClientLogical(IntPtr hwnd, double lx, double ly) {
        uint dpi = GetDpiForWindow(hwnd);
        double scale = dpi > 0 ? dpi / 96.0 : 1.0;
        POINT pt = new POINT { X = (int)Math.Round(lx * scale), Y = (int)Math.Round(ly * scale) };
        ClientToScreen(hwnd, ref pt);
        FocusWindow(hwnd);
        System.Threading.Thread.Sleep(80);
        SetCursorPos(pt.X, pt.Y);
        System.Threading.Thread.Sleep(40);
        mouse_event(MOUSEEVENTF_LEFTDOWN, 0, 0, 0, UIntPtr.Zero);
        System.Threading.Thread.Sleep(30);
        mouse_event(MOUSEEVENTF_LEFTUP, 0, 0, 0, UIntPtr.Zero);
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
        PostMessage(target, 0x0200, IntPtr.Zero, lp);       // WM_MOUSEMOVE
        System.Threading.Thread.Sleep(20);
        PostMessage(target, 0x0201, new IntPtr(1), lp);     // WM_LBUTTONDOWN
        System.Threading.Thread.Sleep(30);
        PostMessage(target, 0x0202, IntPtr.Zero, lp);       // WM_LBUTTONUP
    }

    public static void MiddleClickTopBarLogical(IntPtr hwnd, double lx, double ly) {
        IntPtr target = FindTopBarRender(hwnd);
        if (target == IntPtr.Zero) return;
        uint dpi = GetDpiForWindow(hwnd);
        double scale = dpi > 0 ? dpi / 96.0 : 1.0;
        int x = (int)Math.Round(lx * scale);
        int y = (int)Math.Round(ly * scale);
        IntPtr lp = new IntPtr((y << 16) | (x & 0xFFFF));
        PostMessage(target, 0x0200, IntPtr.Zero, lp);       // WM_MOUSEMOVE
        System.Threading.Thread.Sleep(15);
        PostMessage(target, 0x0207, new IntPtr(0x10), lp);  // WM_MBUTTONDOWN
        System.Threading.Thread.Sleep(25);
        PostMessage(target, 0x0208, IntPtr.Zero, lp);       // WM_MBUTTONUP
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
        PostMessage(target, 0x020A, wp, lp); // WM_MOUSEWHEEL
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

$BgSurface = [System.Drawing.Color]::FromArgb(0x16, 0x19, 0x1F)
$BgPage    = [System.Drawing.Color]::FromArgb(0x0D, 0x0F, 0x12)
$LogicalCores = [Environment]::ProcessorCount
[WinBench3]::MakeDpiAware()

function Color-Near($c, $target, [int]$tol = 5) {
    ([math]::Abs($c.R - $target.R) -le $tol -and
     [math]::Abs($c.G - $target.G) -le $tol -and
     [math]::Abs($c.B - $target.B) -le $tol)
}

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
    $perf = Get-CimInstance Win32_PerfFormattedData_PerfProc_Process | Where-Object { $ids -contains [int]$_.IDProcess }
    $privMap = @{}
    foreach ($item in $perf) { $privMap[[int]$item.IDProcess] = [double]$item.WorkingSetPrivate }
    $browserPriv = 0.0; $enginePriv = 0.0
    $totalPriv = 0.0; $totalWs = 0.0; $n = 0
    foreach ($id in $ids) {
        $p = Get-Process -Id $id -ErrorAction SilentlyContinue
        if (-not $p) { continue }
        $n++
        $totalWs += $p.WorkingSet64
        $priv = if ($privMap.ContainsKey($id)) { $privMap[$id] } else { [double]$p.PrivateMemorySize64 }
        $totalPriv += $priv
        if ($id -eq $RootPid) { $browserPriv += $priv } else { $enginePriv += $priv }
    }
    [pscustomobject]@{
        processes          = $n
        browser_private_mb = [math]::Round($browserPriv / 1MB, 2)
        engine_private_mb  = [math]::Round($enginePriv / 1MB, 2)
        private_mb         = [math]::Round($totalPriv / 1MB, 2)
        working_set_mb     = [math]::Round($totalWs / 1MB, 2)
    }
}

function Get-CpuTimes([int]$RootPid) {
    $ids = Get-Descendants $RootPid
    $map = @{}
    foreach ($id in $ids) {
        $p = Get-Process -Id $id -ErrorAction SilentlyContinue
        if ($p) {
            try { $map[$id] = $p.TotalProcessorTime.TotalSeconds } catch {}
        }
    }
    $map
}

function Sample-GpuSnapshot([int[]]$Pids) {
    $util = 0.0
    $dedBytes = 0.0
    $pidSet = @{}
    foreach ($id in $Pids) { $pidSet[$id] = $true }
    try {
        $samples = (Get-Counter '\GPU Engine(*)\Utilization Percentage' -ErrorAction SilentlyContinue).CounterSamples
        foreach ($s in $samples) {
            if ($s.Path -match 'pid_(\d+)_') {
                $p = [int]$Matches[1]
                if ($pidSet.ContainsKey($p)) { $util += [double]$s.CookedValue }
            }
        }
    } catch {}
    try {
        $msamples = (Get-Counter '\GPU Process Memory(*)\Dedicated Usage' -ErrorAction SilentlyContinue).CounterSamples
        foreach ($s in $msamples) {
            if ($s.Path -match 'pid_(\d+)_') {
                $p = [int]$Matches[1]
                if ($pidSet.ContainsKey($p)) { $dedBytes += [double]$s.CookedValue }
            }
        }
    } catch {}
    [pscustomobject]@{
        gpu_pct      = $util
        dedicated_mb = $dedBytes / 1MB
    }
}

function Measure-CpuGpuWindow([int]$RootPid, [int]$Seconds, [scriptblock]$Activity = $null) {
    $t0 = Get-CpuTimes $RootPid
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $gpuUtils = @()
    $gpuMems = @()
    $nextGpu = 0
    while ($sw.Elapsed.TotalSeconds -lt $Seconds) {
        if ($Activity) {
            & $Activity
        }
        if ($sw.ElapsedMilliseconds -ge $nextGpu) {
            $ids = Get-Descendants $RootPid
            $snap = Sample-GpuSnapshot $ids
            $gpuUtils += $snap.gpu_pct
            $gpuMems += $snap.dedicated_mb
            $nextGpu = $sw.ElapsedMilliseconds + 1000
        }
        if (-not $Activity) { Start-Sleep -Milliseconds 150 }
    }
    $elapsed = $sw.Elapsed.TotalSeconds
    $t1 = Get-CpuTimes $RootPid
    $totalDelta = 0.0
    $browserDelta = 0.0
    foreach ($kv in $t1.GetEnumerator()) {
        $prev = if ($t0.ContainsKey($kv.Key)) { $t0[$kv.Key] } else { 0.0 }
        $d = [math]::Max(0.0, $kv.Value - $prev)
        $totalDelta += $d
        if ($kv.Key -eq $RootPid) { $browserDelta += $d }
    }
    $totalCpuPct = ($totalDelta / ($elapsed * $LogicalCores)) * 100.0
    $browserCpuPct = ($browserDelta / ($elapsed * $LogicalCores)) * 100.0
    $avgGpu = if ($gpuUtils.Count -gt 0) { ($gpuUtils | Measure-Object -Average).Average } else { 0.0 }
    $avgVram = if ($gpuMems.Count -gt 0) { ($gpuMems | Measure-Object -Average).Average } else { 0.0 }
    [pscustomobject]@{
        seconds          = [math]::Round($elapsed, 2)
        total_cpu_pct    = [math]::Round($totalCpuPct, 2)
        browser_cpu_pct  = [math]::Round($browserCpuPct, 2)
        gpu_util_pct     = [math]::Round($avgGpu, 2)
        gpu_dedicated_mb = [math]::Round($avgVram, 1)
    }
}

function Capture-Window($hwnd) {
    $r = New-Object WinBench3+RECT
    if (-not [WinBench3]::GetWindowRect($hwnd, [ref]$r)) { return $null }
    $w = $r.R - $r.L; $h = $r.B - $r.T
    if ($w -le 0 -or $h -le 0) { return $null }
    $bmp = New-Object System.Drawing.Bitmap $w, $h
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $hdc = $g.GetHdc()
    try { $ok = [WinBench3]::PrintWindow($hwnd, $hdc, 2) } finally { $g.ReleaseHdc($hdc); $g.Dispose() }
    if (-not $ok) { $bmp.Dispose(); return $null }
    $bmp
}

function Wait-Painted($proc, $sw, [int]$TimeoutMs = 20000, [bool]$NeedNewTab = $true) {
    $windowMs = $null; $topBarMs = $null; $newTabMs = $null
    $hwnd = [IntPtr]::Zero
    while ($sw.ElapsedMilliseconds -lt $TimeoutMs) {
        if ($proc.HasExited) { break }
        if ($hwnd -eq [IntPtr]::Zero) {
            $hwnd = [WinBench3]::FindMainWindow([uint32]$proc.Id)
            if ($hwnd -ne [IntPtr]::Zero) { $windowMs = $sw.ElapsedMilliseconds }
        }
        if ($hwnd -ne [IntPtr]::Zero) {
            $bmp = Capture-Window $hwnd
            if ($bmp) {
                try {
                    $cx = [int]($bmp.Width / 2)
                    if ($null -eq $topBarMs) {
                        $maxY = [math]::Min(140, $bmp.Height)
                        for ($y = 0; $y -lt $maxY; $y++) {
                            if (Color-Near ($bmp.GetPixel($cx, $y)) $BgSurface 5) {
                                $topBarMs = $sw.ElapsedMilliseconds; break
                            }
                        }
                    }
                    if ($NeedNewTab -and $null -eq $newTabMs -and $bmp.Height -gt 200) {
                        $sampleY = [int]($bmp.Height * 0.45)
                        $c = $bmp.GetPixel($cx, $sampleY)
                        if ((Color-Near $c $BgSurface 5) -or (Color-Near $c $BgPage 5)) {
                            $newTabMs = $sw.ElapsedMilliseconds
                        }
                    }
                } finally { $bmp.Dispose() }
                if ($null -ne $topBarMs -and ((-not $NeedNewTab) -or ($null -ne $newTabMs))) { break }
            }
        }
        Start-Sleep -Milliseconds 10
    }
    [pscustomobject]@{ hwnd = $hwnd; window_ms = $windowMs; top_bar_ms = $topBarMs; new_tab_ms = $newTabMs }
}

function Stop-BrowserTree($proc) {
    if ($proc) {
        Get-Descendants $proc.Id | Sort-Object -Descending | ForEach-Object { Stop-Process -Id $_ -Force -ErrorAction SilentlyContinue }
        Start-Sleep -Milliseconds 700
    }
}

function Median($values) {
    $clean = @($values | Where-Object { $null -ne $_ } | Sort-Object)
    if ($clean.Count -eq 0) { return $null }
    $clean[[int][math]::Floor(($clean.Count - 1) / 2)]
}

# Backup real mBrowser profile dirs because Windows SHGetKnownFolderPath ignores $env:APPDATA
$RoamingDir = Join-Path $env:APPDATA "mBrowser Project"
$LocalDir   = Join-Path $env:LOCALAPPDATA "mBrowser Project"
$BackupTag  = "mb-profile-backup-" + [guid]::NewGuid().ToString("N")
$BackupRoot = Join-Path $env:TEMP $BackupTag
$HadRoaming = Test-Path $RoamingDir
$HadLocal   = Test-Path $LocalDir

$CfgDir = Join-Path $RoamingDir "mBrowser\config"

$Utf8NoBom = New-Object System.Text.UTF8Encoding($false)

function Reset-CleanProfile([hashtable]$ConfigObj, [hashtable]$SessionObj = $null) {
    if (Test-Path $RoamingDir) { Remove-Item -Recurse -Force $RoamingDir -ErrorAction SilentlyContinue }
    if (Test-Path $LocalDir)   { Remove-Item -Recurse -Force $LocalDir -ErrorAction SilentlyContinue }
    New-Item -ItemType Directory -Path $CfgDir -Force | Out-Null
    [System.IO.File]::WriteAllText((Join-Path $CfgDir "config.json"), ($ConfigObj | ConvertTo-Json -Depth 6), $Utf8NoBom)
    if ($SessionObj) {
        [System.IO.File]::WriteAllText((Join-Path $CfgDir "session.json"), ($SessionObj | ConvertTo-Json -Depth 6), $Utf8NoBom)
    }
}

# Local Python HTTP server for tab tests
$HitsFile = Join-Path $env:TEMP ("mb-hits-" + [guid]::NewGuid().ToString("N") + ".txt")
$PortFile = Join-Path $env:TEMP ("mb-port-" + [guid]::NewGuid().ToString("N") + ".txt")
$SrvScript = Join-Path $env:TEMP ("mb-srv-" + [guid]::NewGuid().ToString("N") + ".py")
@'
import os, sys, threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

pages_dir, port_file, hits_file = Path(sys.argv[1]), Path(sys.argv[2]), Path(sys.argv[3])
hits_lock = threading.Lock()

def svg_img(path, w, h):
    hue = sum(path.encode()) % 360
    return f'<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}"><rect width="100%" height="100%" fill="hsl({hue},40%,70%)"/></svg>'.encode()

class H(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    def log_message(self, *a): pass
    def do_GET(self):
        path, _, query = self.path.partition("?")
        params = dict(p.split("=", 1) for p in query.split("&") if "=" in p)
        if path.endswith(".html"):
            with hits_lock:
                with open(hits_file, "a", encoding="utf-8") as f:
                    f.write(self.path + "\n")
        if path.startswith("/img/"):
            body = svg_img(path, int(params.get("w", "64")), int(params.get("h", "64")))
            self.send_response(200); self.send_header("Content-Type", "image/svg+xml"); self.send_header("Content-Length", str(len(body))); self.end_headers(); self.wfile.write(body); return
        name = path.lstrip("/") or "simple.html"
        fp = (pages_dir / name).resolve()
        if not fp.is_file():
            self.send_response(404); self.end_headers(); return
        body = fp.read_bytes().replace(b"{PORT}", str(self.server.server_port).encode())
        ct = {"html": "text/html; charset=utf-8", "css": "text/css", "js": "text/javascript"}.get(fp.suffix.lstrip("."), "application/octet-stream")
        self.send_response(200)
        self.send_header("Content-Type", ct)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

srv = ThreadingHTTPServer(("127.0.0.1", 0), H)
port_file.write_text(str(srv.server_address[1]), encoding="utf-8")
srv.serve_forever()
'@ | Set-Content -Path $SrvScript -Encoding UTF8

$SrvProc = Start-Process -FilePath "python" -ArgumentList @("`"$SrvScript`"", "`"$PagesDir`"", "`"$PortFile`"", "`"$HitsFile`"") -PassThru -WindowStyle Hidden
for ($i = 0; $i -lt 50; $i++) {
    if (Test-Path $PortFile) { break }
    Start-Sleep -Milliseconds 100
}
$Port = [int](Get-Content $PortFile -Raw).Trim()
Write-Host "Local benchmark HTTP server listening on http://127.0.0.1:$Port"

try {
    New-Item -ItemType Directory -Path $BackupRoot -Force | Out-Null
    if ($HadRoaming) { Move-Item -Path $RoamingDir -Destination (Join-Path $BackupRoot "roaming") -Force }
    if ($HadLocal)   { Move-Item -Path $LocalDir   -Destination (Join-Path $BackupRoot "local")   -Force }

    $binMb = [math]::Round((Get-Item $Binary).Length / 1MB, 2)
    Write-Host "=== [$Label] Binary: $binMb MB ==="

    $coldResults = @()
    $idle0Mem = $null; $idle0Cg = $null; $hits5 = 0; $mem5 = $null; $idle5Cg = $null; $switchCg = $null; $scrollCg = $null
    if (-not $OnlyTenTabs) {
    # 1. Cold start (1 warm-up + ColdRuns)
    for ($i = 0; $i -le $ColdRuns; $i++) {
        Reset-CleanProfile @{ onboardingCompleted = $true; performance = @{ hardwareAcceleration = $true; memorySaver = $true }; privacy = @{ adBlocker = $true }; updates = @{ autoCheck = $false } }
        $sw = [Diagnostics.Stopwatch]::StartNew()
        $p = Start-Process -FilePath $Binary -PassThru
        try {
            $pt = Wait-Painted $p $sw 20000 $false
            if ($i -eq 0) {
                Write-Host ("  cold warm-up: window={0}ms top_bar={1}ms" -f $pt.window_ms, $pt.top_bar_ms)
            } else {
                Write-Host ("  cold run {0}: window={1}ms top_bar={2}ms new_tab={3}ms" -f $i, $pt.window_ms, $pt.top_bar_ms, $pt.new_tab_ms)
                $coldResults += [pscustomobject]@{ window_ms = $pt.window_ms; top_bar_ms = $pt.top_bar_ms; new_tab_ms = $pt.new_tab_ms }
            }
        } finally { Stop-BrowserTree $p }
    }

    # 2. 0 tabs (idle): RAM + CPU 10s + GPU 10s
    Write-Host "--- Scenario: 0 tabs (idle) ---"
    Reset-CleanProfile @{ onboardingCompleted = $true; performance = @{ hardwareAcceleration = $true; memorySaver = $true }; privacy = @{ adBlocker = $true }; updates = @{ autoCheck = $false } }
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $p = Start-Process -FilePath $Binary -PassThru
    try {
        $pt = Wait-Painted $p $sw 20000 $false
        Start-Sleep -Seconds $SettleSeconds
        $idle0Mem = Get-Memory $p.Id
        $idle0Cg  = Measure-CpuGpuWindow $p.Id $SampleSeconds
        Write-Host ("  0 tabs idle: priv={0}MB (rust={1}MB, eng={2}MB) ws={3}MB procs={4} | cpu={5}% (rust={6}%) | gpu={7}% vram={8}MB" -f `
            $idle0Mem.private_mb, $idle0Mem.browser_private_mb, $idle0Mem.engine_private_mb, $idle0Mem.working_set_mb, $idle0Mem.processes, `
            $idle0Cg.total_cpu_pct, $idle0Cg.browser_cpu_pct, $idle0Cg.gpu_util_pct, $idle0Cg.gpu_dedicated_mb)
    } finally { Stop-BrowserTree $p }

    # 3. 5 active tabs: RAM + CPU idle 10s + GPU tab switching 10s + CPU scroll 10s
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
        $pt = Wait-Painted $p $sw 20000 $false
        Start-Sleep -Seconds 2
        # Click each of the 5 tabs directly in the top-bar WebView2 HWND (works regardless of foreground lock)
        $lw5 = [WinBench3]::ClientLogicalWidth($pt.hwnd)
        # Account for frameless window controls (138px + 4px margin + 6px gap = 148px) on the right
        $avail5 = $lw5 - 114.0 - 148.0
        $tabW5 = [math]::Min(200.0, [math]::Max(96.0, ($avail5 - 8.0) / 5.0))
        for ($k = 2; $k -le 5; $k++) {
            $tx = 8.0 + (($k - 1) * ($tabW5 + 2.0)) + ($tabW5 * 0.45)
            [WinBench3]::ClickTopBarLogical($pt.hwnd, $tx, 22.0)
            Start-Sleep -Milliseconds 1400
        }
        [WinBench3]::ClickTopBarLogical($pt.hwnd, 8.0 + ($tabW5 * 0.45), 22.0)
        Start-Sleep -Seconds $SettleSeconds
        $hits5 = if (Test-Path $HitsFile) { ((Get-Content $HitsFile) | Select-Object -Unique).Count } else { 0 }
        $mem5 = Get-Memory $p.Id
        $idle5Cg = Measure-CpuGpuWindow $p.Id $SampleSeconds
        Write-Host ("  5 tabs ({0}/5 loaded): priv={1}MB (rust={2}MB) ws={3}MB procs={4} | idle cpu={5}% gpu={6}%" -f `
            $hits5, $mem5.private_mb, $mem5.browser_private_mb, $mem5.working_set_mb, $mem5.processes, $idle5Cg.total_cpu_pct, $idle5Cg.gpu_util_pct)

        # Tab switching GPU test (10s)
        $hwndRef = $pt.hwnd
        $script:swIdx = 0
        $switchCg = Measure-CpuGpuWindow $p.Id $SampleSeconds {
            $script:swIdx = ($script:swIdx + 1) % 5
            $tx = 8.0 + ($script:swIdx * ($tabW5 + 2.0)) + ($tabW5 * 0.45)
            [WinBench3]::ClickTopBarLogical($hwndRef, $tx, 22.0)
            Start-Sleep -Milliseconds 420
        }
        Write-Host ("  5 tabs switching (10s): cpu={0}% gpu={1}% vram={2}MB" -f $switchCg.total_cpu_pct, $switchCg.gpu_util_pct, $switchCg.gpu_dedicated_mb)

        # Continuous scrolling CPU test (10s)
        [WinBench3]::ClickTopBarLogical($pt.hwnd, 8.0 + ($tabW5 * 0.45), 22.0)
        Start-Sleep -Milliseconds 300
        $script:scrollStep = 0
        $scrollCg = Measure-CpuGpuWindow $p.Id $SampleSeconds {
            $dir = if (($script:scrollStep % 40) -lt 20) { -240 } else { 240 }
            $script:scrollStep++
            [WinBench3]::ScrollAtClientCenter($hwndRef, $dir)
            Start-Sleep -Milliseconds 45
        }
        Write-Host ("  continuous scroll (10s): cpu={0}% (rust={1}%) gpu={2}%" -f $scrollCg.total_cpu_pct, $scrollCg.browser_cpu_pct, $scrollCg.gpu_util_pct)
    } finally { Stop-BrowserTree $p }
    } # end if (-not $OnlyTenTabs)

    # 4. 10 active tabs -> Sleep Now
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
        $pt = Wait-Painted $p $sw 20000 $false
        Start-Sleep -Seconds 2
        $lw = [WinBench3]::ClientLogicalWidth($pt.hwnd)
        # Available width for #tabs = lw - 16(pad) - 30(+) - 8(spacer) - 42(sleep pill) - 18(row gaps) - 148(window controls)
        $avail = $lw - 114.0 - 148.0
        $tabW = [math]::Min(200.0, [math]::Max(72.0, ($avail - 18.0) / 10.0))
        for ($k = 2; $k -le 10; $k++) {
            $tx = 8.0 + (($k - 1) * ($tabW + 2.0)) + ($tabW * 0.38)
            [WinBench3]::ClickTopBarLogical($pt.hwnd, $tx, 22.0)
            Start-Sleep -Milliseconds 1300
        }
        [WinBench3]::ClickTopBarLogical($pt.hwnd, 8.0 + ($tabW * 0.38), 22.0)
        Start-Sleep -Seconds $SettleSeconds
        $hits10 = if (Test-Path $HitsFile) { ((Get-Content $HitsFile) | Select-Object -Unique).Count } else { 0 }
        $mem10 = Get-Memory $p.Id
        Write-Host ("  10 tabs ({0}/10 loaded): priv={1}MB (rust={2}MB) ws={3}MB procs={4}" -f `
            $hits10, $mem10.private_mb, $mem10.browser_private_mb, $mem10.working_set_mb, $mem10.processes)

        # Click Sleep Now pill just left of the 138px frameless window controls (center ~ lw - 169, y = 22)
        [WinBench3]::ClickTopBarLogical($pt.hwnd, $lw - 169.0, 22.0)
        Start-Sleep -Seconds $SettleSeconds
        $mem10Sleep = Get-Memory $p.Id
        Write-Host ("  10 tabs after Sleep Now: priv={0}MB (rust={1}MB) ws={2}MB procs={3}" -f `
            $mem10Sleep.private_mb, $mem10Sleep.browser_private_mb, $mem10Sleep.working_set_mb, $mem10Sleep.processes)
    } finally { Stop-BrowserTree $p }

    # 5. 50-tab open/close churn (memory leak verification for Rust process)
    $churnMemBefore = $null; $churnMemAfter = $null
    if (-not $OnlyTenTabs) {
        Write-Host "--- Scenario: 50-tab open/close churn (leak check) ---"
        Reset-CleanProfile @{ onboardingCompleted = $true; performance = @{ hardwareAcceleration = $true; memorySaver = $true }; privacy = @{ adBlocker = $true }; updates = @{ autoCheck = $false } }
        $sw = [Diagnostics.Stopwatch]::StartNew()
        $p = Start-Process -FilePath $Binary -PassThru
        try {
            $pt = Wait-Painted $p $sw 20000 $false
            Start-Sleep -Seconds 3
            $churnMemBefore = Get-Memory $p.Id
            for ($c = 1; $c -le 50; $c++) {
                # Click '+' new tab button (after 1st tab of 200px + 8px pad + 6px gap => x=229, y=22)
                [WinBench3]::ClickTopBarLogical($pt.hwnd, 229.0, 22.0)
                Start-Sleep -Milliseconds 50
                # Middle-click 2nd tab (x=300, y=22) to close it
                [WinBench3]::MiddleClickTopBarLogical($pt.hwnd, 300.0, 22.0)
                Start-Sleep -Milliseconds 50
            }
            Start-Sleep -Seconds 4
            $churnMemAfter = Get-Memory $p.Id
            Write-Host ("  50-tab churn: rust priv {0}MB -> {1}MB (delta {2}MB) | total priv {3}MB -> {4}MB" -f `
                $churnMemBefore.browser_private_mb, $churnMemAfter.browser_private_mb, `
                [math]::Round($churnMemAfter.browser_private_mb - $churnMemBefore.browser_private_mb, 2), `
                $churnMemBefore.private_mb, $churnMemAfter.private_mb)
        } finally { Stop-BrowserTree $p }
    }

    $result = [ordered]@{
        label     = $Label
        date      = (Get-Date -Format "yyyy-MM-dd HH:mm:ss")
        binary_mb = $binMb
        cold_start = [ordered]@{
            window_ms  = Median ($coldResults | ForEach-Object { $_.window_ms })
            top_bar_ms = Median ($coldResults | ForEach-Object { $_.top_bar_ms })
            new_tab_ms = Median ($coldResults | ForEach-Object { $_.new_tab_ms })
            runs       = $coldResults
        }
        idle_0_tabs = [ordered]@{
            memory  = $idle0Mem
            cpu_gpu = $idle0Cg
        }
        active_5_tabs = [ordered]@{
            loaded      = "$hits5/5"
            memory      = $mem5
            idle_cg     = $idle5Cg
            switch_cg   = $switchCg
            scroll_cg   = $scrollCg
        }
        active_10_tabs = [ordered]@{
            loaded          = "$hits10/10"
            memory          = $mem10
            after_sleep_now = $mem10Sleep
        }
        churn_50_tabs = [ordered]@{
            before = $churnMemBefore
            after  = $churnMemAfter
        }
    }

    $outPath = Join-Path $PSScriptRoot "results\$Label-windows.json"
    New-Item -ItemType Directory -Path (Split-Path $outPath) -Force | Out-Null
    [System.IO.File]::WriteAllText($outPath, ($result | ConvertTo-Json -Depth 8), $Utf8NoBom)
    Write-Host "=== Saved results to $outPath ==="
} catch {
    Write-Host ("ERROR at line {0}: {1}`nLine: {2}`nStack: {3}" -f $_.InvocationInfo.ScriptLineNumber, $_.Exception.Message, $_.InvocationInfo.Line, $_.ScriptStackTrace)
    throw
} finally {
    if ($SrvProc -and -not $SrvProc.HasExited) { Stop-Process -Id $SrvProc.Id -Force -ErrorAction SilentlyContinue }
    Remove-Item -Force $HitsFile, $PortFile, $SrvScript -ErrorAction SilentlyContinue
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
