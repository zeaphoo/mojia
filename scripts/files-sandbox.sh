#!/bin/sh
# 用一次性沙箱跑文件管理器：HOME / XDG 全在临时目录里，
# 无论点什么（包括删除、清空回收站）都碰不到真实用户数据。
#
#   sh scripts/files-sandbox.sh            # 起窗口，沙箱路径会打印出来
#   sh scripts/files-sandbox.sh --keep     # 退出后保留沙箱，便于检查回收站
#
# 回收站落在 $SANDBOX/data/Trash（不是 ~/.local/share/Trash）。
set -eu

keep=0
[ "${1:-}" = "--keep" ] && keep=1

binary="${MOJIA_FILES_BIN:-./target/debug/mojia-files}"
if [ ! -x "$binary" ]; then
    echo "找不到 $binary，先 cargo build -p mojia-files" >&2
    exit 1
fi

sandbox="$(mktemp -d "${TMPDIR:-/tmp}/mojia-files-sandbox.XXXXXX")"
mkdir -p "$sandbox/home" "$sandbox/config" "$sandbox/data" "$sandbox/work"

# 样本：普通文件、空目录、深层目录、隐藏文件、符号链接（含指向目录的）
printf 'hello\n' > "$sandbox/work/notes.txt"
printf 'one\ntwo\n' > "$sandbox/work/report.md"
mkdir -p "$sandbox/work/empty" "$sandbox/work/deep/a/b/c"
printf 'x\n' > "$sandbox/work/deep/a/b/c/leaf.txt"
printf 'secret\n' > "$sandbox/work/.hidden"
ln -s notes.txt "$sandbox/work/link-to-notes"
ln -s deep "$sandbox/work/link-to-dir"

echo "沙箱：$sandbox"
echo "回收站：$sandbox/data/Trash"
echo "工作目录：$sandbox/work"

cleanup() {
    if [ "$keep" -eq 0 ]; then
        rm -rf "$sandbox"
    else
        echo "保留沙箱：$sandbox"
    fi
}
trap cleanup EXIT INT TERM

HOME="$sandbox/home" \
XDG_CONFIG_HOME="$sandbox/config" \
XDG_DATA_HOME="$sandbox/data" \
XDG_CACHE_HOME="$sandbox/cache" \
    "$binary" "$sandbox/work"
