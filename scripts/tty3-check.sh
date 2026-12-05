#!/bin/sh
# tty3 上的**一条命令**自检（dmabuf 截图那条路径）。
#
# 为什么要这个脚本：VT 上打字难受、也没法复制粘粘。所以把"检查驱动 → 确认二进制 →
# 起会话 + 自动截图 → 打结论"压成一条命令，屏幕输出**只有 ASCII**（VT 字体没有
# 中文字形，中文会变成一排问号）。
#
# 用法（在 Ctrl+Alt+F3 的文本 VT 上，以**普通用户**登录后执行）：
#   cd ~/workspace/mojia && scripts/tty3-check.sh
#
# 可选环境变量：
#   APP=org.gnome.Calculator   自检要截哪个应用（默认计算器）
#   CMD=gnome-calculator       会话里启动哪个程序（默认计算器）
#
# 它会占屏最多约 60 秒（看门狗到点自动退出），不需要你按键。
set -u
cd "$(dirname "$0")/.."

say() { printf '%s\n' "$*"; }
LOG=${MOJIA_LOG_FILE:-$HOME/mojia-drm.log}
# 自检输出写的是单独的文件：合成器的日志是 create（truncate）+ 自己的偏移，
# 和 append 写得混在一个文件里会互相覆盖（踩过：shm 那一段被吃掉）
SELFTEST_LOG=$LOG.selftest
APP=${APP:-org.gnome.Calculator}
CMD=${CMD:-gnome-calculator}

if [ "$(id -u)" = "0" ]; then
    say "ERROR: do not run this as root. Log in as your normal user on the VT."
    exit 1
fi

# ---------------------------------------------------------------- 1) 驱动
say "=== 1/4 GPU driver ==="
if [ ! -x ./target/debug/mojia-comp ]; then
    say "missing ./target/debug/mojia-comp"
    say "build it in your graphical session first: cargo build -p mojia-comp -p mojia-shell -p mojia-capture-test"
    exit 1
fi
check_out=$(./target/debug/mojia-comp --drm-check 2>&1 | sed 's/\x1b\[[0-9;]*m//g')
printf '%s\n' "$check_out" \
    | grep -E "GPU driver|EGL/GLES|dmabuf formats|^OK |nvidia|nouveau" \
    | head -10

# 会话没激活就别去占屏了（在图形会话里直接跑这条命令就是这种情况）
if printf '%s\n' "$check_out" | grep -q "active=false"; then
    say ""
    say "STOP: libseat has no active session here -- the DRM session will refuse to start."
    say "      run this on the text VT (Ctrl+Alt+F3) as your normal user;"
    say "      if tty3 shows no login prompt: sudo systemctl start getty@tty3"
    exit 1
fi

# ---------------------------------------------------------------- 2) 二进制
say ""
say "=== 2/4 binaries ==="
missing=0
for bin in mojia-comp mojia-shell mojia-capture-test; do
    if [ -x "./target/debug/$bin" ]; then
        say "  $bin: ok"
    else
        say "  $bin: MISSING (build it in the graphical session)"
        missing=1
    fi
done
if [ "$missing" != "0" ]; then
    exit 1
fi

# ---------------------------------------------------------------- 3) 起会话 + 自检
say ""
say "=== 3/4 session + capture selftest ==="
say "the screen will be taken over; it exits by itself in ~60s (watchdog)"
say "app to capture: $APP"
say ""

# 每次从头写日志（和 go-drm.sh 用同一个路径）
MOJIA_LOG_FILE="$LOG" MOJIA_CAPTURE_SELFTEST="$APP" \
    scripts/go-drm.sh --command "$CMD"
session_status=$?
if [ "$session_status" != "0" ]; then
    say ""
    say "session did not start (exit $session_status)"
    say "=> see the message above / the log for the reason"
    exit 1
fi

# ---------------------------------------------------------------- 4) 结论
say ""
say "=== 4/4 result ==="
if [ ! -f "$LOG" ]; then
    say "no log at $LOG"
    exit 1
fi

# 从日志里挑出 selftest 段，结论用 ASCII 输出，细节原文会把中文剔掉
if [ -f "$SELFTEST_LOG" ] && grep -q "=== capture selftest" "$SELFTEST_LOG"; then
    verdict_shm="MISSING"
    if grep -q "已保存 /tmp/selftest-shm.ppm" "$SELFTEST_LOG"; then
        verdict_shm="OK"
    fi

    verdict_dma="MISSING"
    if grep -q "dmabuf 截图成功" "$SELFTEST_LOG"; then
        verdict_dma="OK"
    elif grep -q "合成器没有广播 dmabuf" "$SELFTEST_LOG"; then
        verdict_dma="SKIPPED (no dmabuf device in this session)"
    elif grep -q "dmabuf 渲染失败\|create_buffer_object 失败\|gbm" "$SELFTEST_LOG"; then
        verdict_dma="FAILED"
    fi

    say "  toplevel + shm   : $verdict_shm"
    say "  toplevel + dmabuf: $verdict_dma"
    say ""
    say "--- raw selftest lines (non-ASCII stripped) ---"
    sed -n '/=== capture selftest/,/=== capture selftest done ===/p' "$SELFTEST_LOG" \
        | sed 's/\x1b\[[0-9;]*m//g' \
        | tr -cd '\11\12\15\40-\176' \
        | sed 's/^[[:space:]]*$//' \
        | grep -v '^$' \
        | head -30
else
    say "selftest section not found in $SELFTEST_LOG"
    say "--- last 15 lines ---"
    sed 's/\x1b\[[0-9;]*m//g' "$LOG" | tr -cd '\11\12\15\40-\176' | tail -15
fi

say ""
say "=== next ==="
say "press Ctrl+Alt+F2 (back to the graphical session), then:"
say "  grep -A 20 '=== capture selftest' $LOG"
say "  scripts/drm-report.sh"
