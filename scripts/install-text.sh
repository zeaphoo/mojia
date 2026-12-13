#!/bin/sh
# 把 mojia-text 装成当前用户的默认文本编辑器（不需要 root）。
#
#   sh scripts/install-text.sh            # 装到 ~/.local
#   sh scripts/install-text.sh --uninstall
#
# 装什么：
#   ~/.local/bin/mojia-text
#   ~/.local/share/applications/org.mojia.Text.desktop
#
# 不做什么：不改系统 MIME 默认（`xdg-mime default` 会动 ~/.config/mimeapps.list，
# 那是你自己的选择，脚本只打印命令，不替你执行）。
set -eu

prefix="${XDG_DATA_HOME:-$HOME/.local/share}"
bindir="${XDG_BIN_HOME:-$HOME/.local/bin}"
apps="$prefix/applications"
desktop="$apps/org.mojia.Text.desktop"

uninstall=0
case "${1:-}" in
    --uninstall) uninstall=1 ;;
    -h|--help)
        sed -n '2,11p' "$0" | sed 's/^# \{0,1\}//'
        exit 0
        ;;
esac

if [ "$uninstall" -eq 1 ]; then
    rm -f "$bindir/mojia-text" "$desktop"
    command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$apps" 2>/dev/null || true
    echo "已卸载（二进制与 .desktop）"
    exit 0
fi

binary="${MOJIA_TEXT_BIN:-./target/release/mojia-text}"
[ -x "$binary" ] || binary="./target/debug/mojia-text"
if [ ! -x "$binary" ]; then
    echo "找不到 mojia-text，先 cargo build --release -p mojia-text" >&2
    exit 1
fi

mkdir -p "$bindir" "$apps"
install -m 755 "$binary" "$bindir/mojia-text"
install -m 644 data/applications/org.mojia.Text.desktop "$desktop"

command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$apps" 2>/dev/null || true

cat <<MESSAGE
已安装：
  $bindir/mojia-text
  $desktop

想把它设成默认文本编辑器（你自己确认再执行）：
  xdg-mime default org.mojia.Text.desktop text/plain markdown json

运行时依赖 GtkSourceView 5。系统里没有开发包的话先跑：
  sh scripts/setup-deps.sh && . scripts/env.sh

二进制文件不走 MIME 关联：在 mojia-files 里右键「以十六进制查看」，
或者命令行跑 mojia-text --hex <文件>。
MESSAGE
