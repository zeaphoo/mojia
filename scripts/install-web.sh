#!/bin/sh
# 把 mojia-web 装成"当前用户的浏览器"（不需要 root）。
#
#   sh scripts/install-web.sh                # 装到 ~/.local
#   sh scripts/install-web.sh --set-default  # 顺便设成默认浏览器（会改 ~/.config/mimeapps.list）
#   sh scripts/install-web.sh --uninstall
#
# 装什么：
#   ~/.local/bin/mojia-web
#   ~/.local/share/applications/org.mojia.Web.desktop
set -eu

prefix="${XDG_DATA_HOME:-$HOME/.local/share}"
bindir="${XDG_BIN_HOME:-$HOME/.local/bin}"
apps="$prefix/applications"
desktop="$apps/org.mojia.Web.desktop"

uninstall=0
set_default=0
for arg in "$@"; do
    case "$arg" in
        --uninstall) uninstall=1 ;;
        --set-default) set_default=1 ;;
        -h|--help)
            sed -n '2,10p' "$0" | sed 's/^# \{0,1\}//'
            exit 0
            ;;
    esac
done

if [ "$uninstall" -eq 1 ]; then
    rm -f "$bindir/mojia-web" "$desktop"
    command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$apps" 2>/dev/null || true
    echo "已卸载（二进制与 .desktop）"
    exit 0
fi

binary="${MOJIA_WEB_BIN:-./target/release/mojia-web}"
[ -x "$binary" ] || binary="./target/debug/mojia-web"
if [ ! -x "$binary" ]; then
    echo "找不到 mojia-web，先 cargo build --release -p mojia-web" >&2
    exit 1
fi

root="$(cd "$(dirname "$0")/.." && pwd)"
mkdir -p "$bindir" "$apps"
ln -sf "$(cd "$(dirname "$binary")" && pwd)/$(basename "$binary")" "$bindir/mojia-web"
install -m 644 "$root/data/applications/org.mojia.Web.desktop" "$desktop"

if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$apps" 2>/dev/null || true
fi

echo "已安装："
echo "  $bindir/mojia-web"
echo "  $desktop"

if [ "$set_default" -eq 1 ]; then
    xdg-settings set default-web-browser org.mojia.Web.desktop
    echo "已设为默认浏览器（org.mojia.Web.desktop）"
else
    echo
    echo "要设成默认浏览器，执行："
    echo "  xdg-settings set default-web-browser org.mojia.Web.desktop"
fi
