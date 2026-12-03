#!/usr/bin/env python3
"""mojia-web 的端到端验收脚本（无头 Xvfb + XTEST，不需要人点）。

    python3 scripts/web-acceptance.py                # 用 :99（没有就自己起 Xvfb）
    python3 scripts/web-acceptance.py --display :1    # 在真实会话里跑（窗口会被别的窗口挡住，不推荐）
    python3 scripts/web-acceptance.py --keep-logs     # 保留 /tmp/mojia-web-accept/*.log

为什么要有它：这个仓库里的 GUI 改动（标签/分屏/查找/下载/休眠）靠手点很难回归，
而"读 session.json / bookmarks.json / downloads.json + 匹配日志"是稳定、可自动化的。

依赖：`cargo build -p mojia-web`、Xvfb、libXtst（ctypes 调用，无需 python-xlib）。
"""

import argparse
import ctypes
import json
import os
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import wave
import math
import struct

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BIN = os.path.join(ROOT, "target/debug/mojia-web")
WORK = "/tmp/mojia-web-accept"
PORT = 8131

X = ctypes.CDLL("libX11.so.6")
XT = ctypes.CDLL("libXtst.so.6")
X.XOpenDisplay.restype = ctypes.c_void_p
X.XStringToKeysym.restype = ctypes.c_ulong
X.XKeysymToKeycode.restype = ctypes.c_ubyte

display = os.environ.get("DISPLAY", ":99")
d = None
root = None

# ── 环境 ────────────────────────────────────────────────────────────────


def ensure_xvfb() -> None:
    global display
    if "DISPLAY" in os.environ and os.environ["DISPLAY"].startswith(":"):
        display = os.environ["DISPLAY"]
    probe = subprocess.run(["xdpyinfo"], capture_output=True, env={"DISPLAY": display, "PATH": "/usr/bin:/bin"})
    if probe.returncode == 0:
        return
    display = ":99"
    subprocess.Popen(
        ["Xvfb", display, "-screen", "0", "1400x900x24"],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    for _ in range(50):
        time.sleep(0.1)
        if subprocess.run(["xdpyinfo"], capture_output=True,
                          env={"DISPLAY": display, "PATH": "/usr/bin:/bin"}).returncode == 0:
            return
    raise SystemExit("起不来 Xvfb")


def connect() -> None:
    global d, root
    d = X.XOpenDisplay(display.encode())
    if not d:
        raise SystemExit(f"连不上 X display {display}")
    root = X.XDefaultRootWindow(ctypes.c_void_p(d))


def make_site() -> str:
    """本地站点：权限页 + 1MB 下载文件 + 音频页"""
    site = os.path.join(WORK, "site")
    os.makedirs(site, exist_ok=True)
    with open(os.path.join(site, "index.html"), "w") as f:
        f.write(
            """<!doctype html><meta charset="utf-8"><title>验收页</title>
<body style="font-family:sans-serif;padding:40px">
<h1>权限 &amp; 下载验收</h1><p id="geo">geolocation: 等待…</p>
<p><a href="file.bin">下载 file.bin（1MB）</a></p>
<script>navigator.geolocation.getCurrentPosition(
  p => document.getElementById('geo').textContent = 'geolocation: 允许',
  e => document.getElementById('geo').textContent = 'geolocation: 拒绝/失败 ' + e.message);</script>
</body>"""
        )
    with open(os.path.join(site, "plain.html"), "w") as f:
        f.write(
            """<!doctype html><meta charset="utf-8"><title>普通页</title>
<body style="font-family:sans-serif;padding:40px">
<h1>普通验收页</h1><p>不请求任何权限。</p>
<p><a href="file.bin">下载 file.bin（1MB）</a></p></body>"""
        )
    with open(os.path.join(site, "file.bin"), "wb") as f:
        f.write(os.urandom(1024 * 1024))
    with wave.open(os.path.join(site, "tone.wav"), "w") as f:
        f.setnchannels(1)
        f.setsampwidth(2)
        f.setframerate(22050)
        f.writeframes(b"".join(struct.pack("<h", int(8000 * math.sin(2 * math.pi * 440 * t / 22050)))
                               for t in range(22050 * 2)))
    with open(os.path.join(site, "audio.html"), "w") as f:
        f.write(
            """<!doctype html><meta charset="utf-8"><title>音频页</title>
<body style="font-family:sans-serif;padding:40px">
<button id="p" onclick="document.getElementById('a').play()">播放</button>
<audio id="a" src="tone.wav" loop></audio></body>"""
        )
    return site


# ── 输入模拟 ────────────────────────────────────────────────────────────

SHIFTED = {":": ("semicolon", "Shift_L"), "@": ("2", "Shift_L"), "?": ("slash", "Shift_L"),
           "_": ("minus", "Shift_L")}
NAMES = {'.': 'period', '/': 'slash', '-': 'minus', ' ': 'space'}


def kc(name: str) -> int:
    return X.XKeysymToKeycode(ctypes.c_void_p(d), ctypes.c_ulong(X.XStringToKeysym(name.encode())))


def key(name: str, mods=(), delay: float = 0.06) -> None:
    codes = [kc(m) for m in mods]
    k = kc(name)
    for c in codes:
        XT.XTestFakeKeyEvent(ctypes.c_void_p(d), c, 1, 0)
    XT.XTestFakeKeyEvent(ctypes.c_void_p(d), k, 1, 0)
    XT.XTestFakeKeyEvent(ctypes.c_void_p(d), k, 0, 0)
    for c in reversed(codes):
        XT.XTestFakeKeyEvent(ctypes.c_void_p(d), c, 0, 0)
    X.XFlush(ctypes.c_void_p(d))
    time.sleep(delay)


def type_text(text: str, delay: float = 0.05) -> None:
    for ch in text:
        if ch in SHIFTED:
            name, mod = SHIFTED[ch]
            key(name, (mod,), delay=delay)
        else:
            key(NAMES.get(ch, ch), delay=delay)


def click(x: int, y: int) -> None:
    X.XWarpPointer(ctypes.c_void_p(d), 0, ctypes.c_ulong(root), 0, 0, 0, 0, x, y)
    X.XFlush(ctypes.c_void_p(d))
    time.sleep(0.25)
    XT.XTestFakeButtonEvent(ctypes.c_void_p(d), 1, 1, 0)
    XT.XTestFakeButtonEvent(ctypes.c_void_p(d), 1, 0, 0)
    X.XFlush(ctypes.c_void_p(d))
    time.sleep(0.35)


def hover(x: int, y: int) -> None:
    X.XWarpPointer(ctypes.c_void_p(d), 0, ctypes.c_ulong(root), 0, 0, 0, 0, x, y)
    X.XFlush(ctypes.c_void_p(d))
    time.sleep(0.3)


def x_env() -> dict:
    return {"DISPLAY": display, "PATH": "/usr/bin:/bin", "LANG": "C.UTF-8"}


def tree() -> str:
    return subprocess.run(["xwininfo", "-root", "-tree"], capture_output=True, text=True, env=x_env()).stdout


def titles() -> list:
    return re.findall(r'0x[0-9a-f]+ "([^"]*)": \("mojia-web"', tree())


def app_window():
    best = None
    for line in tree().splitlines():
        m = re.search(r'(0x[0-9a-f]+)\s+"[^"]*".*\("mojia-web"', line)
        dims = re.search(r'(\d+)x(\d+)\+', line)
        if m and dims and int(dims.group(1)) * int(dims.group(2)) > 300_000:
            best = m.group(1)
    return best


def focus() -> None:
    wid = app_window()
    if wid:
        X.XSetInputFocus(ctypes.c_void_p(d), ctypes.c_ulong(int(wid, 16)), 2, 0)
        X.XFlush(ctypes.c_void_p(d))
        time.sleep(0.25)


# ── 验收框架 ────────────────────────────────────────────────────────────

results = []


def check(name: str, ok: bool, detail: str = "") -> None:
    results.append((name, ok, detail))
    print(("PASS " if ok else "FAIL ") + name + (("  — " + detail) if detail else ""))


class App:
    def __init__(self, home: str, target: str, tabs: int = 1, extra_env=None, log: str = ""):
        env = dict(
            os.environ,
            MOJIA_WEB_HOME=home,
            DISPLAY=display,
            WEBKIT_DISABLE_DMABUF_RENDERER="1",
            MOJIA_WEB_LOG="mojia_web=debug,mojia_web_engine=debug",
            MOJIA_WEB_TABS=str(tabs),
        )
        env.update(extra_env or {})
        os.makedirs(os.path.join(home, "config"), exist_ok=True)
        self.home = home
        self.log = log or os.path.join(WORK, "app.log")
        self.logfile = open(self.log, "w")
        self.proc = subprocess.Popen([BIN, target], env=env, stdout=self.logfile, stderr=subprocess.STDOUT)
        time.sleep(11)
        focus()

    def text(self) -> str:
        try:
            return open(self.log).read()
        except OSError:
            return ""

    def json(self, rel: str):
        try:
            return json.load(open(os.path.join(self.home, rel)))
        except (OSError, ValueError):
            return None

    def session(self) -> dict:
        return self.json("state/session.json") or {"windows": []}

    def stop(self) -> None:
        self.proc.send_signal(signal.SIGTERM)
        try:
            self.proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            self.proc.kill()
        self.logfile.close()


def scenario_shell(site: str) -> None:
    """外壳：多标签、标签组、左右分屏、页内查找、收藏、下载"""
    home = os.path.join(WORK, "home-shell")
    shutil.rmtree(home, ignore_errors=True)
    app = App(home, "http://127.0.0.1:%d/plain.html" % PORT, tabs=3, log=os.path.join(WORK, "shell.log"))
    try:
        wt = app.session()["windows"]
        check("启动：1 窗口 / 3 标签", len(wt) == 1 and len(wt[0]["tabs"]) == 3,
              f"windows={len(wt)} tabs={len(wt[0]['tabs']) if wt else 0}")
        check("窗口标题 = 页面标题", any("普通页" in t for t in titles()), str(titles()[:3]))

        click(600, 700)
        time.sleep(0.6)
        focus()
        key("g", ("Control_L", "Shift_L"))
        time.sleep(2.6)
        check("标签组 Ctrl+Shift+G", len(app.session()["windows"][0].get("groups", [])) == 1)

        focus()
        key("s", ("Control_L", "Shift_L"))
        time.sleep(2.6)
        check("左右分屏 Ctrl+Shift+S", bool(app.session()["windows"][0].get("split")),
              str(app.session()["windows"][0].get("split")))
        focus()
        key("s", ("Control_L", "Shift_L"))
        time.sleep(2.6)
        check("退出分屏", app.session()["windows"][0].get("split") is None)

        focus()
        key("f", ("Control_L",))
        time.sleep(0.6)
        type_text("geolocation")
        time.sleep(2.2)
        check("页内查找有命中（日志）", "find: 共" in app.text())
        key("Escape")
        time.sleep(0.5)

        # 退出分屏后当前标签可能是起始页（内部页不允许收藏）→ 先回到普通页
        focus()
        key("l", ("Control_L",))
        time.sleep(0.4)
        type_text("http://127.0.0.1:%d/plain.html" % PORT)
        time.sleep(0.8)
        key("Return")
        time.sleep(3)
        focus()
        key("d", ("Control_L",))
        time.sleep(2.0)
        bookmarks = app.json("data/bookmarks.json")
        check("Ctrl+D 收藏", bool(bookmarks and bookmarks.get("items")), str(bookmarks)[:70])

        focus()
        key("l", ("Control_L",))
        time.sleep(0.4)
        type_text("http://127.0.0.1:%d/file.bin" % PORT)
        time.sleep(0.8)
        key("Return")
        time.sleep(7)
        downloads = app.json("data/downloads.json")
        got = [f for f in os.listdir(os.path.expanduser("~/Downloads")) if f.startswith("file")]
        check("下载落盘 + 记录", bool(downloads and downloads["items"][0]["state"] == "done" and got),
              f"state={downloads['items'][0]['state'] if downloads else None} files={got}")

        focus()
        key("n", ("Control_L", "Shift_L"))
        time.sleep(4)
        check("隐私窗口 Ctrl+Shift+N", any("隐私" in t for t in titles()), str(titles()))
        check("隐私窗口不进会话", len(app.session()["windows"]) == 1)
    finally:
        app.stop()


def scenario_thumbnail() -> None:
    """悬停缩略图 + 缓存"""
    home = os.path.join(WORK, "home-thumb")
    shutil.rmtree(home, ignore_errors=True)
    os.makedirs(os.path.join(home, "config"), exist_ok=True)
    open(os.path.join(home, "config/config.toml"), "w").write("[memory]\nmax_live_tabs = 0\n")
    app = App(home, "http://127.0.0.1:%d/index.html" % PORT, tabs=2, log=os.path.join(WORK, "thumb.log"))
    try:
        hover(250, 22)
        time.sleep(2.5)
        check("悬停抓缩略图", "抓图 tab=" in app.text())
        hover(600, 500)
        time.sleep(1.0)
        hover(250, 22)
        time.sleep(2.0)
        check("缩略图缓存命中", "命中缓存" in app.text())
    finally:
        app.stop()


def scenario_permission() -> None:
    """权限默认拒绝：弹窗出现 → 点"拒绝" → 日志里有请求记录、permissions.json 不写"""
    home = os.path.join(WORK, "home-perm")
    shutil.rmtree(home, ignore_errors=True)
    app = App(home, "http://127.0.0.1:%d/index.html" % PORT, tabs=1, log=os.path.join(WORK, "perm.log"))
    try:
        time.sleep(2)
        check("权限弹窗出现", any("允许这个站点使用权限" in t for t in titles()), str(titles()))
        dialog = None
        for line in tree().splitlines():
            if "允许这个站点使用权限" in line:
                m = re.search(r'(0x[0-9a-f]+)', line)
                if m:
                    dialog = m.group(1)
        if dialog:
            # 点"拒绝"（对话框左下 460x210，按钮在右下角，拒绝在允许左边）
            click(340, 178)
            time.sleep(2)
        check("拒绝后不写权限记忆", app.json("data/permissions.json") is None)
        check("权限请求有日志", "权限请求" in app.text())
    finally:
        app.stop()


def scenario_discard() -> None:
    """标签休眠 + 点回来恢复"""
    home = os.path.join(WORK, "home-discard")
    shutil.rmtree(home, ignore_errors=True)
    os.makedirs(os.path.join(home, "config"), exist_ok=True)
    open(os.path.join(home, "config/config.toml"), "w").write("[memory]\nmax_live_tabs = 2\n")
    app = App(home, "http://127.0.0.1:%d/index.html" % PORT, tabs=4, log=os.path.join(WORK, "discard.log"))
    try:
        check("超上限触发休眠（日志）", "休眠：live=" in app.text())
        check("休眠不丢标签（会话仍 4 个）", len(app.session()["windows"][0]["tabs"]) == 4)
        click(100, 22)
        time.sleep(3.5)
        check("点休眠标签触发恢复（日志）", "恢复休眠标签" in app.text())
        check("恢复过程无 panic", "panic" not in app.text())
    finally:
        app.stop()


def main() -> int:
    parser = argparse.ArgumentParser(description="mojia-web 端到端验收")
    parser.add_argument("--display", help="用哪个 X display（默认 :99，不存在就起 Xvfb）")
    parser.add_argument("--keep-logs", action="store_true")
    parser.add_argument("--only", choices=["shell", "thumb", "discard", "permission"],
                        help="只跑一个场景")
    args = parser.parse_args()

    if args.display:
        os.environ["DISPLAY"] = args.display
    ensure_xvfb()
    connect()
    os.makedirs(WORK, exist_ok=True)
    site = make_site()
    server = subprocess.Popen(
        [sys.executable, "-m", "http.server", str(PORT), "--directory", site],
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
    )
    time.sleep(1)
    try:
        if args.only in (None, "shell"):
            scenario_shell(site)
        if args.only in (None, "thumb"):
            scenario_thumbnail()
        if args.only in (None, "discard"):
            scenario_discard()
        if args.only in (None, "permission"):
            scenario_permission()
    finally:
        server.terminate()
        subprocess.run(["pkill", "-x", "mojia-web"], capture_output=True)

    ok = sum(1 for _, passed, _ in results if passed)
    print(f"\n{ok}/{len(results)} 通过  （display={display}，日志在 {WORK}）")
    if not args.keep_logs:
        pass
    return 0 if ok == len(results) else 1


if __name__ == "__main__":
    sys.exit(main())
