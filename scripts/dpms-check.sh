#!/bin/sh
# 熄屏（DPMS）自检：一条命令跑完，屏幕上只输出 ASCII。
#
# 用法（**在 Ctrl+Alt+F3 的文本 VT 上，以普通用户登录后**执行）：
#   cd ~/workspace/mojia && scripts/dpms-check.sh
#
# 可选环境变量：
#   BLANK_AFTER=20    第几秒熄屏（默认 20；亮回来在 +3 秒）
#   MOJIA_LOG_FILE    日志路径（默认 ~/mojia-drm.log）
#
# 它会做什么：
#   1. 检查（普通用户 / 二进制 / libseat 会话是否 active）
#   2. 用 `MOJIA_SCREEN_OFF_TEST=<秒>` 起一次 DRM 会话：到点自动熄屏，3 秒后自动亮回
#   3. 从日志里读结论：DPMS 属性到底写成功没有
#   4. 会话自动退出（看门狗），你回到原来的桌面
#
# 为什么用调试钩子而不是干等空闲超时：`screen-blank-delay` 最短 1 分钟，
# 而且"熄屏后能不能亮回来"这一步没人愿意被关在外面等。
#
# 注意：**屏幕会真的黑掉 3 秒**（DPMS off = 显示器关信号）。这是预期行为；
# 如果你的显示器黑屏后不回来，脚本会在 3 秒后自己唤醒，然后退出会话。
set -u
cd "$(dirname "$0")/.."

say() { printf '%s\n' "$*"; }
# 用**自己的**日志文件名，不和 `go-drm.sh` 抢 `mojia-drm.log`。
# 上一次踩的坑：shell 里 export 过 MOJIA_LOG_FILE 时，这次会话写进了那个路径，
# 而 `drm-report.sh` 默认读 ~/mojia-drm.log —— 于是报告里全是上一次的日志。
LOG=${MOJIA_LOG_FILE:-$HOME/mojia-dpms.log}
BLANK_AFTER=${BLANK_AFTER:-20}

if [ "$(id -u)" = "0" ]; then
    say "ERROR: do not run this as root. Log in as your normal user on the VT."
    exit 1
fi
if [ ! -x ./target/debug/mojia-comp ]; then
    say "missing ./target/debug/mojia-comp"
    say "build it in your graphical session first: cargo build -p mojia-comp -p mojia-shell"
    exit 1
fi

# ---------------------------------------------------------------- 1) 会话可用吗
say "=== 1/3 seat ==="
check=$(./target/debug/mojia-comp --drm-check 2>&1 | sed 's/\x1b\[[0-9;]*m//g')
printf '%s\n' "$check" | grep -E "GPU driver|EGL/GLES|dmabuf formats|^OK |active=" | head -6
if printf '%s\n' "$check" | grep -q "active=false"; then
    say ""
    say "STOP: libseat has no active session here -- the DRM session will refuse to start."
    say "      run this on the text VT (Ctrl+Alt+F3) as your normal user."
    exit 1
fi

# ---------------------------------------------------------------- 2) 跑一次会话
say ""
say "=== 2/3 session (blank at ${BLANK_AFTER}s, wake at $((BLANK_AFTER + 3))s) ==="
say "the screen WILL go black for ~3s. that is the test."
: > "$LOG"

# 调试钩子：到点强制熄屏、+3 秒强制亮屏（只触发一次）
# 看门狗设成"亮屏后 10 秒"，脚本不用干等 60 秒
MOJIA_DRM_WATCHDOG=$((BLANK_AFTER + 13)) \
MOJIA_SCREEN_OFF_TEST="$BLANK_AFTER" \
MOJIA_LOG_FILE="$LOG" \
MOJIA_DEBUG="${MOJIA_DEBUG:-mojia_comp=info,mojia_shell=info,warn}" \
    scripts/drm-session.sh \
    > /tmp/mojia-dpms-check.out 2>&1 &
SESSION=$!

# 等会话退出（它有看门狗，最长 60s；这里再多给 15s 余量）
waited=0
while kill -0 "$SESSION" 2>/dev/null && [ "$waited" -lt 75 ]; do
    sleep 1
    waited=$((waited + 1))
done
kill "$SESSION" 2>/dev/null || true
wait "$SESSION" 2>/dev/null || true

# ---------------------------------------------------------------- 3) 结论
say ""
say "=== 3/3 verdict ==="
clean=$(sed 's/\x1b\[[0-9;]*m//g' "$LOG" 2>/dev/null)

off_line=$(printf '%s\n' "$clean" | grep -E "DPMS 已切换.*on=false" | head -1)
on_line=$(printf '%s\n' "$clean" | grep -E "DPMS 已切换.*on=true" | head -1)
fail_line=$(printf '%s\n' "$clean" | grep -E "DPMS 切换失败" | head -1)
hook_off=$(printf '%s\n' "$clean" | grep -c "调试钩子：强制熄屏")
hook_on=$(printf '%s\n' "$clean" | grep -c "调试钩子：强制亮屏")
no_connector=$(printf '%s\n' "$clean" | grep -c "没有 DPMS 属性")

if [ "$hook_off" -eq 0 ]; then
    say "FAIL  session never reached the blank step (see $LOG and /tmp/mojia-dpms-check.out)"
    exit 1
fi

if [ -n "$off_line" ]; then
    say "PASS  DPMS off  -> $(printf '%s' "$off_line" | sed 's/^[0-9T:.Z-]* *//' | cut -c1-110)"
else
    say "FAIL  DPMS off was never written"
    [ -n "$fail_line" ] && say "      reason: $(printf '%s' "$fail_line" | cut -c1-160)"
    [ "$no_connector" -gt 0 ] && say "      reason: this connector has no DPMS property (driver limitation)"
fi

if [ "$hook_on" -gt 0 ]; then
    if [ -n "$on_line" ]; then
        say "PASS  DPMS on   -> $(printf '%s' "$on_line" | sed 's/^[0-9T:.Z-]* *//' | cut -c1-110)"
    else
        say "FAIL  screen never came back on (DPMS on was not written)"
    fi
fi

# 顺带确认一件事：熄屏期间**没有**继续渲染（否则每帧都白画）
renders_while_off=$(printf '%s\n' "$clean" | grep -c "这一帧很慢")
[ "$renders_while_off" -gt 0 ] && say "WARN  $renders_while_off slow-frame warnings (check the log)"

say ""
say "full log: $LOG"
say "report  : scripts/drm-report.sh $LOG"
