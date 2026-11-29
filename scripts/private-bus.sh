#!/bin/sh
# 起一条**私有 D-Bus 会话**（不配 servicedir，避免 D-Bus 激活把宿主的
# xdg-desktop-portal 之类拉起来抢总线名）。
#
# 嵌套开发时用它才能测我们自己的：
#   - org.freedesktop.Notifications（通知守护）
#   - org.freedesktop.portal.Desktop（Settings portal）
#
# 用法：
#   . scripts/private-bus.sh      # 导出 DBUS_SESSION_BUS_ADDRESS
#   ./scripts/private-bus.sh      # 只打印地址，前台挂着

BUS_DIR="${TMPDIR:-/tmp}/mojia-bus"
SOCKET="$BUS_DIR/socket"
CONF="$BUS_DIR/bus.conf"

mkdir -p "$BUS_DIR"
rm -f "$SOCKET"

cat > "$CONF" <<CONFIG
<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN" "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:path=$SOCKET</listen>
  <auth>EXTERNAL</auth>
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>
CONFIG

dbus-daemon --config-file="$CONF" --nofork --nopidfile &
DBUS_PID=$!
trap 'kill $DBUS_PID 2>/dev/null || true' EXIT
sleep 0.4

export DBUS_SESSION_BUS_ADDRESS="unix:path=$SOCKET"
echo "私有会话总线: $DBUS_SESSION_BUS_ADDRESS" >&2

# 被 source 时只导出变量；直接执行时前台挂着
case "$0" in
    *private-bus.sh) wait $DBUS_PID ;;
esac
