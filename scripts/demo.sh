#!/bin/sh
# M0 演示脚本：启动 nested 合成器，并在里面拉起几个 GTK4 应用。
#
# 用法：
#   ./scripts/demo.sh            # 默认：Super 作修饰键
#   MOJIA_MOD_KEY=ctrl ./scripts/demo.sh   # 在 GNOME 里 nested 跑时必须用 ctrl/alt
#
# 退出：焦点窗口上按 <Mod>+Escape，或 Ctrl+C。

set -e

cd "$(dirname "$0")/.."
. scripts/env.sh

BIN=./target/debug/mojia-comp
[ -x "$BIN" ] || cargo build

: "${MOJIA_MOD_KEY:=super}"
export MOJIA_MOD_KEY

echo "修饰键: $MOJIA_MOD_KEY（在宿主 GNOME 里跑时用 ctrl）"
echo "Wayland socket: mojia-0"

exec "$BIN" --shell \
    --command "gnome-text-editor" \
    --command "gnome-clocks" \
    --command "gnome-calculator"
