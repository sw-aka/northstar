#!/bin/sh
set -eu
ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
export CARGO_HOME="${NORTHSTAR_CARGO_HOME:-$ROOT/.build/cargo}"
export CARGO_TARGET_DIR="$ROOT/.build/transfer"
# Keep the standalone helper compatible with the app's minimum macOS version.
export MACOSX_DEPLOYMENT_TARGET=15.0
case "${1:-release}" in
    release) cargo +stable build --locked --release --manifest-path "$ROOT/Transfer/Cargo.toml" ;;
    debug) cargo +stable build --locked --manifest-path "$ROOT/Transfer/Cargo.toml" ;;
    test-build) cargo +stable test --no-run --locked --manifest-path "$ROOT/Transfer/Cargo.toml" ;;
    *) echo 'Use release, debug or test-build; run tests only in a disposable macOS virtual machine' >&2; exit 2 ;;
esac
