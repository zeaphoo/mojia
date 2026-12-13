#!/bin/sh
# 把 mojia-terminal 装进当前用户的菜单（不需要 root）。
#
#   sh scripts/install-terminal.sh            # 装到 ~/.local
#   sh scripts/install-terminal.sh --uninstall
#
# 装什么：
#   ~/.local/bin/mojia-terminal
#   ~/.local/share/applications/org.mojia.Terminal.desktop
#
# 不做什么：不改 $TERMINAL、不设默认终端——那属于用户/发行版的选择。
set -eu

prefix="${XDG_DATA_HOME:-$HOME/.local/share}"
bindir="${XDG_BIN_HOME:-$HOME/.local/bin}"
apps="$prefix/applications"
desktop="$apps/org.mojia.Terminal.desktop"

uninstall=0
case "${1:-}" in
    --uninstall) uninstall=1 ;;
    -h|--help)
        sed -n '2,11p' "$0" | sed 's/^# \{0,1\}//'
        exit 0
        ;;
esac

if [ "$uninstall" -eq 1 ]; then
    rm -f "$bindir/mojia-terminal" "$desktop"
    command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$apps" 2>/dev/null || true
    echo "已卸载（二进制与 .desktop）"
    exit 0
fi

binary="${MOJIA_TERMINAL_BIN:-./target/release/mojia-terminal}"
[ -x "$binary" ] || binary="./target/debug/mojia-terminal"
if [ ! -x "$binary" ]; then
    echo "找不到 mojia-terminal，先 cargo build --release -p mojia-terminal" >&2
    exit 1
fi

mkdir -p "$bindir" "$apps"
install -m 755 "$binary" "$bindir/mojia-terminal"
install -m 644 data/applications/org.mojia.Terminal.desktop "$desktop"

command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$apps" 2>/dev/null || true

cat <<MESSAGE
已安装：
  $bindir/mojia-terminal
  $desktop

运行期依赖 VTE 4（GTK4 分支）。系统里没有的话先跑：
  sh scripts/setup-deps.sh && . scripts/env.sh

想让 \$TERMINAL 也指向它（你自己确认再执行）：
  gsettings set org.gnome.desktop.default-applications.terminal exec mojia-terminal
MESSAGE
