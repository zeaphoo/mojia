#!/bin/sh
# 把 mojia-files 装成"当前用户的默认文件管理器"（不需要 root）。
#
#   sh scripts/install-files.sh            # 装到 ~/.local
#   sh scripts/install-files.sh --uninstall
#
# 装什么：
#   ~/.local/bin/mojia-files
#   ~/.local/share/applications/org.mojia.Files.desktop
#
# 不做什么：不改系统 MIME 默认（`xdg-mime default` 会动 ~/.config/mimeapps.list，
# 但那是你自己的选择，脚本只打印命令，不替你执行）。
set -eu

prefix="${XDG_DATA_HOME:-$HOME/.local/share}"
bindir="${XDG_BIN_HOME:-$HOME/.local/bin}"
apps="$prefix/applications"
desktop="$apps/org.mojia.Files.desktop"

uninstall=0
case "${1:-}" in
    --uninstall) uninstall=1 ;;
    -h|--help)
        sed -n '2,10p' "$0" | sed 's/^# \{0,1\}//'
        exit 0
        ;;
esac

if [ "$uninstall" -eq 1 ]; then
    rm -f "$bindir/mojia-files" "$desktop"
    command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$apps" 2>/dev/null || true
    echo "已卸载（二进制与 .desktop）"
    exit 0
fi

binary="${MOJIA_FILES_BIN:-./target/release/mojia-files}"
[ -x "$binary" ] || binary="./target/debug/mojia-files"
if [ ! -x "$binary" ]; then
    echo "找不到 mojia-files，先 cargo build --release -p mojia-files" >&2
    exit 1
fi

mkdir -p "$bindir" "$apps"
install -m 755 "$binary" "$bindir/mojia-files"
install -m 644 data/applications/org.mojia.Files.desktop "$desktop"

command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$apps" 2>/dev/null || true

cat <<MESSAGE
已安装：
  $bindir/mojia-files
  $desktop

想把它设成默认文件管理器（你自己确认再执行）：
  xdg-mime default org.mojia.Files.desktop inode/directory

注意：如果会话里已经有别的文件管理器占着 org.freedesktop.FileManager1
（比如 Nautilus），"在文件夹中显示"仍会交给它；这是刻意的，不抢占。
MESSAGE
