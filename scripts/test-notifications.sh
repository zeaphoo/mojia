#!/bin/sh
# 在**私有 D-Bus 会话**里测通知：宿主的通知守护占着 org.freedesktop.Notifications，
# 所以嵌套开发时用它才能让我们自己的守护拿到名字。
#
# 用法：
#   ./scripts/test-notifications.sh           # 起私总线 + 会话 + 发一条通知
#   ./scripts/test-notifications.sh --no-ui   # 只起总线并打印地址（自己手动测）

set -e
cd "$(dirname "$0")/.."
. scripts/env.sh

. scripts/private-bus.sh

MOJIA_MOD_KEY="${MOJIA_MOD_KEY:-ctrl}" ./target/debug/mojia-comp --shell &
COMP_PID=$!
trap 'kill $COMP_PID $DBUS_PID 2>/dev/null || true' EXIT
sleep 8

notify-send -a "mojia" -i dialog-information "通知测试" "这条通知来自项目自带的脚本，用的是一条私有 D-Bus 会话。"
echo "已发送通知，看屏幕右上角；Ctrl+C 结束"
wait $COMP_PID
