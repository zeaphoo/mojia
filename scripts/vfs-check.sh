#!/bin/sh
# docs/25 §8.1 的依赖纪律，一条命令验收。
#
# 用法：scripts/vfs-check.sh
set -u
fail=0

# 只看代码，不看注释（注释里提到某个名字是允许的）
code_hits() {
    grep -rn "$1" "$2" 2>/dev/null | grep -v ':[0-9]\+:[[:space:]]*//'
}

check_absent() {
    hits=$(code_hits "$1" "$2")
    if [ -n "$hits" ]; then
        echo "✗ $3"
        echo "$hits" | sed 's/^/    /'
        fail=1
    else
        echo "✓ $3"
    fi
}

check_absent 'gio::'      crates/mojia-files-core/src 'files-core 不再依赖 gio'
check_absent 'gtk::'      crates/mojia-vfs/src       '客户端不碰 GTK'
check_absent 'gio::'      crates/mojia-vfs/src       '客户端不碰 gio'
check_absent 'glib::'     crates/mojia-vfs/src       '客户端不碰 GLib'
check_absent 'std::fs'    crates/mojia-vfs-proto/src 'proto 零 I/O'
check_absent 'tokio'      crates/mojia-vfs-proto/src 'proto 不依赖 runtime'
check_absent 'gtk::'      crates/mojia-vfsd/src      '权威不碰 GTK'
# FUSE 视图是"同一命名空间的下游投影"（docs/25 §4.5）：只许用客户端，
# 不许自己连后端/自己开 socket，否则就会出现"ls 里是另一份连接"。
check_absent 'mojia_vfs_backend' crates/mojia-vfs-fuse/src 'FUSE 视图不碰后端'
check_absent 'gtk::'       crates/mojia-vfs-fuse/src  'FUSE 视图不碰 GTK'
if grep -q 'mojia-vfs-backend = \|mojia-vfsd = ' crates/mojia-vfs-fuse/Cargo.toml 2>/dev/null; then
    echo "✗ FUSE 视图依赖了后端/权威"
    fail=1
else
    echo "✓ FUSE 视图只依赖客户端"
fi

# 后端不许依赖客户端（会诱使后端写重试/缓存/事件对账）
if grep -q 'mojia-vfs = ' crates/mojia-vfs-backend/Cargo.toml 2>/dev/null; then
    echo "✗ backend 依赖了客户端"
    fail=1
else
    echo "✓ backend 不依赖客户端"
fi

[ "$fail" -eq 0 ] && echo "全部通过" || echo "有违规"
exit "$fail"
