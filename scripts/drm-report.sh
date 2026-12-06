#!/bin/sh
# 跑完 scripts/go-drm.sh 之后看结论：提炼日志要点，并把快照转成 PNG。
#
# 用法：
#   scripts/drm-report.sh              # 看最近一次会话
#   scripts/drm-report.sh /path/log    # 看指定日志
#
# **输出只用 ASCII**：这个脚本常常在 VT 上直接跑，而控制台字体没有中文字形，
# 中文会变成一排问号。日志里的中文部分会被剥掉，只剩模块名/字段这些 ASCII。
set -e
cd "$(dirname "$0")/.."

LOG=${1:-${MOJIA_LOG_FILE:-$HOME/mojia-drm.log}}
SHOTS=${MOJIA_SNAPSHOT:-/tmp/mojia-shots}

if [ ! -f "$LOG" ]; then
    echo "no log: $LOG" >&2
    echo "run scripts/go-drm.sh first" >&2
    exit 1
fi

SHELL_LOG=${MOJIA_SHELL_LOG:-$(dirname "$LOG")/mojia-shell.log}

CLEAN=$(mktemp)
SHELL_CLEAN=$(mktemp)
trap 'rm -f "$CLEAN" "$SHELL_CLEAN"' EXIT
sed 's/\x1b\[[0-9;]*m//g' "$LOG" > "$CLEAN"
if [ -f "$SHELL_LOG" ]; then
    sed 's/\x1b\[[0-9;]*m//g' "$SHELL_LOG" > "$SHELL_CLEAN"
else
    : > "$SHELL_CLEAN"
fi

# 只保留可打印 ASCII（去掉时间戳前缀也在这里做）
ascii() {
    sed 's/^[0-9][0-9T:.-]*Z *//' | tr -cd '\11\12\15\40-\176'
}

# 先把"读的是哪个文件"打清楚：日志路径 + 最后写入时间 + 行数。
# 踩过：会话写进了 $MOJIA_LOG_FILE，而报告默认读 ~/mojia-drm.log，
# 结果对着上一次的日志下结论。
STAMP=$(date -r "$LOG" '+%Y-%m-%d %H:%M:%S' 2>/dev/null || echo "?")
LINES=$(wc -l < "$LOG" 2>/dev/null | tr -d ' ')
echo "=== log ==="
echo "path : $LOG"
echo "mtime: $STAMP   lines: $LINES"
# 另一份默认日志更新？明确提示，别自己猜
OTHER=$HOME/mojia-drm.log
if [ "$LOG" != "$OTHER" ] && [ -f "$OTHER" ] && [ "$OTHER" -nt "$LOG" ]; then
    echo "NOTE : $OTHER is newer (you may be looking at the wrong session)"
    echo "       try: scripts/drm-report.sh $OTHER"
fi

echo
echo "=== session ==="
grep -aE "输出变换|libseat|输出已映射" "$CLEAN" | ascii | head -6

echo
echo "=== frame loop (last) ==="
grep -a "帧循环在跑" "$CLEAN" | tail -1 | ascii
echo "(frames/renders should keep growing; cursor_elements should be 1)"

echo
echo "=== screen blank (DPMS) ==="
grep -aE "屏幕电源|DPMS 已切换|DPMS 切换失败|熄屏超时已设置|只能画黑|没有 DPMS 属性" "$CLEAN" \
    | ascii | tail -8

echo
echo "=== frame rate ==="
python3 - "$CLEAN" <<'PY' 2>/dev/null || echo "(python3 unavailable)"
import re, sys, datetime
rows = []
for line in open(sys.argv[1], errors="replace"):
    if "帧循环在跑" not in line or len(line) < 26:
        continue
    try:
        t = datetime.datetime.strptime(line[:26], "%Y-%m-%dT%H:%M:%S.%f")
        f = int(re.search(r"frames=(\d+)", line).group(1))
        rows.append((t, f))
    except Exception:
        pass
if len(rows) > 1:
    dt = (rows[-1][0] - rows[0][0]).total_seconds()
    df = rows[-1][1] - rows[0][1]
    print(f"{df/dt:.1f} fps over {dt:.0f}s ({dt/df*1000:.1f} ms/frame)")
    print("(idle should be near 0 fps; moving the mouse should be ~60)")
else:
    print("not enough samples")
PY

echo
echo "=== pointer stats (last 4 seconds) ==="
grep -a "指针统计" "$CLEAN" | tail -4 | ascii
echo "(clamped>0 = hit screen edge; edge= shows where the wall is)"
grep -a "指针位置被改写" "$CLEAN" | tail -3 | ascii
echo
echo "=== pointer per device (last 4 seconds) ==="
grep -a "指针分设备统计" "$CLEAN" | tail -4 | ascii
echo "(a device with negative dx while you push right is the culprit)"

echo
echo "=== frame cost (last 3 windows of 60 frames) ==="
grep -a "帧耗时" "$CLEAN" | tail -3 | ascii
echo "(interval_ms ~16 = 60fps, ~33 = 30fps; render/swap/flip are microseconds)"
echo "(damage_percent 0 = full redraw every frame)"
echo "(vblank_ms ~17 = normal; much larger = flip events are late, not the renderer)"

echo
echo "=== problems (count) ==="
# 检查项 -> 日志里的中文标记（只在这里出现一次，输出用 ASCII 名字）
check() {
    n=$(grep -ac "$2" "$CLEAN" || true)
    if [ "$n" -gt 0 ]; then
        printf '%-22s %s\n' "$1" "$n"
    fi
}
check "window_never_drawn" "窗口还没出现在屏幕上"
check "shell_stall" "Shell 主线程卡住了"
check "comp_stall" "主循环卡住了"
check "slow_frame" "这一帧很慢"
check "tray_dbus_slow" "托盘 D-Bus 调用很慢"
check "client_exited" "客户端已退出"
check "launch_failed" "应用启动后立刻退出"
check "spawn_failed" "启动客户端失败"
check "render_failed" "渲染帧失败"
check "snapshot_failed" "快照失败"
check "shell_no_connect" "连不上合成器控制面"
check "session_paused" "会话被挂起"

echo
echo "=== warnings (unique, ascii only) ==="
grep -aE " (WARN|ERROR) " "$CLEAN" \
    | ascii \
    | sed 's/[0-9][0-9.]*ms/Nms/g' \
    | sort | uniq -c | sort -rn | head -12

echo
echo "=== windows never drawn (last 3) ==="
grep -a "窗口还没出现在屏幕上" "$CLEAN" | tail -3 | ascii

echo
echo "=== shell (last events) ==="
grep -aE "Shell 日志已就绪|点击工作区|主线程卡住|缩略图|控制面" "$SHELL_CLEAN" | tail -8 | ascii

echo
echo "=== click -> switch latency ==="
python3 - "$SHELL_CLEAN" "$CLEAN" <<'PY' 2>/dev/null || echo "(python3 unavailable)"
import sys, datetime

def ts(line):
    try:
        return datetime.datetime.strptime(line[:26], "%Y-%m-%dT%H:%M:%S.%f")
    except Exception:
        return None

click = None
for line in open(sys.argv[1], errors="replace"):
    if "点击工作区指示" in line:
        t = ts(line)
        if t:
            click = t
            break

switch = None
for line in open(sys.argv[2], errors="replace"):
    if "切换工作区" in line:
        t = ts(line)
        if t and (click is None or t >= click):
            switch = t
            break

if click and switch:
    print(f"{(switch-click).total_seconds()*1000:.0f} ms (click -> switch)")
else:
    print("no click recorded (Shell may not have received it)")
PY

echo
echo "=== processes ==="
shell_n=$(pgrep -xc mojia-shell 2>/dev/null | head -1)
comp_n=$(pgrep -xc mojia-comp 2>/dev/null | head -1)
echo "mojia-shell now: ${shell_n:-0}  (must be 0 after exit)"
echo "mojia-comp  now: ${comp_n:-0}"

echo
echo "=== snapshots in $SHOTS ==="
if ls "$SHOTS"/*.ppm >/dev/null 2>&1; then
    ls -l "$SHOTS"/*.ppm | awk '{print $5, $9}'
    for f in "$SHOTS"/*.ppm; do
        out=${f%.ppm}.png
        if command -v convert >/dev/null 2>&1; then
            convert "$f" "$out" 2>/dev/null || true
        elif command -v python3 >/dev/null 2>&1; then
            python3 - "$f" "$out" <<'PY' 2>/dev/null || true
import sys
try:
    from PIL import Image
except Exception:
    sys.exit(1)
Image.open(sys.argv[1]).save(sys.argv[2])
PY
        fi
    done
    echo "png:"; ls -1 "$SHOTS"/*.png 2>/dev/null | head -12
    # 渲染顺序自检：snap-N.ppm（手写顺序）与 snap-N-dmg.ppm（damage tracker，
    # 也就是真实屏幕的路径）必须一致，不一致说明叠放顺序又错了
    bad=0; pairs=0
    for f in "$SHOTS"/snap-*-dmg.ppm; do
        [ -f "$f" ] || continue
        base=${f%-dmg.ppm}.ppm
        [ -f "$base" ] || continue
        pairs=$((pairs + 1))
        cmp -s "$f" "$base" || bad=$((bad + 1))
    done
    if [ "$pairs" -gt 0 ]; then
        if [ "$bad" -eq 0 ]; then
            echo "render order: OK ($pairs frame pairs identical)"
        else
            echo "render order: MISMATCH in $bad/$pairs frame pairs  <-- z-order bug"
        fi
    fi
else
    echo "none"
fi
