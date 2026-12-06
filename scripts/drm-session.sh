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
#   MOJIA_DEBUG         日志过滤（默认 info；调问题时用 mojia_comp=debug,warn）
#   MOJIA_SNAPSHOT      设成目录就落快照（PPM）：每 N 帧环形覆盖 snap-0..3.ppm
#   MOJIA_SNAPSHOT_EVERY 环形快照间隔帧数（默认 60 ≈ 1 秒一张）
#   MOJIA_SNAPSHOT_FRAMES 也可以指定固定帧号，如 90,150,300
set -e
cd "$(dirname "$0")/.."

# ---- 自有 gsettings schema（org.mojia.*）----
#
# 必须在起合成器之前设好：Shell 用 gsettings 读 `org.mojia.wm`（每屏配置、熄屏、
# 夜灯、快捷键…）。没设的话 `gio::SettingsSchemaSource` 找不到它们，Shell 只会
# 打一条 warn 然后**静默退化**（设置中心改的东西全不生效），很难查。
if [ -f scripts/env.sh ]; then
    # shellcheck disable=SC1091
    . scripts/env.sh
fi

# ---- 会话总线 ----
#
# 这一条是"点 Dock 图标启动了、但没有窗口"的根因：VT 上只登录 shell 时没有
# DBUS_SESSION_BUS_ADDRESS，GTK 程序一启动就 `Cannot autolaunch D-Bus without X11
# $DISPLAY` 然后退出，屏幕上当然什么都没有。真 GNOME 会话里这条是 session 提供的。
if [ -z "${DBUS_SESSION_BUS_ADDRESS:-}" ] && command -v dbus-run-session >/dev/null 2>&1; then
    echo "没有会话总线，用 dbus-run-session 起一个"
    exec dbus-run-session -- "$0" "$@"
fi

# XDG_RUNTIME_DIR：Wayland socket 和总线都在这里
if [ -z "${XDG_RUNTIME_DIR:-}" ] && [ -d "/run/user/$(id -u)" ]; then
    XDG_RUNTIME_DIR="/run/user/$(id -u)"
    export XDG_RUNTIME_DIR
fi

BIN=./target/debug/mojia-comp
[ -x "$BIN" ] || { echo "先 cargo build -p mojia-comp" >&2; exit 1; }

: "${MOJIA_DRM_WATCHDOG:=60}"
: "${MOJIA_DEBUG:=mojia_comp=info,mojia_shell=info,warn}"
MOJIA_LOG_FILE="${MOJIA_LOG_FILE:-$HOME/mojia-drm.log}"
export MOJIA_DRM_WATCHDOG MOJIA_DEBUG MOJIA_LOG_FILE

echo "看门狗：${MOJIA_DRM_WATCHDOG}s（到点自动退出，控制台恢复）"
echo "日志：${MOJIA_LOG_FILE:-~/mojia-drm.log}"
echo "总线：${DBUS_SESSION_BUS_ADDRESS:-（没有！程序会启动失败）}"
echo "退出：等看门狗，或在别的 VT 上 pkill -f 'mojia-comp --drm'"
echo

exec "$BIN" --drm --shell "$@"
