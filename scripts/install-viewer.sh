#!/bin/sh
# 把 mojia-viewer 装成当前用户的图片查看器候选（不需要 root）。
#
#   sh scripts/install-viewer.sh            # 装到 ~/.local
#   sh scripts/install-viewer.sh --uninstall
#
# 装什么：
#   ~/.local/bin/mojia-viewer
#   ~/.local/share/applications/org.mojia.Viewer.desktop
#
# 不做什么：不改系统 MIME 默认（脚本只打印 `xdg-mime default` 命令，不替你执行）。
set -eu

prefix="${XDG_DATA_HOME:-$HOME/.local/share}"
bindir="${XDG_BIN_HOME:-$HOME/.local/bin}"
apps="$prefix/applications"
desktop="$apps/org.mojia.Viewer.desktop"

uninstall=0
case "${1:-}" in
    --uninstall) uninstall=1 ;;
    -h|--help)
        sed -n '2,11p' "$0" | sed 's/^# \{0,1\}//'
        exit 0
        ;;
esac

if [ "$uninstall" -eq 1 ]; then
    rm -f "$bindir/mojia-viewer" "$desktop"
    command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$apps" 2>/dev/null || true
    echo "已卸载（二进制与 .desktop）"
    exit 0
fi

binary="${MOJIA_VIEWER_BIN:-./target/release/mojia-viewer}"
[ -x "$binary" ] || binary="./target/debug/mojia-viewer"
if [ ! -x "$binary" ]; then
    echo "找不到 mojia-viewer，先 cargo build --release -p mojia-viewer" >&2
    exit 1
fi

mkdir -p "$bindir" "$apps"
install -m 755 "$binary" "$bindir/mojia-viewer"
install -m 644 data/applications/org.mojia.Viewer.desktop "$desktop"

command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$apps" 2>/dev/null || true

cat <<MESSAGE
已安装：
  $bindir/mojia-viewer
  $desktop

想把它设成默认图片查看器（你自己确认再执行）：
  xdg-mime default org.mojia.Viewer.desktop image/png image/jpeg image/gif \\
      image/webp image/tiff image/bmp image/svg+xml image/avif image/jxl

注意：MimeType 列表与 mojia-image-core 的解码能力一致；
加进来的格式如果解码器不支持，会退化成"打不开"而不是白屏——这是刻意的。
MESSAGE
