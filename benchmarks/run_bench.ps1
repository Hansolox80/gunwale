# Windows benchmark: cold start (window mapped, top bar painted, new tab painted),
# memory of the browser process tree (idle New Tab), and optional page-load timing.
#
#   powershell -ExecutionPolicy Bypass -File benchmarks\run_bench.ps1 -Binary target\release\gunwale.exe -Label phase2 -HardwareAcceleration on
#
# What it measures (matching bench.py definitions):
#   * Finds the real Gunwale top-level window (title contains "Gunwale", >= 400x300)
#     rather than Process.MainWindowHandle (which on Windows 11 can return the 50x50
#     UAC_InputIndicatorOverlayWnd helper window).
#   * Captures window pixels with PrintWindow(PW_RENDERFULLCONTENT) so measurements
#     do not depend on mouse/keyboard focus or foreground Z-order.
#   * Memory = browser process + EVERY descendant process (msedgewebview2.exe helpers),
#     summed. Windows has no PSS, so headline memory is "Working Set - Private";
#     plain Working Set sum is reported alongside it.
#   * Page load (when python is available and -SkipPageLoad is not set) uses the
#     same local HTTP server + Navigation Timing API /report protocol as bench.py.
param(
    [Parameter(Mandatory = $true)][string]$Binary,
    [string]$Label = "current",
    [int]$Runs = 5,
    [int]$PageRuns = 3,
    [int]$SettleSeconds = 6,
    [ValidateSet("on", "off")][string]$HardwareAcceleration = "on",
    [ValidateSet("on", "off")][string]$AdBlocker = "on",
    [switch]$SkipPageLoad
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
public static class WinBench {
    public delegate bool EnumProc(IntPtr h, IntPtr l);
    [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc p, IntPtr l);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowText(IntPtr h, StringBuilder sb, int n);
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr hdc, uint flags);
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
}
"@

$BgSurface = [System.Drawing.Color]::FromArgb(0x16, 0x19, 0x1F)
$BgPage    = [System.Drawing.Color]::FromArgb(0x0D, 0x0F, 0x12)

function Color-Near($c, $target, [int]$tol = 4) {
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
    $browserPriv = 0.0; $enginePriv = 0.0
    $totalPriv = 0.0; $totalWs = 0.0; $n = 0
    foreach ($id in $ids) {
        $p = Get-Process -Id $id -ErrorAction SilentlyContinue
        if (-not $p) { continue }
        $n++
        $totalWs += $p.WorkingSet64
        $inst = Get-CimInstance Win32_PerfFormattedData_PerfProc_Process -Filter "IDProcess = $id" -ErrorAction SilentlyContinue
        $priv = if ($inst) { [double]$inst.WorkingSetPrivate } else { [double]$p.PrivateMemorySize64 }
        $totalPriv += $priv
        if ($id -eq $RootPid) { $browserPriv += $priv } else { $enginePriv += $priv }
    }
    [pscustomobject]@{
        processes          = $n
        browser_private_mb = [math]::Round($browserPriv / 1MB, 1)
        engine_private_mb  = [math]::Round($enginePriv / 1MB, 1)
        private_mb         = [math]::Round($totalPriv / 1MB, 1)
        working_set_mb     = [math]::Round($totalWs / 1MB, 1)
    }
}

function Start-Browser([string]$SessionJson) {
    $home_ = Join-Path $env:TEMP ("mb-bench-" + [guid]::NewGuid().ToString("N"))
    New-Item -ItemType Directory -Path "$home_\config\gunwale\config" -Force | Out-Null
    New-Item -ItemType Directory -Path "$home_\local" -Force | Out-Null
    $cfg = @{
        performance = @{ hardwareAcceleration = ($HardwareAcceleration -eq "on") }
        privacy     = @{ adBlocker = ($AdBlocker -eq "on") }
    }
    ($cfg | ConvertTo-Json -Depth 5) | Set-Content "$home_\config\gunwale\config\config.json"
    if ($SessionJson) { $SessionJson | Set-Content "$home_\config\gunwale\config\session.json" }
    # Windows asks the system for the folders, not these variables: only the first one keeps the
    # profile of the person who runs this out of it.
    $env:MB_PROFILE_DIR = "$home_\config\gunwale"
    $env:APPDATA = "$home_\config"
    $env:LOCALAPPDATA = "$home_\local"
    $t0 = [Diagnostics.Stopwatch]::StartNew()
    $proc = Start-Process -FilePath $Binary -PassThru
    [pscustomobject]@{ Proc = $proc; Home = $home_; Clock = $t0 }
}

function Capture-Window($hwnd) {
    $r = New-Object WinBench+RECT
    if (-not [WinBench]::GetWindowRect($hwnd, [ref]$r)) { return $null }
    $w = $r.R - $r.L; $h = $r.B - $r.T
    if ($w -le 0 -or $h -le 0) { return $null }
    $bmp = New-Object System.Drawing.Bitmap $w, $h
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $hdc = $g.GetHdc()
    try {
        $ok = [WinBench]::PrintWindow($hwnd, $hdc, 2)
    } finally {
        $g.ReleaseHdc($hdc)
        $g.Dispose()
    }
    if (-not $ok) { $bmp.Dispose(); return $null }
    $bmp
}

function Wait-Painted($b, [int]$TimeoutMs = 20000) {
    $windowMs = $null
    $topBarMs = $null
    $newTabMs = $null
    $hwnd = [IntPtr]::Zero
    while ($b.Clock.ElapsedMilliseconds -lt $TimeoutMs) {
        if ($b.Proc.HasExited) { break }
        if ($hwnd -eq [IntPtr]::Zero) {
            $hwnd = [WinBench]::FindMainWindow([uint32]$b.Proc.Id)
            if ($hwnd -ne [IntPtr]::Zero) { $windowMs = $b.Clock.ElapsedMilliseconds }
        }
        if ($hwnd -ne [IntPtr]::Zero) {
            $bmp = Capture-Window $hwnd
            if ($bmp) {
                try {
                    $cx = [int]($bmp.Width / 2)
                    if ($null -eq $topBarMs) {
                        $maxY = [math]::Min(140, $bmp.Height)
                        for ($y = 0; $y -lt $maxY; $y++) {
                            if (Color-Near ($bmp.GetPixel($cx, $y)) $BgSurface 4) {
                                $topBarMs = $b.Clock.ElapsedMilliseconds
                                break
                            }
                        }
                    }
                    if ($null -eq $newTabMs -and $bmp.Height -gt 200) {
                        # New Tab content area renders either the surface search box (#16191F)
                        # or the themed page background (#0D0F12).
                        $sampleY = [int]($bmp.Height * 0.45)
                        $c = $bmp.GetPixel($cx, $sampleY)
                        if ((Color-Near $c $BgSurface 4) -or (Color-Near $c $BgPage 4)) {
                            $newTabMs = $b.Clock.ElapsedMilliseconds
                        }
                    }
                } finally {
                    $bmp.Dispose()
                }
                if ($null -ne $topBarMs -and $null -ne $newTabMs) { break }
            }
        }
        Start-Sleep -Milliseconds 10
    }
    [pscustomobject]@{
        window_ms  = $windowMs
        top_bar_ms = $topBarMs
        new_tab_ms = $newTabMs
        painted_ms = if ($null -ne $topBarMs) { $topBarMs } else { $windowMs }
    }
}

function Stop-Browser($b) {
    Get-Descendants $b.Proc.Id | Sort-Object -Descending | ForEach-Object { Stop-Process -Id $_ -Force -ErrorAction SilentlyContinue }
    Start-Sleep -Milliseconds 500
    Remove-Item -Recurse -Force $b.Home -ErrorAction SilentlyContinue
}

function Median($values) {
    $clean = @($values | Where-Object { $null -ne $_ } | Sort-Object)
    if ($clean.Count -eq 0) { return $null }
    $clean[[int][math]::Floor(($clean.Count - 1) / 2)]
}

Write-Host "Running Windows benchmark: label=$Label hwaccel=$HardwareAcceleration adblock=$AdBlocker runs=$Runs"
$startup = @()
for ($i = 0; $i -le $Runs; $i++) {
    $b = Start-Browser $null
    try {
        $paint = Wait-Painted $b
        Start-Sleep -Seconds $SettleSeconds
        $mem = Get-Memory $b.Proc.Id
    } finally { Stop-Browser $b }
    if ($i -eq 0) {
        Write-Host ("  warm-up discarded (window {0} ms, top bar {1} ms, new tab {2} ms, {3} procs)" -f $paint.window_ms, $paint.top_bar_ms, $paint.new_tab_ms, $mem.processes)
        continue
    }
    Write-Host ("  run {0}: window {1} ms, top bar {2} ms, new tab {3} ms, private {4} MB (browser {5} + engine {6}), ws {7} MB, {8} processes" -f $i, $paint.window_ms, $paint.top_bar_ms, $paint.new_tab_ms, $mem.private_mb, $mem.browser_private_mb, $mem.engine_private_mb, $mem.working_set_mb, $mem.processes)
    $startup += [pscustomobject]@{
        window_ms  = $paint.window_ms
        top_bar_ms = $paint.top_bar_ms
        new_tab_ms = $paint.new_tab_ms
        painted_ms = $paint.painted_ms
        memory     = $mem
    }
}

$pageload = $null
if (-not $SkipPageLoad) {
    $pyCmd = Get-Command python -ErrorAction SilentlyContinue
    if ($pyCmd) {
        Write-Host "Running page-load benchmark (simple.html, heavy.html)..."
        $tmpJson = Join-Path $env:TEMP ("mb-pageload-" + [guid]::NewGuid().ToString("N") + ".json")
        $pyScript = @'
import json, os, shutil, statistics, subprocess, sys, tempfile, threading, time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

binary, pages_dir, out_file, hwaccel, adblock, runs_s = sys.argv[1:7]
runs = int(runs_s)
PAGES = Path(pages_dir).resolve()
AD_SCRIPT = b"""(function(){var t=Date.now();while(Date.now()-t<25){}var i=new Image();i.src='/track/beacon.gif?delay=200&r='+Math.random();})();"""
AD_FRAME = b"<!doctype html><body style='margin:0;background:#fc0'><script src='/pagead/frame.js?delay=300'></script>Ad</body>"
PIXEL_GIF = bytes.fromhex("47494638396101000100800000ffffff00000021f90401000000002c00000000010001000002024401003b")

def svg_image(path, w, h):
    hue = sum(path.encode()) % 360
    return (f'<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}"><rect width="100%" height="100%" fill="hsl({hue},40%,70%)"/></svg>').encode()

class Server:
    def __init__(self):
        self.reports = []
        self.cond = threading.Condition()
        server = self
        class H(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"
            def log_message(self, *a): pass
            def _send(self, code, ctype, body, cache=True):
                self.send_response(code); self.send_header("Content-Type", ctype); self.send_header("Content-Length", str(len(body)))
                if cache: self.send_header("Cache-Control", "max-age=3600")
                self.end_headers(); self.wfile.write(body)
            def do_POST(self):
                length = int(self.headers.get("Content-Length") or 0)
                data = self.rfile.read(length)
                if self.path == "/report":
                    try: rep = json.loads(data)
                    except ValueError: rep = None
                    if rep:
                        with server.cond: server.reports.append(rep); server.cond.notify_all()
                self._send(204, "text/plain", b"", cache=False)
            def do_GET(self):
                path, _, query = self.path.partition("?")
                params = dict(p.split("=", 1) for p in query.split("&") if "=" in p)
                delay = int(params.get("delay", "0"))
                if delay: time.sleep(delay / 1000)
                if path.startswith("/img/"): return self._send(200, "image/svg+xml", svg_image(path, int(params.get("w", "64")), int(params.get("h", "64"))))
                if path.startswith("/pagead/") or path.startswith("/gtag/") or path == "/analytics.js": return self._send(200, "text/javascript", AD_SCRIPT)
                if path.startswith("/ads/"): return self._send(200, "text/html", AD_FRAME)
                if path.startswith("/track/"): return self._send(200, "image/gif", PIXEL_GIF)
                name = path.lstrip("/") or "simple.html"
                f = (PAGES / name).resolve()
                if PAGES not in f.parents or not f.is_file(): return self._send(404, "text/plain", b"not found")
                body = f.read_bytes().replace(b"{PORT}", str(server.port).encode())
                ctype = {"html": "text/html; charset=utf-8", "css": "text/css", "js": "text/javascript"}.get(f.suffix.lstrip("."), "application/octet-stream")
                self._send(200, ctype, body, cache=f.suffix != ".html")
        self.httpd = ThreadingHTTPServer(("127.0.0.1", 0), H)
        self.httpd.daemon_threads = True
        self.httpd.handle_error = lambda *_: None
        self.port = self.httpd.server_address[1]
        threading.Thread(target=self.httpd.serve_forever, daemon=True).start()
    def url(self, p): return f"http://127.0.0.1:{self.port}/{p}"
    def clear(self):
        with self.cond: self.reports.clear()
    def wait_report(self, page, timeout=35):
        end = time.time() + timeout
        with self.cond:
            while True:
                for i, r in enumerate(self.reports):
                    if r.get("page") == "/" + page: return self.reports.pop(i)
                left = end - time.time()
                if left <= 0: return None
                self.cond.wait(left)

def kill_tree(pid):
    subprocess.run(["taskkill", "/F", "/T", "/PID", str(pid)], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)

srv = Server()
out = {}
for page in ("simple.html", "heavy.html"):
    rounds = []
    for i in range(runs):
        srv.clear()
        home = tempfile.mkdtemp(prefix="mb-pl-")
        cfg_dir = Path(home) / "config" / "gunwale" / "config"
        cfg_dir.mkdir(parents=True, exist_ok=True)
        (Path(home) / "local").mkdir(parents=True, exist_ok=True)
        (cfg_dir / "config.json").write_text(json.dumps({
            "performance": {"hardwareAcceleration": hwaccel == "on"},
            "privacy": {"adBlocker": adblock == "on"},
        }))
        (cfg_dir / "session.json").write_text(json.dumps({
            "tabs": [{"url": srv.url(page), "title": "", "pinned": False}],
            "activeIndex": 0,
        }))
        env = os.environ.copy()
        env["MB_PROFILE_DIR"] = str(cfg_dir.parent)
        env["APPDATA"] = str(Path(home) / "config")
        env["LOCALAPPDATA"] = str(Path(home) / "local")
        proc = subprocess.Popen([binary], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        try:
            rep = srv.wait_report(page, timeout=35)
        finally:
            kill_tree(proc.pid)
            time.sleep(0.5)
            shutil.rmtree(home, ignore_errors=True)
        if not rep:
            print(f"  {page} run {i+1}: timeout", flush=True)
            continue
        print(f"  {page} run {i+1}: DCL {rep['dcl']:.0f} ms, load {rep['load']:.0f} ms, {rep['resources']} subresources", flush=True)
        rounds.append(rep)
    med = lambda k: round(statistics.median(r[k] for r in rounds), 1) if rounds else None
    out[page] = {"runs": rounds, "dcl_ms": med("dcl"), "load_ms": med("load"), "resources": med("resources")}
Path(out_file).write_text(json.dumps(out))
'@
        $pyFile = Join-Path $env:TEMP ("mb-pageload-" + [guid]::NewGuid().ToString("N") + ".py")
        $pyScript | Set-Content -Path $pyFile -Encoding UTF8
        try {
            & python $pyFile $Binary $PagesDir $tmpJson $HardwareAcceleration $AdBlocker $PageRuns
            if (Test-Path $tmpJson) {
                $pageload = Get-Content $tmpJson -Raw | ConvertFrom-Json
            }
        } finally {
            Remove-Item -Force $pyFile, $tmpJson -ErrorAction SilentlyContinue
        }
    } else {
        Write-Warning "python not found; skipping page-load benchmark"
    }
}

$result = [ordered]@{
    label                 = $Label
    platform              = "windows"
    hardware_acceleration = $HardwareAcceleration
    ad_blocker            = $AdBlocker
    date                  = (Get-Date -Format "yyyy-MM-dd HH:mm:ss")
    binary_mb             = [math]::Round((Get-Item $Binary).Length / 1MB, 2)
    startup               = [ordered]@{
        runs               = $startup
        window_ms          = Median ($startup | ForEach-Object { $_.window_ms })
        top_bar_ms         = Median ($startup | ForEach-Object { $_.top_bar_ms })
        new_tab_ms         = Median ($startup | ForEach-Object { $_.new_tab_ms })
        painted_ms         = Median ($startup | ForEach-Object { $_.painted_ms })
        browser_private_mb = Median ($startup | ForEach-Object { $_.memory.browser_private_mb })
        engine_private_mb  = Median ($startup | ForEach-Object { $_.memory.engine_private_mb })
        private_mb         = Median ($startup | ForEach-Object { $_.memory.private_mb })
        working_set_mb     = Median ($startup | ForEach-Object { $_.memory.working_set_mb })
        processes          = Median ($startup | ForEach-Object { $_.memory.processes })
    }
}
if ($pageload) {
    $result["pageload"] = $pageload
}

$out = Join-Path $PSScriptRoot "results\$Label-windows-hwaccel-$HardwareAcceleration.json"
New-Item -ItemType Directory -Path (Split-Path $out) -Force | Out-Null
($result | ConvertTo-Json -Depth 8) | Set-Content -Path $out -Encoding UTF8
Write-Host "wrote $out"
