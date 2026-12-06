#!/bin/sh
# 多输出自检：**插上第二块屏之后跑这一条**，看它是不是真的扩展了桌面。
#
# 用法（Ctrl+Alt+F3 的文本 VT 上，以普通用户；**两块屏都要插好**）：
#   cd ~/workspace/mojia && scripts/multioutput-check.sh
#
# 检查的是"扩展桌面"而不是镜像：
#   1. 两块屏都被接管（各有一个 CRTC / gbm_surface）
#   2. 桌面变宽了（第二块排在右边，不是叠在 (0,0)）
#   3. **每块屏各有一个面板**（Shell 按显示器各建一个）
#   4. 每块屏的面板都按各自宽度提交了（3840 和 1920 应该不一样）
#   5. 每屏配置下发落地（`显示器配置已应用 outputs=2`）
#
# 输出只有 ASCII（VT 上没有中文字形），最后一行 RESULT: PASS/FAIL。
#
# 可选环境变量：
#   MOUT_SECONDS=25   会话跑多久（默认 25）
#   MOJIA_LOG_FILE    日志路径（默认 ~/mojia-multi.log，不和别的脚本抢）
set -u
cd "$(dirname "$0")/.."

say() { printf '%s\n' "$*"; }
LOG=${MOJIA_LOG_FILE:-$HOME/mojia-multi.log}
SHELL_LOG=$(dirname "$LOG")/mojia-shell.log
SECONDS_RUN=${MOUT_SECONDS:-25}
# `MOUT_VERDICT_ONLY=1`：不起会话，只分析已有日志（复看 / 离线测脚本本身）
VERDICT_ONLY=${MOUT_VERDICT_ONLY:-0}

if [ "$(id -u)" = "0" ]; then
    say "ERROR: do not run this as root. Log in as your normal user on the VT."
    exit 1
fi
if [ ! -x ./target/debug/mojia-comp ]; then
    say "missing ./target/debug/mojia-comp -- build first: cargo build -p mojia-comp -p mojia-shell"
    exit 1
fi

# ---------------------------------------------------------------- 1) 先看插了几块
say "=== 1/3 seat & connectors ==="
check=$(./target/debug/mojia-comp --drm-check 2>&1 | sed 's/\x1b\[[0-9;]*m//g')
printf '%s\n' "$check" | grep -E "GPU driver|EGL/GLES|connector\(s\)|active=" | head -5
connected=$(printf '%s\n' "$check" | grep -oE "[0-9]+ connected" | grep -oE "[0-9]+" | head -1)
if [ "$VERDICT_ONLY" = "1" ]; then
    say "(verdict-only mode: analysing $LOG)"
elif [ "${connected:-0}" -lt 2 ]; then
    say ""
    say "STOP: only ${connected:-0} connector(s) connected -- plug in the second display first."
    say "      (check the cable, and make sure the monitor is on)"
    exit 1
elif printf '%s\n' "$check" | grep -q "active=false"; then
    say ""
    say "STOP: libseat has no active session here -- run this on the text VT as your normal user."
    exit 1
fi

# ---------------------------------------------------------------- 2) 跑一次会话
say ""
say "=== 2/3 session (${SECONDS_RUN}s, watchdog exits by itself) ==="
if [ "$VERDICT_ONLY" = "1" ]; then
    say "skipped"
else
: > "$LOG"
[ -f "$SHELL_LOG" ] && : > "$SHELL_LOG"

MOJIA_DRM_WATCHDOG="$SECONDS_RUN" \
MOJIA_LOG_FILE="$LOG" \
MOJIA_DEBUG="${MOJIA_DEBUG:-mojia_comp=info,mojia_shell=info,warn}" \
    scripts/drm-session.sh > /tmp/mojia-multi-check.out 2>&1 &
SESSION=$!
waited=0
while kill -0 "$SESSION" 2>/dev/null && [ "$waited" -lt $((SECONDS_RUN + 20)) ]; do
    sleep 1
    waited=$((waited + 1))
done
kill "$SESSION" 2>/dev/null || true
wait "$SESSION" 2>/dev/null || true
fi

# ---------------------------------------------------------------- 3) 结论
say ""
say "=== 3/3 verdict ==="
clean=$(sed 's/\x1b\[[0-9;]*m//g' "$LOG" 2>/dev/null)
shell_clean=$(sed 's/\x1b\[[0-9;]*m//g' "$SHELL_LOG" 2>/dev/null)

fails=0
ok() { say "PASS  $*"; }
bad() { say "FAIL  $*"; fails=$((fails + 1)); }
note() { say "      $*"; }

# 3.1 两块屏都接管了
# 注意：「虚拟输出」那行（MOJIA_VIRTUAL_OUTPUT，嵌套后端自检用）也包含同样的措辞，
# 所以在没有第二块真屏时这段逻辑一样可用
outputs=$(printf '%s\n' "$clean" | grep -cE "输出已接管并映射到 space|输出已映射到 space")
if [ "$outputs" -ge 2 ]; then
    ok "outputs attached: $outputs"
else
    bad "outputs attached: $outputs (expected 2 -- second display was not taken over)"
    printf '%s\n' "$clean" | grep -E "接管输出失败|create_surface 失败|没有模式" | head -3 | sed 's/^/        /'
fi

# 3.2 桌面变宽（不是镜像）
width=$(printf '%s\n' "$clean" | grep -oE "desktop_width=[0-9]+" | tail -1 | cut -d= -f2)
# 单块屏最宽的那个：桌面宽度必须**大于**它，才说明是扩展而不是镜像
widest=$(printf '%s\n' "$clean" \
    | grep -E "输出已接管并映射到 space|输出已映射到 space" \
    | grep -oE "width=[0-9]+" | cut -d= -f2 | sort -n | tail -1)
if [ -n "$width" ] && [ -n "$widest" ] && [ "$width" -gt "$widest" ] 2>/dev/null; then
    ok "desktop widened: desktop_width=$width"
else
    bad "desktop width: ${width:-unknown} (second output may be mirrored at (0,0))"
fi

# 3.3 每块屏一个面板
panels=$(printf '%s\n' "$clean" | grep "提升为 Shell 组件" | grep -c 'role="panel"')
shell_monitors=$(printf '%s\n' "$shell_clean" | grep -oE "monitors=[0-9]+" | tail -1 | cut -d= -f2)
if [ "$panels" -ge 2 ] && [ "${shell_monitors:-0}" -ge 2 ] 2>/dev/null; then
    ok "one panel per output (panels=$panels, shell monitors=$shell_monitors)"
else
    bad "panels=$panels monitors=${shell_monitors:-?} (expected >= 2 of each)"
    printf '%s\n' "$clean" | grep "提升为 Shell 组件" | grep 'role="panel"' | sed 's/^/        /' | cut -c1-100
    note "if monitors=1: GDK did not see the second monitor -> check zxdg_output / connector names"
fi

# 3.4 两块面板各自按自己的宽度提交（证明不是同一块屏上的两个面板）
sizes=$(printf '%s\n' "$clean" | grep "组件已按尺寸提交" | grep 'role="panel"' \
    | grep -oE "client_w=[0-9]+" | cut -d= -f2 | sort -u | tr '\n' ' ')
distinct=$(printf '%s' "$sizes" | wc -w)
if [ "$distinct" -ge 2 ]; then
    ok "panels committed at different widths: $sizes"
else
    bad "panel widths: ${sizes:-none} (both panels reporting the same width?)"
fi

# 3.5 每屏配置落地
applied=$(printf '%s\n' "$clean" | grep -oE "显示器配置已应用 outputs=[0-9]+" | tail -1 | cut -d= -f2)
if [ "${applied:-0}" -ge 2 ] 2>/dev/null; then
    ok "per-output config applied: outputs=$applied"
else
    bad "per-output config applied: outputs=${applied:-0} (expected 2)"
    note "check gsettings org.mojia.wm display-monitors has an entry per connector"
fi

# 3.6 帧还在动（多输出不该把帧循环弄死）
hb=$(printf '%s\n' "$clean" | grep "心跳 frames=" | tail -2 | grep -oE "frames=[0-9]+" | cut -d= -f2)
first=$(printf '%s\n' "$hb" | head -1)
last=$(printf '%s\n' "$hb" | tail -1)
if [ -n "$first" ] && [ -n "$last" ] && [ "$last" -gt "$first" ] 2>/dev/null; then
    ok "frames still advancing: $first -> $last"
else
    bad "frames not advancing (${first:-?} -> ${last:-?}) -- see scripts/boot-check.sh diagnostics"
fi

say ""
if [ "$fails" -eq 0 ]; then
    say "RESULT: PASS -- extended desktop, one panel per output"
else
    say "RESULT: FAIL -- $fails check(s) failed"
fi
if printf '%s\n' "$clean" | grep -q "虚拟输出"; then
    say ""
    say "NOTE: this run used the **virtual** second output (MOJIA_VIRTUAL_OUTPUT)."
    say "      the model path is verified, but real scanout on two displays still needs hardware."
fi
say ""
say "arrange outputs (left/right/rotate): WAYLAND_DISPLAY=<socket> wlr-randr"
say "full log: $LOG"
say "report  : scripts/drm-report.sh $LOG"
exit "$fails"
