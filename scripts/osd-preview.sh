#!/bin/sh
# 无合成器预览音量 OSD：Xvfb + 假控制面 + mojia-shell → PNG。
#
# 为什么需要这个：OSD 是 Shell 的组件窗口，正常要跑在 mojia 合成器里；
# 但它只依赖"ctl-socket 上收到一条 media_key 消息"，所以可以用一个假服务端
# 把它单独拉起来截图，用来做视觉回归（改 CSS 后跑一遍就知道有没有弄坏）。
#
# 需要：Xvfb、ImageMagick（import）、能连上的 PipeWire/PulseAudio（pactl）。
# 用法：sh scripts/osd-preview.sh [输出.png] [音量键]
#   音量键：volume-up（默认）/ volume-down / mute
set -e

OUT="${1:-/tmp/osd.png}"
KEY="${2:-volume-up}"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
BIN="$ROOT/target/debug/mojia-shell"
[ -x "$BIN" ] || { echo "先 cargo build -p mojia-shell" >&2; exit 1; }

RUNTIME="$(mktemp -d /tmp/mojia-osd.XXXXXX)"
chmod 700 "$RUNTIME"
DISPLAY_NUM="${MOJIA_PREVIEW_DISPLAY:-:119}"

cleanup() {
    [ -n "$SHELL_PID" ] && kill "$SHELL_PID" 2>/dev/null || true
    [ -n "$CTL_PID" ] && kill "$CTL_PID" 2>/dev/null || true
    [ -n "$XVFB_PID" ] && kill "$XVFB_PID" 2>/dev/null || true
    rm -rf "$RUNTIME"
}
trap cleanup EXIT INT TERM

Xvfb "$DISPLAY_NUM" -screen 0 1280x800x24 >/dev/null 2>&1 &
XVFB_PID=$!
sleep 1

# 假控制面：接受连接，然后周期性发媒体键
python3 - "$RUNTIME/mojia-preview.ctl" "$KEY" <<'PY' &
import json, os, socket, sys, time
path, key = sys.argv[1], sys.argv[2]
try: os.unlink(path)
except FileNotFoundError: pass
srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
srv.bind(path); srv.listen(1); srv.settimeout(15)
conn, _ = srv.accept()
time.sleep(0.8)
for _ in range(60):
    try: conn.sendall((json.dumps({"event": "media_key", "key": key}) + "\n").encode())
    except OSError: break
    time.sleep(0.3)
PY
CTL_PID=$!
sleep 0.3

# pactl 需要真实的 PULSE_SERVER：OSD 会去读默认输出设备
PULSE="${PULSE_SERVER:-unix:${XDG_RUNTIME_DIR:-/run/user/$(id -u)}/pulse/native}"
XDG_RUNTIME_DIR="$RUNTIME" PULSE_SERVER="$PULSE" DISPLAY="$DISPLAY_NUM" \
    GDK_BACKEND=x11 WAYLAND_DISPLAY=mojia-preview MOJIA_SHELL_TOKEN=preview \
    "$BIN" >/tmp/mojia-osd-preview.log 2>&1 &
SHELL_PID=$!
sleep 2.2

WINDOW="$(DISPLAY="$DISPLAY_NUM" xwininfo -root -tree | grep -o '0x[0-9a-f]* "mojia:preview:osd"' | head -1 | cut -d' ' -f1)"
if [ -z "$WINDOW" ]; then
    echo "没找到 OSD 窗口，看 /tmp/mojia-osd-preview.log" >&2
    exit 1
fi
DISPLAY="$DISPLAY_NUM" import -window "$WINDOW" "$OUT"
echo "已截图：$OUT"
