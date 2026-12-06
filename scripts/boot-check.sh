#!/bin/sh
# 启动自检：**它还起得来吗**（改完代码 / 换驱动 / 插拔显示器之后的第一件事）。
#
# 用法（Ctrl+Alt+F3 的文本 VT 上，以普通用户）：
#   cd ~/workspace/mojia && scripts/boot-check.sh
#
# 它只做"能不能正常起来"这一件事，不验证具体功能：
#   驱动 → 会话 → 输出接管 → 第一帧 modeset → 帧循环 → Shell 面板/Dock 变组件
#   → 每屏配置下发 → 结论（ASCII PASS/FAIL）
#
# 和另外两个脚本的分工：
#   scripts/tty3-check.sh   截图（dmabuf + toplevel）这条链
#   scripts/dpms-check.sh   熄屏（DPMS）这一条
#   scripts/boot-check.sh   ← 这个：只验"起得来"
#
# 可选环境变量：
#   BOOT_SECONDS=25   会话跑多久（默认 25 秒；看门狗自动退出）
#   MOJIA_LOG_FILE    日志路径（默认 ~/mojia-boot.log，**不和 go-drm 抢**）
set -u
cd "$(dirname "$0")/.."

say() { printf '%s\n' "$*"; }
LOG=${MOJIA_LOG_FILE:-$HOME/mojia-boot.log}
SHELL_LOG=$(dirname "$LOG")/mojia-shell.log
BOOT_SECONDS=${BOOT_SECONDS:-25}
# `BOOT_CHECK_VERDICT_ONLY=1`：不起会话，只分析 $LOG（复看上一次 / 离线测脚本本身）
VERDICT_ONLY=${BOOT_CHECK_VERDICT_ONLY:-0}

if [ "$(id -u)" = "0" ]; then
    say "ERROR: do not run this as root. Log in as your normal user on the VT."
    exit 1
fi
if [ ! -x ./target/debug/mojia-comp ]; then
    say "missing ./target/debug/mojia-comp"
    say "build it in your graphical session first:"
    say "  cargo build -p mojia-comp -p mojia-shell"
    exit 1
fi

# ---------------------------------------------------------------- 1) 能不能拿会话
say "=== 1/3 seat & driver ==="
check=$(./target/debug/mojia-comp --drm-check 2>&1 | sed 's/\x1b\[[0-9;]*m//g')
printf '%s\n' "$check" | grep -E "GPU driver|EGL/GLES|dmabuf formats|^OK |active=" | head -6
if [ "$VERDICT_ONLY" = "1" ]; then
    say "(verdict-only mode: analysing $LOG)"
elif printf '%s\n' "$check" | grep -q "active=false"; then
    say ""
    say "STOP: libseat has no active session here -- the DRM session will refuse to start."
    say "      run this on the text VT (Ctrl+Alt+F3) as your normal user;"
    say "      if tty3 has no login prompt: sudo systemctl start getty@tty3"
    exit 1
fi

# ---------------------------------------------------------------- 2) 起一次会话
say ""
say "=== 2/3 session (${BOOT_SECONDS}s, watchdog exits by itself) ==="
if [ "$VERDICT_ONLY" = "1" ]; then
    say "skipped"
else
: > "$LOG"
[ -f "$SHELL_LOG" ] && : > "$SHELL_LOG"

MOJIA_DRM_WATCHDOG="$BOOT_SECONDS" \
MOJIA_LOG_FILE="$LOG" \
MOJIA_DEBUG="${MOJIA_DEBUG:-mojia_comp=info,mojia_shell=info,warn}" \
    scripts/drm-session.sh > /tmp/mojia-boot-check.out 2>&1 &
SESSION=$!

waited=0
while kill -0 "$SESSION" 2>/dev/null && [ "$waited" -lt $((BOOT_SECONDS + 20)) ]; do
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
skip() { say "SKIP  $*"; }
note() { say "      $*"; }

# 这份日志是 DRM 后端跑出来的吗？（nest/xvfb 的日志里没有这些行，
# 那三项检查就没意义 —— 标 SKIP 而不是误报 FAIL）
is_drm=0
printf '%s\n' "$clean" | grep -q "backend::drm" && is_drm=1

# 3.1 输出接管（每块屏一条；bootstrap 是"输出已映射到 space"，热插拔是"输出已接管并映射到 space"）
outputs=$(printf '%s\n' "$clean" | grep -cE "输出已接管并映射到 space|输出已映射到 space")
if [ "$is_drm" -eq 0 ]; then
    skip "outputs mapped (nested backend log -- DRM-only check)"
elif [ "$outputs" -gt 0 ]; then
    ok "outputs mapped: $outputs"
else
    bad "no output was taken over (no modeset log line)"
fi

# 3.2 第一帧真的上屏了（modeset 完成）
if [ "$is_drm" -eq 0 ]; then
    skip "first frame flipped (nested backend log)"
elif printf '%s\n' "$clean" | grep -q "第一帧已上屏"; then
    ok "first frame flipped (modeset done)"
else
    bad "first frame never reached the screen"
fi

# 3.3 帧循环在跑 + 帧数在涨（>0）
# 注意：`frames=[0-9]*` 会匹配到日志里别的 `frames=None`（快照设置那行），
# 所以必须 [0-9]+ 并且只认「帧循环在跑」这一条
frames=$(printf '%s\n' "$clean" | grep "帧循环在跑" | grep -oE "frames=[0-9]+" | tail -1 | cut -d= -f2)
if [ "$is_drm" -eq 0 ]; then
    skip "frame loop (nested backend log)"
elif [ -n "$frames" ] && [ "$frames" -gt 0 ] 2>/dev/null; then
    ok "frame loop running (frames=$frames)"
else
    bad "frame loop never reported (is the vblank event source alive?)"
    note "render errors in log: $(printf '%s\n' "$clean" | grep -cE "EBUSY|渲染失败|帧失败")"
    last=$(printf '%s\n' "$clean" | grep "第一帧已上屏" | tail -1)
    [ -n "$last" ] && note "first frame was: $(printf '%s' "$last" | sed 's/^[0-9T:.Z-]* *//' | cut -c1-90)"
    note "(idle desktop only repaints ~1 fps; the loop log now fires every 5s)" 
fi

# 3.3b 画面还在动吗（心跳里的 frames 必须增长）
#
# 判据：Shell 的 CPU/内存指示每 2 秒刷一次 → 每 5 秒至少一帧。
# 心跳**不管有没有渲染都打**，所以"主循环活着但画面卡住"能单独看出来。
hb_frames=$(printf '%s\n' "$clean" | grep "心跳 frames=" | tail -2 | grep -o "frames=[0-9]*" | cut -d= -f2)
hb_mapped=$(printf '%s\n' "$clean" | grep "心跳 frames=" | tail -1 | grep -o "mapped=[0-9]*" | cut -d= -f2)
hb_panel=$(printf '%s\n' "$clean" | grep "心跳 frames=" | tail -1 | grep -o "panel_mapped=[a-z]*" | cut -d= -f2)
hb_clients=$(printf '%s\n' "$clean" | grep "心跳 frames=" | tail -1 | grep -o "ctl_clients=[0-9]*" | cut -d= -f2)
hb_commits=$(printf '%s\n' "$clean" | grep "心跳 frames=" | tail -1 | grep -o "commits=[0-9]*" | cut -d= -f2)
# 增量才是关键：绝对值 > 0 只说明"启动时提交过"
hb_commits_first=$(printf '%s\n' "$clean" | grep "心跳 frames=" | tail -2 | head -1 | grep -o "commits=[0-9]*" | cut -d= -f2)
hb_wakes=$(printf '%s\n' "$clean" | grep "心跳 frames=" | tail -1 | grep -o "wakes=[0-9]*" | cut -d= -f2)
hb_pending=$(printf '%s\n' "$clean" | grep "心跳 frames=" | tail -1 | grep -o "pending_frames=[a-z]*" | cut -d= -f2)
hb_count=$(printf '%s\n' "$clean" | grep -c "心跳 frames=")
first_frame=$(printf '%s\n' "$hb_frames" | head -1)
last_frame=$(printf '%s\n' "$hb_frames" | tail -1)
if [ "$hb_count" -lt 2 ]; then
    bad "screen liveness: only $hb_count heartbeat(s) -- session too short?"
    note "heartbeat fires every 5s; BOOT_SECONDS=${BOOT_SECONDS} should give >= 4"
elif [ -n "$first_frame" ] && [ -n "$last_frame" ] && [ "$last_frame" -gt "$first_frame" ] 2>/dev/null; then
    ok "screen alive: frames $first_frame -> $last_frame (panel repaints)"
else
    bad "screen frozen: frames stayed at ${last_frame:-?} (compositor loop alive, nothing rendered)"
    note "components mapped=${hb_mapped:-?} panel_mapped=${hb_panel:-?} client commits=${hb_commits:-?}"
    note "wakes=${hb_wakes:-?} pending_frames=${hb_pending:-?}"
    if [ -n "${hb_commits_first:-}" ] && [ "${hb_commits:-0}" -gt "${hb_commits_first:-0}" ] 2>/dev/null; then
        note "clients ARE committing (${hb_commits_first} -> ${hb_commits}) but we did not render"
        note "-> our damage/render path is broken"
    elif [ "${hb_pending:-false}" = "true" ]; then
        note "clients are WAITING for frame callbacks and we are not delivering -> wake path"
    else
        note "clients are NOT committing and NOT waiting -> the client (GTK) is stuck"
        note "on its own side (GL/dmabuf init). Retry with GTK's GL disabled:"
        note "  GDK_DEBUG=gl-disable scripts/boot-check.sh"
    fi
    if [ "${hb_panel:-false}" != "true" ]; then
        note "the panel itself was never mapped -> nothing can repaint"
        note "check the panel window: $(printf '%s\n' "$shell_clean" | grep -c "枚举显示器") monitor enum(s) in the shell log"
    else
        note "check for a stuck page flip: $(printf '%s\n' "$clean" | grep -c "pending_flip=true") heartbeats with pending_flip=true"
        note "common cause: vblank events stopped after the first flip"
    fi
fi

# 3.3c Shell 还连着控制面吗（掉了 = 面板冻在最后一帧，桌面看起来"正常"）
if [ "${hb_clients:-0}" -ge 1 ] 2>/dev/null; then
    ok "shell still attached to the control socket"
else
    bad "shell is gone (ctl_clients=${hb_clients:-?}) -- the desktop is a frozen picture"
    note "shell log tail:"
    printf '%s\n' "$shell_clean" | tail -3 | sed 's/^/        /'
fi

# 3.4 Shell 起来了 & 枚举到显示器
if [ -n "$shell_clean" ] && printf '%s\n' "$shell_clean" | grep -q "枚举显示器"; then
    monitors=$(printf '%s\n' "$shell_clean" | grep -o "monitors=[0-9]*" | tail -1 | cut -d= -f2)
    ok "shell up, monitors=$monitors (one panel each)"
else
    bad "shell did not enumerate monitors (see $SHELL_LOG)"
    note "is org.mojia.Shell taken by a leftover process? pkill -x mojia-shell"
fi

# 3.4b 组件真的上屏了吗（"认成组件"不等于"画出来了"）
mapped=$(printf '%s\n' "$clean" | grep -c "组件已上屏")
if [ "$mapped" -ge 2 ]; then
    ok "components mapped: $mapped"
    printf '%s\n' "$clean" | grep "组件已上屏" | sed 's/.*role=/      role=/' | cut -c1-92
else
    bad "components mapped: $mapped (expected >= 2: panel + dock)"
    note "promoted but never mapped -> configure 没落地（客户端一直等尺寸）"
fi

# 3.4c 组件按尺寸提交了吗（configure 真的往返成功）
sized=$(printf '%s\n' "$clean" | grep -c "组件已按尺寸提交")
if [ "$sized" -ge 2 ]; then
    ok "components committed at the configured size: $sized"
else
    bad "components committed at the configured size: $sized (configure round-trip failed)"
    note "the client never acked our configure -> it may be stuck before its first paint"
fi

# 3.5 面板 / Dock 被认成组件（这是"桌面上有东西"的硬证据）
components=$(printf '%s\n' "$clean" | grep -c "提升为 Shell 组件")
if [ "$components" -ge 2 ]; then
    ok "components promoted: $components (panel + dock expected)"
    printf '%s\n' "$clean" | grep "提升为 Shell 组件" | sed 's/.*role=/      role=/' | cut -c1-96
else
    bad "components promoted: $components (expected >= 2: panel + dock)"
fi

# 3.6 自有 schema 读到了吗（读不到 = 设置中心改的东西全部静默失效）
missing=$(printf '%s\n' "$shell_clean" | grep -c "找不到 org\.mojia")
if [ -n "$shell_clean" ] && [ "$missing" -eq 0 ]; then
    ok "org.mojia.* schemas visible to the shell"
else
    bad "org.mojia.* schemas NOT found ($missing warnings) -- settings will silently do nothing"
    note "drm-session.sh sources scripts/env.sh; run from the repo root, or install data/schemas"
fi

# 3.6a Shell 自己的主循环还在跑吗（vitals/clock 计数器）
sh_beat=$(printf '%s\n' "$shell_clean" | grep "Shell 心跳" | tail -1)
if [ -z "$sh_beat" ]; then
    bad "shell printed no heartbeat (main loop never started?)"
else
    sh_vitals=$(printf '%s' "$sh_beat" | grep -o "vitals=[0-9]*" | cut -d= -f2)
    sh_clock=$(printf '%s' "$sh_beat" | grep -o "clock=[0-9]*" | cut -d= -f2)
    sh_stalled=$(printf '%s\n' "$shell_clean" | grep -c "Shell 主循环卡住了")
    if [ "$sh_stalled" -gt 0 ]; then
        bad "shell main loop stalled ${sh_stalled}x"
        printf '%s\n' "$shell_clean" | grep "Shell 主循环卡住了" | tail -2 | sed 's/^/        /'
    elif [ "${sh_vitals:-0}" -ge 2 ] 2>/dev/null; then
        ok "shell main loop alive (vitals=$sh_vitals clock=$sh_clock)"
    else
        bad "shell main loop barely ticked (vitals=${sh_vitals:-?} clock=${sh_clock:-?})"
        note "GTK timers are not firing -> find a blocking call on the main thread"
    fi
fi

# 3.6b Shell 日志里有没有崩溃/GTK 致命错误
# `Error reading events from display: Broken pipe` 是**合成器退出**时 Shell 的正常收尾，
# 不算崩溃（每次会话结束都会有一条）
crashed=$(printf '%s\n' "$shell_clean" \
    | grep -E "panicked at|thread .main. panicked|Gdk-Message" \
    | grep -vc "Error reading events from display")
if [ "$crashed" -eq 0 ]; then
    ok "no panic / Gdk fatal in the shell log"
else
    bad "shell log has $crashed panic/Gdk lines"
    printf '%s\n' "$shell_clean" | grep -E "panicked at|Gdk-Message" | head -2 | sed 's/^/        /'
fi

# 3.7 每屏配置下发并落地（多输出的关键链路）
if printf '%s\n' "$shell_clean" | grep -q "显示器配置已下发"; then
    applied=$(printf '%s\n' "$clean" | grep -o "显示器配置已应用 outputs=[0-9]*" | tail -1)
    if [ -n "$applied" ]; then
        ok "$applied"
    else
        bad "shell pushed display config but the compositor never applied it"
    fi
else
    bad "shell never pushed display config (check $SHELL_LOG)"
fi

say ""
if [ "$fails" -eq 0 ]; then
    say "RESULT: PASS -- session came up cleanly"
else
    say "RESULT: FAIL -- $fails check(s) failed"
fi
say ""
say "full log: $LOG"
say "shell   : $SHELL_LOG"
say "report  : scripts/drm-report.sh $LOG"
exit "$fails"
