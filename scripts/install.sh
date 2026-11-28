#!/usr/bin/env bash
# Install mozi for the current user's system.
#
#   ./scripts/install.sh [path/to/dict.yaml]
#
# Needs sudo only for the file copies. The dictionary is deployed as the
# invoking user so it lands in ~/.local/share/mozi.
set -euo pipefail

PREFIX="${PREFIX:-/usr/local}"
BINDIR="$PREFIX/bin"
COMPONENT_DIR="/usr/share/ibus/component"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"

if [[ ! -x "$ROOT/target/release/mozi-engine" ]]; then
    echo "==> building release binaries"
    (cd "$ROOT" && cargo build --release)
fi

echo "==> installing binaries to $BINDIR"
sudo install -Dm755 "$ROOT/target/release/mozi-engine" "$BINDIR/mozi-engine"
sudo install -Dm755 "$ROOT/target/release/mozi-cli" "$BINDIR/mozi-cli"
sudo install -Dm755 "$ROOT/target/release/mozi-settings" "$BINDIR/mozi-settings"

echo "==> installing IBus component to $COMPONENT_DIR"
# ibus-daemon spawns <exec> without PATH lookup, so the path must be absolute.
sed "s#/usr/local/bin#$BINDIR#g" "$ROOT/data/mozi.xml" \
    | sudo tee "$COMPONENT_DIR/mozi.xml" >/dev/null
sudo chmod 644 "$COMPONENT_DIR/mozi.xml"

echo "==> removing leftovers from the old \"yunshu\" name"
for old in "$BINDIR/yunshu-engine" "$BINDIR/yunshu-cli" "$BINDIR/yunshu-settings" \
           "$COMPONENT_DIR/yunshu.xml"; do
    if [[ -e "$old" ]]; then
        sudo rm -f "$old"
        echo "    removed $old"
    fi
done

echo "==> deploying dictionary (as $USER)"
DATA_DIR="$("$ROOT/target/release/mozi-cli" path)"
if [[ $# -ge 1 ]]; then
    "$ROOT/target/release/mozi-cli" deploy --dict "$1"
elif [[ -f "$DATA_DIR/dicts/rime_ice.dict.yaml" ]]; then
    # Don't downgrade an existing full dictionary to the bundled mini one.
    echo "    using $DATA_DIR/dicts/rime_ice.dict.yaml"
    "$ROOT/target/release/mozi-cli" deploy
else
    "$ROOT/target/release/mozi-cli" deploy --mini
    cat <<'HINT'
NOTE: the bundled mini dictionary only has ~34 entries, just enough to smoke
      test. For real use deploy rime-ice:
        ./scripts/install.sh path/to/rime_ice.dict.yaml
HINT
fi

echo "==> restarting ibus"
ibus restart 2>/dev/null || pkill -x ibus-daemon || true

cat <<'TEXT'

Installed.

Next:
  GNOME Settings → Keyboard → Input Sources → add "Chinese (墨子输入法)"
  (remove the old "云书拼音" entry if you had it)
  or:  ibus engine mozi
  verify with:  mozi-cli selftest
TEXT
