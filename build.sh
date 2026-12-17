#!/bin/bash
# Build the aarch64 ClamOS Bluesky bundle and release tarball.
#
# The applet links ClamOS's shared Skia library and is built against the
# Buildroot cross sysroot from a ClamOS checkout. Set CLAMOS_DIR if the checkout
# is not ../ClamOS.
set -euo pipefail

HERE="$(cd "$(dirname "$0")" || exit; pwd)"
CLAMOS_DIR="${CLAMOS_DIR:-$HERE/../ClamOS}"
[ -d "$CLAMOS_DIR/.git" ] || [ -f "$CLAMOS_DIR/AGENTS.md" ] || {
	echo "no ClamOS checkout at $CLAMOS_DIR (set CLAMOS_DIR)" >&2
	exit 1
}
CLAMOS_DIR="$(cd "$CLAMOS_DIR" && pwd)"

"$CLAMOS_DIR/ui/skia/build.sh"
# shellcheck source=/dev/null
source "$CLAMOS_DIR/tools/build/buildroot-cross-env.sh"
export CLAMOS_SKIA_SHARED_DIR="$CLAMOS_DIR/build/shell-runtime/skia"
export CARGO_TARGET_DIR="$HERE/target-buildroot"

cd "$HERE"
cargo build --target "$TARGET" --release

BIN="$CARGO_TARGET_DIR/$TARGET/release/clam-bluesky"
[ -x "$BIN" ] || { echo "no binary at $BIN" >&2; exit 1; }
STRIP="$CLAMOS_DIR/output/clam-rgds-plus/host/bin/aarch64-linux-strip"
DIST="$HERE/dist/Bluesky"
rm -rf "$DIST" "$HERE/dist/Bluesky.tar.gz"
mkdir -p "$DIST"
cp -a "$BIN" "$DIST/clam-bluesky"
if [ -x "$STRIP" ]; then
	"$STRIP" "$DIST/clam-bluesky"
fi
cp -a .directory bluesky.svg bluesky.slint ui/common/ui/segmented-navigation.slint "$DIST/"
cp -a icons assets "$DIST/"
tar -czf "$HERE/dist/Bluesky.tar.gz" -C "$DIST" .
echo "built: $HERE/dist/Bluesky.tar.gz"
md5sum "$HERE/dist/Bluesky.tar.gz"
