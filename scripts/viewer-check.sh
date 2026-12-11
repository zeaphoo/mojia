#!/bin/sh
# 图片查看器的自检与实验（docs/24 §13）。
#
#   sh scripts/viewer-check.sh              # 端到端自检（造 3 张样品 → 打开 → 翻页 → 缩放 → dump 画布）
#   sh scripts/viewer-check.sh perf         # V1 验收：各档缩放下一帧多少毫秒（含 LOD 选级）
#   sh scripts/viewer-check.sh all          # 自检 + 全部验证型实验
#   sh scripts/viewer-check.sh decode 图    # 对比 image 与 gdk-pixbuf 的解码差异
#
# 需要真实显示（X11 或 Wayland 都行）。自检**不需要**人看着：
# 它把画布 dump 成 PPM，并断言"画布上真的有像素"。
set -eu

binary="${MOJIA_VIEWER_BIN:-./target/debug/mojia-viewer}"
if [ ! -x "$binary" ]; then
    echo "找不到 $binary，先 cargo build -p mojia-viewer" >&2
    exit 1
fi

mode="${1:-selfcheck}"

case "$mode" in
    selfcheck)
        exec "$binary" --experiment selfcheck
        ;;
    perf)
        exec "$binary" --experiment canvas-perf
        ;;
    all)
        status=0
        for exp in selfcheck canvas-perf cairo-filter frame-render marks-render redact-export bounds pan premul; do
            echo
            echo "== $exp"
            "$binary" --experiment "$exp" || status=1
        done
        exit "$status"
        ;;
    decode)
        [ $# -ge 2 ] || { echo "用法：$0 decode <图片>" >&2; exit 2; }
        exec "$binary" --experiment "decode-diff:$2"
        ;;
    *)
        echo "用法：$0 [selfcheck|perf|all|decode <图片>]" >&2
        exit 2
        ;;
esac
