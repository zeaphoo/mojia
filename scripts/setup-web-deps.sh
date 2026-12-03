#!/bin/sh
# WebKitGTK 6.0 的开发文件（`webkitgtk-6.0.pc`）兜底安装：
# 装到 $MOJIA_DEPS/usr（默认 ~/.local/mojia/usr），不碰系统目录、不需要 root。
#
# 什么时候需要这个脚本：
#   - `pkg-config --exists webkitgtk-6.0` 失败时，`webkit6-sys` 会在**编译期**报错；
#   - 大多数发行版直接装开发包就行（有 root 的话别用这个脚本）：
#       Debian/Ubuntu : sudo apt install libwebkitgtk-6.0-dev
#       Fedora        : sudo dnf install webkitgtk6.0-devel
#       Arch          : sudo pacman -S webkitgtk-6.0
#
# 原理（docs/21 §2.4）：webkit6-sys 用 system-deps 走 pkg-config，绑定是**预生成**的
# （不跑 bindgen），所以只需要 .pc 能被找到、`-lwebkitgtk-6.0` 能解析：
#   1) 从发行版下载 dev 包，dpkg -x 解到 $MOJIA_DEPS/usr；
#   2) .pc 里的 prefix 还是 /usr，改成本地目录；
#   3) dev 包里的 `.so` 是指向 `.so.N` 的软链，本体在系统目录 —— 补一根直接指向本体的软链。
#
# 之后用 `. scripts/env.sh` 把 $MOJIA_DEPS/usr/.../pkgconfig 放进 PKG_CONFIG_PATH。

set -e
MOJIA_DEPS="${MOJIA_DEPS:-$HOME/.local/mojia}"
WORK="${TMPDIR:-/tmp}/mojia-deps/webkit6"

if pkg-config --exists webkitgtk-6.0; then
    echo "WebKitGTK 6.0: 系统里已有 $(pkg-config --modversion webkitgtk-6.0)，跳过"
    exit 0
fi

if ! command -v apt-get >/dev/null || ! command -v dpkg >/dev/null; then
    echo "WebKitGTK 6.0: 非 Debian 系或缺少 apt/dpkg，请自行安装 webkitgtk-6.0 的开发包" >&2
    exit 1
fi

ARCH="$(dpkg --print-architecture)"
ARCHLIB="$(uname -m)-linux-gnu"

rm -rf "$WORK"
mkdir -p "$WORK"
cd "$WORK"

echo "下载 libwebkitgtk-6.0-dev / libjavascriptcoregtk-6.0-dev …"
apt-get download libwebkitgtk-6.0-dev libjavascriptcoregtk-6.0-dev

for deb in ./*.deb; do
    dpkg -x "$deb" "$MOJIA_DEPS"
done

LIBDIR="$MOJIA_DEPS/usr/lib/$ARCHLIB"
PCDIR="$LIBDIR/pkgconfig"

# 3) 补软链（本体在系统里，不需要再拷一份 90MB 的库）
for so in /usr/lib/"$ARCHLIB"/libwebkitgtk-6.0.so.4 /usr/lib/"$ARCHLIB"/libjavascriptcoregtk-6.0.so.1; do
    [ -e "$so" ] && ln -sf "$so" "$LIBDIR"/
done

# 2) 改 prefix / libdir
for pc in "$PCDIR"/*.pc; do
    sed -i "s|^prefix=/usr|prefix=$MOJIA_DEPS/usr|; s|^libdir=.*|libdir=$LIBDIR|" "$pc"
done

echo
echo "装好了（免 root）。下一步："
echo "  . scripts/env.sh"
echo "  pkg-config --modversion webkitgtk-6.0   # 期望 2.4x"
echo
echo "注意：本机若是 NVIDIA 且没有 GBM/EGL，运行时要加 WEBKIT_DISABLE_DMABUF_RENDERER=1（docs/21 §2.3）。"
