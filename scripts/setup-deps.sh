#!/bin/sh
# 构建系统里缺失的 C 依赖：gtk4-layer-shell（面板/Dock 需要）。
#
# 需要：meson / ninja / wayland-scanner / gtk4 开发包。
# 装到 $MOJIA_DEPS（默认 ~/.local/mojia），不碰系统目录、不需要 root。

set -e
MOJIA_DEPS="${MOJIA_DEPS:-$HOME/.local/mojia}"
WORK="${TMPDIR:-/tmp}/mojia-deps"

mkdir -p "$WORK"
cd "$WORK"

if [ ! -d gtk4-layer-shell ]; then
    git clone --depth 1 https://github.com/wmww/gtk4-layer-shell
fi

cd gtk4-layer-shell
rm -rf build
meson setup build --prefix="$MOJIA_DEPS" --libdir=lib --buildtype=release -Dvapi=false
ninja -C build
ninja -C build install

echo
echo "已安装到 $MOJIA_DEPS"
echo "之后用： . scripts/env.sh   再 cargo build"
