#!/bin/sh
# 供 demo/dev 使用：把本地编译的 gtk4-layer-shell 暴露给 cargo 与运行期。
#
# 系统里没有 libgtk4-layer-shell 时，用 scripts/setup-deps.sh 装到 ~/.local/mojia。

MOJIA_DEPS="${MOJIA_DEPS:-$HOME/.local/mojia}"

if [ -d "$MOJIA_DEPS/lib/pkgconfig" ]; then
    export PKG_CONFIG_PATH="$MOJIA_DEPS/lib/pkgconfig:${PKG_CONFIG_PATH:-}"
fi
if [ -d "$MOJIA_DEPS/lib" ]; then
    export LD_LIBRARY_PATH="$MOJIA_DEPS/lib:${LD_LIBRARY_PATH:-}"
fi

export MOJIA_DEPS
