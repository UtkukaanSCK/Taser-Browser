"""Measures a release taser.exe on Windows: start-up, and memory and processor
time with tabs open. Prints the numbers; needs `pip install psutil`.

    python build/measure.py start [runs] name=path\\to\\taser.exe ...
    python build/measure.py tabs [minutes] path\\to\\taser.exe

Each program gets a scratch profile under %TEMP%, never the real one. `start` runs the
programs in turn, 8 s apart (docs/development.md "Startup timing"). `tabs`
opens ten pages of a local server, measures, minimizes the window, measures,
and puts it back for as many minutes as asked, so that tabs fall asleep.
"""
import ctypes
import ctypes.wintypes as wt
import http.server
import json
import os
import statistics
import subprocess
import sys
import tempfile
import threading
import time

import psutil

PAGE = """<!doctype html><title>Page %(n)s</title><style>body{background:#fff}</style>
<canvas id=c width=800 height=400></canvas><div id=d></div><script>
// About 30 MB of live objects and as much garbage, 3000 elements, a timer
// and an animation: a page such as a mail or news site leaves open.
const keep=[];for(let i=0;i<300000;i++)keep.push({i,s:"row "+i,a:[i,i+1]});
let junk=[];for(let i=0;i<300000;i++)junk.push({i,s:"junk"+i,a:[i]});junk=null;
for(let i=0;i<3000;i++){const p=document.createElement("p");p.textContent="Line "+i;d.append(p)}
let t=0;setInterval(()=>{t+=keep[t%%keep.length].i},100);
const x=c.getContext("2d");(function f(){x.fillStyle="hsl("+(t++%%360)+",50%%,50%%)";
x.fillRect(Math.random()*800,Math.random()*400,50,50);requestAnimationFrame(f)})();
</script>"""


class Pages(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        body = (PAGE % {"n": self.path.strip("/")}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "text/html")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *_):
        pass


def scratch():
    """An environment with a profile of its own: no first-run download, tabs
    asleep after five minutes."""
    root = tempfile.mkdtemp(prefix="taser-measure-")
    os.makedirs(os.path.join(root, "Taser"))
    with open(os.path.join(root, "Taser", "settings.json"), "w") as f:
        json.dump({"v": 1, "first_run_ublock": False, "updates": False, "sleep_tabs": "5m"}, f)
    return dict(os.environ, LOCALAPPDATA=root, APPDATA=root), root


def start(runs, programs):
    made = {name: (exe, *scratch()) for name, exe in programs}
    seen = {name: {} for name in made}
    for run in range(runs + 1):
        for name, (exe, env, root) in made.items():
            out = os.path.join(root, "timing-%d.txt" % run)
            subprocess.run([exe], env=dict(env, XB_TIMING=out, XB_TIMING_QUIT="1"), timeout=90, check=False)
            time.sleep(8)
            # The first run makes the profile: a warm-up.
            for line in open(out).read().split("\n") if run else []:
                if line:
                    label, ms = line.rsplit(" ", 1)
                    seen[name].setdefault(label, []).append(float(ms))
    for name, labels in seen.items():
        for label, ms in labels.items():
            print("%-10s %-22s median %6.0f  min %6.0f  max %6.0f  (%d)" % (
                name, label, statistics.median(ms), min(ms), max(ms), len(ms)), flush=True)


def tree(pid):
    try:
        top = psutil.Process(pid)
        return [top, *top.children(recursive=True)]
    except psutil.Error:
        return []


def kind(p):
    line = p.cmdline()
    of = [a.split("=", 1)[1] for a in line if a.startswith("--type=")]
    sub = [a.split("=", 1)[1].split(".")[0] for a in line if a.startswith("--utility-sub-type=")]
    return (sub or of or ["browser" if "webview" in p.name().lower() else "taser"])[0]


def measure(pid, what, seconds=15):
    """Memory now, then processor time over `seconds`."""
    rows, before = {}, {}
    for p in tree(pid):
        try:
            full, k = p.memory_full_info(), kind(p)
            n, uss, private = rows.get(k, (0, 0, 0))
            rows[k] = (n + 1, uss + full.uss, private + full.private)
            before[p] = (k, sum(p.cpu_times()[:2]))
        except psutil.Error:
            pass
    time.sleep(seconds)
    cpu = {}
    for p, (k, t) in before.items():
        try:
            cpu[k] = cpu.get(k, 0) + sum(p.cpu_times()[:2]) - t
        except psutil.Error:
            pass
    mb = 1024 * 1024
    print("== %s: %d processes, %.0f MB in use, %.0f MB committed, %.1f%% of one core" % (
        what, sum(r[0] for r in rows.values()), sum(r[1] for r in rows.values()) / mb,
        sum(r[2] for r in rows.values()) / mb, 100 * sum(cpu.values()) / seconds))
    for k, (n, uss, private) in sorted(rows.items(), key=lambda r: -r[1][1]):
        print("   %-16s x%-2d %6.0f MB %6.0f MB %6.1f%%" % (
            k, n, uss / mb, private / mb, 100 * cpu.get(k, 0) / seconds), flush=True)


def window_of(pid):
    found = []

    @ctypes.WINFUNCTYPE(wt.BOOL, wt.HWND, wt.LPARAM)
    def look(hwnd, _):
        owner = wt.DWORD()
        ctypes.windll.user32.GetWindowThreadProcessId(hwnd, ctypes.byref(owner))
        if owner.value == pid and ctypes.windll.user32.IsWindowVisible(hwnd):
            found.append(hwnd)
        return True

    ctypes.windll.user32.EnumWindows(look, 0)
    return found


def tabs(minutes, exe):
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Pages)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    env, _ = scratch()
    taser = subprocess.Popen([exe], env=env)
    try:
        time.sleep(15)
        measure(taser.pid, "a new tab")
        for n in range(10):
            subprocess.run([exe, "http://127.0.0.1:%d/%d" % (server.server_port, n)], env=env, timeout=30, check=False)
            time.sleep(1)
        time.sleep(15)
        measure(taser.pid, "ten more tabs")
        windows = window_of(taser.pid)
        print("windows:", len(windows))
        for w in windows:
            ctypes.windll.user32.ShowWindow(w, 6)
        time.sleep(10)
        measure(taser.pid, "minimized")
        for w in windows:
            ctypes.windll.user32.ShowWindow(w, 9)
        time.sleep(5)
        measure(taser.pid, "restored")
        time.sleep(minutes * 60)
        measure(taser.pid, "after %g minutes" % minutes)
    finally:
        for p in reversed(tree(taser.pid)):
            try:
                p.kill()
            except psutil.Error:
                pass


if __name__ == "__main__":
    what, args = sys.argv[1], sys.argv[2:]
    many = args.pop(0) if args[0].replace(".", "").isdigit() else "10" if what == "start" else "6"
    if what == "start":
        start(int(many), [a.split("=", 1) for a in args])
    else:
        tabs(float(many), args[0])
