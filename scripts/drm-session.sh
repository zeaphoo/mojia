#!/bin/sh
# 在自己的 VT（Ctrl+Alt+F3 登录后）上启动 mojia-comp 的 DRM 会话。
#
# 为什么要有这个脚本：直接跑 `mojia-comp --drm` 需要三件容易忘的事——
# 看门狗（不然 VT 卡住切不回来）、debug 日志（VT 上控制台输出会被 fbcon 弄乱）、
# 以及 --shell。这里一次设好。
#
# 用法：
#   scripts/drm-session.sh                 # 顶栏 + Dock
#   scripts/drm-session.sh --command gtk4-demo
#
# 环境变量：
#   MOJIA_DRM_WATCHDOG  看门狗秒数（默认 60，0 关闭）
#   MOJIA_DEBUG         日志过滤（默认 mojia_comp=debug,warn）
set -e
cd "$(dirname "$0")/.."

BIN=./target/debug/mojia-comp
[ -x "$BIN" ] || { echo "先 cargo build -p mojia-comp" >&2; exit 1; }

: "${MOJIA_DRM_WATCHDOG:=60}"
: "${MOJIA_DEBUG:=mojia_comp=debug,warn}"
export MOJIA_DRM_WATCHDOG MOJIA_DEBUG

echo "看门狗：${MOJIA_DRM_WATCHDOG}s（到点自动退出，控制台恢复）"
echo "日志：~/mojia-drm.log"
echo "退出：等看门狗，或在别的 VT 上 pkill -f 'mojia-comp --drm'"
echo

exec "$BIN" --drm --shell "$@"
