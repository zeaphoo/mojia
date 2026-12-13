#!/bin/sh
# 构建系统里缺失的 C 依赖，装到 $MOJIA_DEPS（默认 ~/.local/mojia），
# 不碰系统目录、不需要 root。
#
#   1) gtk4-layer-shell —— 面板 / Dock 需要（从源码编译）
#   2) VTE 4（libvte-2.91-gtk4）—— mojia-terminal 需要（从发行版 .deb 取）
#   3) GtkSourceView 5 —— mojia-text 需要（从发行版 .deb 取，仅 dev 包）
#
# 注意：这里装的是**本机开发用的最新版本**，不代表仓库要求的版本。
# Cargo.toml 里的 feature 级别是「代码用到的最高 API」（见 docs/02 §12.1），
# 比本机库旧；本机版本≥地板就行。
#
# 需要：meson / ninja / wayland-scanner / gtk4 开发包；
#       第 2 步额外需要 dpkg + apt（Debian/Ubuntu 系），否则请手动装
#       `libvte-2.91-gtk4-dev`。

set -e
MOJIA_DEPS="${MOJIA_DEPS:-$HOME/.local/mojia}"
WORK="${TMPDIR:-/tmp}/mojia-deps"

mkdir -p "$WORK"
cd "$WORK"

# --- 1) gtk4-layer-shell ---------------------------------------------------
# 幂等：已经装过就跳过（clone + meson 一轮很慢，而且新版加了对
# gobject-introspection 的硬依赖，本机没有就会卡在这里）。
if [ -f "$MOJIA_DEPS/lib/pkgconfig/gtk4-layer-shell-0.pc" ]; then
    echo "gtk4-layer-shell: $MOJIA_DEPS 里已有，跳过"
else
if [ ! -d gtk4-layer-shell ]; then
    git clone --depth 1 https://github.com/wmww/gtk4-layer-shell
fi

cd gtk4-layer-shell
rm -rf build
meson setup build --prefix="$MOJIA_DEPS" --libdir=lib --buildtype=release \
    -Dvapi=false -Dintrospection=false
ninja -C build
ninja -C build install
fi

# --- 2) VTE 4（GTK4 分支）--------------------------------------------------
# 坑 1：包名只差 -gtk4。Ubuntu 默认装的 libvte-2.91-0 是 GTK3 版，不能给 GTK4 用，
#       pkg-config 找的是 `vte-2.91-gtk4`。
# 坑 2：直接 `apt install libvte-2.91-gtk4-dev` 在"只启用了 release pocket"的机器上
#       会失败：libvte-2.91-gtk4-0 依赖 libvte-2.91-common (= 0.76.0-1)，
#       而系统里装的是 -updates 的 0.76.0-1ubuntu0.1。这里用一个临时索引下载 .deb，
#       解开即用，不动系统的 sources，也不需要 root。
install_vte4() {
    if pkg-config --exists vte-2.91-gtk4; then
        echo "VTE 4: 系统里已有 $(pkg-config --modversion vte-2.91-gtk4)，跳过"
        return 0
    fi

    if ! command -v apt-get >/dev/null || ! command -v dpkg >/dev/null; then
        echo "VTE 4: 非 Debian 系或缺少 apt/dpkg，请自行安装 libvte-2.91-gtk4 的开发包" >&2
        return 1
    fi

    DEBDIR="$WORK/vte4-deb"
    rm -rf "$DEBDIR"
    mkdir -p "$DEBDIR"
    cd "$DEBDIR"

    ARCH="$(dpkg --print-architecture)"

    _download() {
        apt-get download libvte-2.91-gtk4-dev libvte-2.91-gtk4-0 2>/dev/null
    }
    _have_both() {
        ls libvte-2.91-gtk4-dev_*_"$ARCH".deb libvte-2.91-gtk4-0_*_"$ARCH".deb >/dev/null 2>&1
    }
    _deb_ver() {
        for f in libvte-2.91-gtk4-dev_*.deb; do
            [ -f "$f" ] || continue
            v="${f#libvte-2.91-gtk4-dev_}"
            echo "${v%_${ARCH}.deb}"
            return 0
        done
    }
    _common_ver() {
        dpkg-query -W -f='${Version}' libvte-2.91-common 2>/dev/null || true
    }

    # 临时索引（release + updates + security）：不动系统的 sources
    _fetch_tmp() {
        MIRROR="${APT_MIRROR:-$(sed -n 's|^URIs: *\(.*\)|\1|p' \
            /etc/apt/sources.list.d/ubuntu.sources 2>/dev/null | head -1)}"
        [ -n "$MIRROR" ] || MIRROR="http://archive.ubuntu.com/ubuntu/"
        SUITE="${APT_SUITE:-noble}"
        APT_TMP="$WORK/vte4-apt"
        rm -rf "$APT_TMP"
        mkdir -p "$APT_TMP/lists/partial" "$APT_TMP/cache/archives/partial"
        cat > "$WORK/vte4-tmp.sources" <<EOF
Types: deb
URIs: $MIRROR
Suites: $SUITE ${SUITE}-updates ${SUITE}-security
Components: main universe
Signed-By: /usr/share/keyrings/ubuntu-archive-keyring.gpg
EOF
        apt-get -o Dir::Etc::sourcelist="$WORK/vte4-tmp.sources" \
                -o Dir::Etc::sourceparts=/dev/null \
                -o Dir::State::lists="$APT_TMP/lists" \
                -o Dir::Cache="$APT_TMP/cache" \
                -o APT::Get::List-Cleanup=0 update >/dev/null
        rm -f libvte-2.91-gtk4-*.deb
        _download
    }

    # 系统索引能用就用（快）；下面三种情况走临时索引：
    #   - 系统索引里根本没这两个包
    #   - 只启用了 release pocket，版本与已装的 libvte-2.91-common 对不上
    #     （精确等号依赖就是这么打架的）
    _download || true
    if ! _have_both; then
        _fetch_tmp
    elif [ -n "$(_common_ver)" ] && [ "$(_deb_ver)" != "$(_common_ver)" ]; then
        echo "VTE 4: 索引给的是 $(_deb_ver)，系统装的是 $(_common_ver)，改用 -updates 索引"
        _fetch_tmp
    fi

    if ! _have_both; then
        echo "VTE 4: 下载 libvte-2.91-gtk4-* 失败（没有 apt 源 / 无网络？）" >&2
        echo "     请手动安装 libvte-2.91-gtk4 的开发包，或从源码编 VTE 0.76" >&2
        return 1
    fi

    for f in libvte-2.91-gtk4-*.deb; do
        [ -f "$f" ] || continue
        dpkg -x "$f" "$MOJIA_DEPS"
    done

    PC="$(find "$MOJIA_DEPS/usr" -name 'vte-2.91-gtk4.pc' 2>/dev/null | head -1)"
    if [ -z "$PC" ]; then
        echo "VTE 4: 解包后没找到 vte-2.91-gtk4.pc" >&2
        return 1
    fi
    # .deb 里的 .pc 写死了 prefix=/usr，改成解包目录，否则 -I 指到系统空目录
    sed -i "s|^prefix=.*|prefix=$MOJIA_DEPS/usr|" "$PC"
    echo "VTE 4: 已解包到 $MOJIA_DEPS/usr（$(basename "$PC") 的 prefix 已改写）"
}

install_vte4

# --- 3) GtkSourceView 5 ---------------------------------------------------
# 与 VTE 不同，这个简单很多：运行时库（libgtksourceview-5-0）在主流发行版里是
# 其它应用的基础依赖，基本都已装；缺的只是头文件 + `.pc`。所以：
#   - 只解一个 `-dev` 包（不碰 -0）；
#   - 不需要临时索引那套版本对齐（_fetch_tmp），因为不存在“运行时与 dev 同版本死磕”。
install_sourceview5() {
    # 注意：`.pc` 能找见 ≠ 能链接。`-dev` 包里只有一个 `libgtksourceview-5.so`
    # **符号链接**，它指向的 `libgtksourceview-5.so.0` 在运行时包（-0）里。
    # 所以我们除了看 pkg-config，还要看那个链接能落到实体上。
    _gsv_linkable() {
        ls /usr/lib/*/libgtksourceview-5.so.0 "$MOJIA_DEPS"/usr/lib/*/libgtksourceview-5.so.0 \
            >/dev/null 2>&1
    }

    if pkg-config --exists gtksourceview-5 && _gsv_linkable; then
        echo "GtkSourceView 5: 已可用（$(pkg-config --modversion gtksourceview-5)），跳过"
        return 0
    fi

    if ! command -v apt-get >/dev/null || ! command -v dpkg >/dev/null; then
        echo "GtkSourceView 5: 非 Debian 系或缺少 apt/dpkg，请自行安装 GtkSourceView 5 的开发包" >&2
        return 1
    fi

    SV_DIR="$WORK/gsv5-deb"
    rm -rf "$SV_DIR"
    mkdir -p "$SV_DIR"
    cd "$SV_DIR"

    if ! apt-get download libgtksourceview-5-dev 2>/dev/null; then
        echo "GtkSourceView 5: 下载 libgtksourceview-5-dev 失败（没有 apt 源 / 无网络？）" >&2
        echo "     请手动安装 GtkSourceView 5 开发包" >&2
        return 1
    fi
    for f in libgtksourceview-5-dev_*.deb; do
        [ -f "$f" ] || continue
        dpkg -x "$f" "$MOJIA_DEPS"
    done

    PC="$(find "$MOJIA_DEPS/usr" -name 'gtksourceview-5.pc' 2>/dev/null | head -1)"
    if [ -z "$PC" ]; then
        echo "GtkSourceView 5: 解包后没找到 gtksourceview-5.pc" >&2
        return 1
    fi
    # 与 VTE 同一个坑：.deb 里的 .pc 写死 prefix=/usr
    sed -i "s|^prefix=.*|prefix=$MOJIA_DEPS/usr|" "$PC"

    # 把 .so 符号链接接到**系统已有的运行时库**上：
    #   - 不往 $MOJIA_DEPS 里再塞一份 .so（系统里已经有了，重复只会造成版本混乱）；
    #   - 系统没有运行时库时，才去解 -0 包。
    LINK="$(dirname "$PC")/../../lib/*/libgtksourceview-5.so"
    SYS_SO="$(ls /usr/lib/*/libgtksourceview-5.so.0 2>/dev/null | head -1)"
    if [ -n "$SYS_SO" ]; then
        for l in "$MOJIA_DEPS"/usr/lib/*/libgtksourceview-5.so; do
            # 注意用 -L：[ -e ] 对**悬空**的符号链接是 false，而这个链接正好悬空
            { [ -L "$l" ] || [ -e "$l" ]; } && [ ! -e "$l.0" ] && ln -sf "$SYS_SO" "$l"
        done
        echo "GtkSourceView 5: 已解包到 $MOJIA_DEPS/usr（.so 指向系统的 $SYS_SO）"
    else
        apt-get download libgtksourceview-5-0 2>/dev/null || true
        for f in libgtksourceview-5-0_*.deb; do
            [ -f "$f" ] && dpkg -x "$f" "$MOJIA_DEPS"
        done
        echo "GtkSourceView 5: 已解包到 $MOJIA_DEPS/usr（系统无运行时库，连 -0 一起解）"
    fi
}

install_sourceview5

echo
echo "已安装到 $MOJIA_DEPS"
echo "之后用： . scripts/env.sh   再 cargo build"
