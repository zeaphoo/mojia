#!/bin/sh
# 渲染顺序自检：确认"屏幕上真正画出来的"和"我们以为画出来的"是同一张图。
#
# 为什么需要这个脚本：`scene_elements` 必须返回**前到后**（front-to-back）顺序，
# 因为 `OutputDamageTracker` 会 `iter().rev()` 从末尾往前画。顺序传错时叠放会整体
# 反过来——窗口压住 Dock、光标被窗口吃掉。更麻烦的是**只看背景和窗口几乎看不出来**，
# 只有光标压在 Dock/面板上才暴露，于是很容易被误诊成"指针坐标不对"。
#
# 做法：同一次嵌套会话里，每一帧同时写两张快照：
#   snap-N.ppm      自己按列表顺序画（不看 damage）
#   snap-N-dmg.ppm  走 `OutputDamageTracker`，也就是真实屏幕的路径
# 两张必须逐字节相同。不同就说明渲染顺序（或 damage 判定）有问题。
#
# 用法：scripts/render-order-check.sh    （需要 xvfb-run，不需要真显卡）
set -e
cd "$(dirname "$0")/.."

BIN=./target/debug/mojia-comp
if [ ! -x "$BIN" ]; then
    echo "先 cargo build -p mojia-comp" >&2
    exit 1
fi

OUT=$(mktemp -d)
echo "快照目录：$OUT"
trap 'rm -rf "$OUT"' EXIT

# 光标钉在 Dock 上：这是唯一能暴露叠放顺序的位置
timeout 90 xvfb-run -a -s "-screen 0 1280x800x24" bash -c '
    export MOJIA_SNAPSHOT='"$OUT"' MOJIA_SNAPSHOT_EVERY=4
    export MOJIA_POINTER_AT=640,775 MOJIA_DEBUG=mojia_comp=info,warn
    '"$PWD"'/target/debug/mojia-comp --shell >'"$OUT"'/run.log 2>&1 &
    sleep 9
    kill %1 2>/dev/null || true
    wait 2>/dev/null || true
'

checked=0
for manual in "$OUT"/snap-*.ppm; do
    case "$manual" in
        *-dmg.ppm) continue ;;
    esac
    [ -f "$manual" ] || continue
    dmg="${manual%.ppm}-dmg.ppm"
    [ -f "$dmg" ] || continue
    if ! cmp -s "$manual" "$dmg"; then
        echo "渲染顺序不一致：$manual vs $dmg" >&2
        echo "（说明 scene_elements 的顺序和 OutputDamageTracker 的期望对不上，"
        echo "  或者某个元素被 damage 判定误跳过了）" >&2
        exit 1
    fi
    checked=$((checked + 1))
done

if [ "$checked" -eq 0 ]; then
    echo "没有抓到任何可比的快照（看看 $OUT/run.log）" >&2
    exit 1
fi

echo "渲染顺序自检通过：$checked 帧，两条绘制路径逐字节一致"
