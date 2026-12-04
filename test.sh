cd ~/workspace/mojia
rm -rf /tmp/shots && mkdir -p /tmp/shots
MOJIA_SNAPSHOT=/tmp/shots MOJIA_SNAPSHOT_EVERY=250 scripts/drm-session.sh --command gnome-calculator
