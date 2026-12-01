#!/bin/sh
# 供 demo/dev 使用：把 $MOJIA_DEPS（默认 ~/.local/mojia）里自备的 C 依赖
# 暴露给 cargo（pkg-config）与运行期（动态库）。
#
#   - gtk4-layer-shell ：scripts/setup-deps.sh 编译安装，落在 $MOJIA_DEPS/lib
#   - VTE 4            ：scripts/setup-deps.sh 从发行版 .deb 解包，
#                        落在 $MOJIA_DEPS/usr（包名是 libvte-2.91-gtk4，
#                        注意 GTK3 的 libvte-2.91 不能给 GTK4 用）

MOJIA_DEPS="${MOJIA_DEPS:-$HOME/.local/mojia}"

# Debian/Ubuntu 的多架构库目录（x86_64-linux-gnu / aarch64-linux-gnu）
_arch="$(uname -m)"
_usrlib="$MOJIA_DEPS/usr/lib/${_arch}-linux-gnu"

# pkg-config：先看本地自备的，再落回系统
for _pc in "$_usrlib/pkgconfig" "$MOJIA_DEPS/lib/pkgconfig"; do
    [ -d "$_pc" ] && PKG_CONFIG_PATH="$_pc:${PKG_CONFIG_PATH:-}"
done
export PKG_CONFIG_PATH

# 运行期：VTE 4 的动态库在本地，系统里只有 GTK3 版
for _lib in "$_usrlib" "$MOJIA_DEPS/lib"; do
    [ -d "$_lib" ] && LD_LIBRARY_PATH="$_lib:${LD_LIBRARY_PATH:-}"
done
export LD_LIBRARY_PATH

export MOJIA_DEPS
