#!/bin/bash
# Build clam-dialog, the blocking dialog client.
#
# The default build is a fully static aarch64 musl binary for the device,
# staged in build/shell-runtime. The library half is linked by the applets
# and the shell; it has no C dependencies.
#
# Usage:
#   ./build.sh [--debug|--release] [--host] [--test]
set -euo pipefail

HERE="$(cd "$(dirname "$0")" || exit; pwd)"
REPO="$(cd "$HERE/../.." || exit; pwd)"
STAGE="$REPO/build/shell-runtime"
STRIP="$REPO/output/clam-rgds-plus/host/bin/aarch64-linux-strip"

PROFILE=release
PROFILE_FLAG=--release
TARGET=aarch64-unknown-linux-musl
TARGET_FLAG="--target $TARGET"
RUN_TESTS=0
HOST=0
for arg in "$@"; do
	case "$arg" in
		--debug)   PROFILE=debug; PROFILE_FLAG= ;;
		--release) PROFILE=release; PROFILE_FLAG=--release ;;
		--host)    HOST=1; TARGET=""; TARGET_FLAG="" ;;
		--test)    RUN_TESTS=1 ;;
		*) echo "unknown option: $arg" >&2; exit 2 ;;
	esac
done

cd "$HERE"
if [ -n "$TARGET" ]; then
	export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld
fi

if [ "$RUN_TESTS" -eq 1 ]; then
	echo "running host tests"
	cargo test
fi

echo "building clam-dialog ($PROFILE, ${TARGET:-host})"
# shellcheck disable=SC2086
cargo build $TARGET_FLAG $PROFILE_FLAG

BIN="$HERE/target/${TARGET:+$TARGET/}$PROFILE/clam-dialog"
[ -x "$BIN" ] || { echo "no clam-dialog binary at $BIN" >&2; exit 1; }

if [ "$HOST" = 0 ]; then
	mkdir -p "$STAGE"
	cp -a "$BIN" "$STAGE/clam-dialog"
	if [ "$PROFILE" = release ] && [ -x "$STRIP" ]; then
		"$STRIP" "$STAGE/clam-dialog"
	fi
	echo "staged: $STAGE/clam-dialog"
fi

echo
echo "built: $BIN"
