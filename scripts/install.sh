#!/usr/bin/env bash
# Install yunshu for the current user's system.
#
#   ./scripts/install.sh [path/to/dict.yaml]
#
# Needs sudo only for the file copies. The dictionary is deployed as the
# invoking user so it lands in ~/.local/share/yunshu.
set -euo pipefail

PREFIX="${PREFIX:-/usr/local}"
BINDIR="$PREFIX/bin"
COMPONENT_DIR="/usr/share/ibus/component"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"

if [[ ! -x "$ROOT/target/release/yunshu-engine" ]]; then
    echo "==> building release binaries"
    (cd "$ROOT" && cargo build --release)
fi

echo "==> installing binaries to $BINDIR"
sudo install -Dm755 "$ROOT/target/release/yunshu-engine" "$BINDIR/yunshu-engine"
sudo install -Dm755 "$ROOT/target/release/yunshu-cli" "$BINDIR/yunshu-cli"
sudo install -Dm755 "$ROOT/target/release/yunshu-settings" "$BINDIR/yunshu-settings"

echo "==> installing IBus component to $COMPONENT_DIR"
# ibus-daemon spawns <exec> without PATH lookup, so the path must be absolute.
sed "s#/usr/local/bin#$BINDIR#g" "$ROOT/data/yunshu.xml" \
    | sudo tee "$COMPONENT_DIR/yunshu.xml" >/dev/null
sudo chmod 644 "$COMPONENT_DIR/yunshu.xml"

echo "==> deploying dictionary (as $USER)"
DATA_DIR="$("$ROOT/target/release/yunshu-cli" path)"
if [[ $# -ge 1 ]]; then
    "$ROOT/target/release/yunshu-cli" deploy --dict "$1"
elif [[ -f "$DATA_DIR/dicts/rime_ice.dict.yaml" ]]; then
    # Don't downgrade an existing full dictionary to the bundled mini one.
    echo "    using $DATA_DIR/dicts/rime_ice.dict.yaml"
    "$ROOT/target/release/yunshu-cli" deploy
else
    "$ROOT/target/release/yunshu-cli" deploy --mini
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
  GNOME Settings → Keyboard → Input Sources → add "Chinese (云书拼音)"
  or:  ibus engine yunshu
  verify with:  yunshu-cli selftest
TEXT
