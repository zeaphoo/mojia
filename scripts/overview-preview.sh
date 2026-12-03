#!/bin/sh
# 无合成器预览概览搜索：Xvfb + 假控制面 + mojia-shell → PNG。
#
# 和 osd-preview.sh 同一套路：概览是 Shell 的组件窗口，正常要跑在 mojia 合成器里，
# 但它只依赖"ctl-socket 上收到一条 overview{open:true}"，所以可以单独拉起来截图。
# 改了概览的布局/CSS 之后跑一遍，比肉眼盯着合成器看快得多。
#
# 需要：Xvfb、ImageMagick（import）。
# 用法：sh scripts/overview-preview.sh [输出.png] [查询词]
#   查询词为空 = 只显示应用网格；给了词 = 应用 + 设置两段结果
set -e

OUT="${1:-/tmp/overview.png}"
QUERY="${2:-}"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
BIN="$ROOT/target/debug/mojia-shell"
[ -x "$BIN" ] || { echo "先 cargo build -p mojia-shell" >&2; exit 1; }

RUNTIME="$(mktemp -d /tmp/mojia-overview.XXXXXX)"
chmod 700 "$RUNTIME"
DISPLAY_NUM="${MOJIA_PREVIEW_DISPLAY:-:118}"

cleanup() {
    [ -n "$SHELL_PID" ] && kill "$SHELL_PID" 2>/dev/null || true
    [ -n "$CTL_PID" ] && kill "$CTL_PID" 2>/dev/null || true
    [ -n "$XVFB_PID" ] && kill "$XVFB_PID" 2>/dev/null || true
    rm -rf "$RUNTIME"
}
trap cleanup EXIT INT TERM

Xvfb "$DISPLAY_NUM" -screen 0 1280x900x24 >/dev/null 2>&1 &
XVFB_PID=$!
sleep 1

# 假控制面：接上之后发一条"打开概览"（然后保持连接，别让 shell 以为控制面断了）
python3 - "$RUNTIME/mojia-preview.ctl" <<'PY' &
import json, os, socket, sys, time
path = sys.argv[1]
try: os.unlink(path)
except FileNotFoundError: pass
srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
srv.bind(path); srv.listen(1); srv.settimeout(20)
conn, _ = srv.accept()
time.sleep(0.6)
try:
    conn.sendall((json.dumps({
        "event": "state",
        "snapshot": {"windows": [], "workspace": 0, "workspace_count": 4, "mod_key": "super"},
    }) + "\n").encode())
    conn.sendall((json.dumps({"event": "overview", "open": True}) + "\n").encode())
    # 保持连接直到被 kill
    while True:
        time.sleep(1)
except OSError:
    pass
PY
CTL_PID=$!
sleep 0.3

XDG_RUNTIME_DIR="$RUNTIME" DISPLAY="$DISPLAY_NUM" \
    GDK_BACKEND=x11 WAYLAND_DISPLAY=mojia-preview MOJIA_SHELL_TOKEN=preview \
    MOJIA_OVERVIEW_QUERY="$QUERY" \
    "$BIN" >/tmp/mojia-overview-preview.log 2>&1 &
SHELL_PID=$!
sleep 2.5

WINDOW="$(DISPLAY="$DISPLAY_NUM" xwininfo -root -tree | grep -o '0x[0-9a-f]* "mojia:preview:overview"' | head -1 | cut -d' ' -f1)"
if [ -z "$WINDOW" ]; then
    echo "没找到 overview 窗口，看 /tmp/mojia-overview-preview.log" >&2
    exit 1
fi
DISPLAY="$DISPLAY_NUM" import -window "$WINDOW" "$OUT"
echo "已截图：$OUT"
