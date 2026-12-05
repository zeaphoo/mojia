#!/bin/sh
# 一条命令起 DRM 会话（在**自己的 VT** 上以普通用户跑：Ctrl+Alt+F3 登录后执行）。
#
# 用法：
#   scripts/go-drm.sh                          # 只起桌面（顶栏 + Dock）
#   scripts/go-drm.sh --command gnome-calculator
#
# 它会做三件以前要手动记的事：
#   1. 清掉残留的 mojia-shell（它占着 org.mojia.Shell，不清掉的话新 Shell 会
#      activate 到旧进程然后自己退出，桌面上就没有面板/Dock）
#   2. 准备好快照目录（每 N 帧把整屏落成 PPM，退出后可以自己看帧）
#   3. 把合成器和 Shell 的 debug 日志都写进同一个文件
#
# 退出：等看门狗（默认 60s），或在**另一个 VT** 上 pkill -x mojia-comp
# 退出后看结论：scripts/drm-report.sh
set -e
cd "$(dirname "$0")/.."

if [ ! -x ./target/debug/mojia-comp ]; then
    echo "先 cargo build -p mojia-comp -p mojia-shell" >&2
    exit 1
fi

# 1) 清残留 Shell
if pgrep -x mojia-shell >/dev/null 2>&1; then
    echo "清掉残留的 mojia-shell"
    pkill -x mojia-shell || true
    sleep 1
fi

# 2) 快照目录
SHOTS=${MOJIA_SNAPSHOT:-/tmp/mojia-shots}
rm -rf "$SHOTS"
mkdir -p "$SHOTS"

LOG=${MOJIA_LOG_FILE:-$HOME/mojia-drm.log}
echo "shots : $SHOTS"
echo "log   : $LOG"
echo "report: scripts/drm-report.sh"
echo

# 3) 截图自检（可选）：等合成器起来后跑两种截图路径，结果追加进日志
if [ -n "${MOJIA_CAPTURE_SELFTEST:-}" ]; then
    (
        sleep 6
        BIN=./target/debug/mojia-capture-test
        if [ -x "$BIN" ]; then
            {
                echo "=== capture selftest: shm ==="
                WAYLAND_DISPLAY="${MOJIA_SOCKET:-mojia-0}" "$BIN" \
                    --icc-toplevel /tmp/selftest-shm.ppm \
                    --app-id "$MOJIA_CAPTURE_SELFTEST" 2>&1
                echo "=== capture selftest: dmabuf ==="
                WAYLAND_DISPLAY="${MOJIA_SOCKET:-mojia-0}" "$BIN" \
                    --icc-toplevel /tmp/selftest-dmabuf.ppm \
                    --app-id "$MOJIA_CAPTURE_SELFTEST" --dmabuf 2>&1
                echo "=== capture selftest done ==="
            } >> "$LOG" 2>&1
        fi
    ) &
fi

# 4) 交给 drm-session.sh（它负责: 会话总线 / 看门狗 / XDG_RUNTIME_DIR / --drm --shell）
MOJIA_SNAPSHOT="$SHOTS" \
MOJIA_SNAPSHOT_EVERY="${MOJIA_SNAPSHOT_EVERY:-60}" \
# 默认 info：debug 级别的指针/唤出日志实测 300+ 行/秒（一分钟 5MB），
# 格式化 + 写盘本身就会拖慢主循环。要诊断时显式 MOJIA_DEBUG=mojia_comp=debug,warn。
MOJIA_DEBUG="${MOJIA_DEBUG:-mojia_comp=info,mojia_shell=info,warn}" \
MOJIA_LOG_FILE="$LOG" \
exec scripts/drm-session.sh "$@"
