#!/usr/bin/env python3
"""Memory of other browsers with the same method as bench.py (Linux only).

Sums PSS (/proc/<pid>/smaps_rollup) of the browser plus ALL descendants, 6 s
after launch, median of N runs, fresh profile every run, same Xvfb display.
Scenarios: idle (blank start page) and 5 identical local pages in 5 tabs.
Runs are windowed (a visible X11 window is required, checked per run). Usage: compare_browsers.py NAME BINARY [--gpu off] [--runs 3]  (prints JSON)
"""
import json, os, shutil, statistics, subprocess, sys, tempfile, time, http.server, threading, functools

def pss_tree(root):
    kids = {}
    for p in os.listdir('/proc'):
        if p.isdigit():
            try:
                pp = int(open(f'/proc/{p}/stat').read().rsplit(')', 1)[1].split()[1])
                kids.setdefault(pp, []).append(int(p))
            except Exception:
                pass
    todo, seen = [root], []
    while todo:
        x = todo.pop(); seen.append(x); todo += kids.get(x, [])
    tot = 0
    for p in seen:
        try:
            for l in open(f'/proc/{p}/smaps_rollup'):
                if l.startswith('Pss:'):
                    tot += int(l.split()[1])
        except Exception:
            pass
    return tot / 1024, len(seen)

def run(binary, urls, gpu, settle=6):
    prof = tempfile.mkdtemp()
    args = [binary, f'--user-data-dir={prof}', '--no-first-run', '--no-default-browser-check',
            '--disable-component-update', '--disable-background-networking', '--no-sandbox',
            '--window-size=1280,800'] + (['--disable-gpu'] if gpu == 'off' else []) + urls
    p = subprocess.Popen(args, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, preexec_fn=os.setsid)
    time.sleep(settle)
    # Only count a run that is really in a windowed GUI session: at least one
    # visible top-level window must belong to the browser's process tree.
    wins = visible_windows(p.pid)
    s = sorted(pss_tree(p.pid)[0] for _ in range(3) if not time.sleep(1))
    m = s[1]
    os.killpg(p.pid, 9); shutil.rmtree(prof, ignore_errors=True)
    if wins == 0:
        raise RuntimeError('no visible window: not a GUI run')
    return m, wins

def visible_windows(root):
    pids = set()
    for p in os.listdir('/proc'):
        if p.isdigit():
            try:
                pp = int(open(f'/proc/{p}/stat').read().rsplit(')', 1)[1].split()[1])
                pids.add(int(p))
            except Exception:
                pass
    tree, todo = set(), [root]
    kids = {}
    for p in pids:
        try:
            pp = int(open(f'/proc/{p}/stat').read().rsplit(')', 1)[1].split()[1])
            kids.setdefault(pp, []).append(p)
        except Exception:
            pass
    while todo:
        x = todo.pop(); tree.add(x); todo += kids.get(x, [])
    n = 0
    for t in tree:
        r = subprocess.run(['xdotool', 'search', '--onlyvisible', '--pid', str(t)],
                           capture_output=True, text=True)
        n += len([w for w in r.stdout.split() if w])
    return n

if __name__ == '__main__':
    name, binary = sys.argv[1], sys.argv[2]
    gpu = sys.argv[sys.argv.index('--gpu') + 1] if '--gpu' in sys.argv else 'on'
    runs = int(sys.argv[sys.argv.index('--runs') + 1]) if '--runs' in sys.argv else 3
    root = os.environ.get('SITE5', os.path.join(os.path.dirname(os.path.abspath(__file__)), 'pages'))
    h = functools.partial(http.server.SimpleHTTPRequestHandler, directory=root)
    h.log_message = lambda *a: None
    srv = http.server.ThreadingHTTPServer(('127.0.0.1', 8791), h)
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    five = [f'http://127.0.0.1:8791/tab{i}.html' for i in range(1, 6)]
    out = {'name': name, 'binary': binary, 'gpu': gpu,
           'idle_mb': [], 'five_tabs_mb': []}
    for _ in range(runs):
        m, w = run(binary, ['about:blank'], gpu)
        out['idle_mb'].append(round(m, 1)); out.setdefault('idle_visible_windows', []).append(w)
        m, w = run(binary, five, gpu)
        out['five_tabs_mb'].append(round(m, 1)); out.setdefault('five_visible_windows', []).append(w)
    out['idle_median'] = statistics.median(out['idle_mb'])
    out['five_tabs_median'] = statistics.median(out['five_tabs_mb'])
    print(json.dumps(out))
