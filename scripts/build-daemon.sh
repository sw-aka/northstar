#!/bin/sh
set -eu
if [ "${1:-release}" = test ] && [ "$(/usr/sbin/sysctl -n hw.model 2>/dev/null || true)" != "VirtualMac2,1" ]; then
    echo 'Runtime tests change routes and firewall rules: run them only in a disposable macOS virtual machine, and use test-build elsewhere.' >&2
    exit 2
fi
ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
export CARGO_HOME="${NORTHSTAR_CARGO_HOME:-$ROOT/.build/cargo}"
export CARGO_TARGET_DIR="$ROOT/.build/rust"
mkdir -p "$ROOT/.build"
if command -v protoc >/dev/null 2>&1; then
    PROTOC=$(command -v protoc)
else
    # Its own target directory, so CI can cache it apart from the service.
    BOOTSTRAP_OUTPUT=$(CARGO_TARGET_DIR="$ROOT/.build/protoc-bootstrap" cargo +stable run --quiet --locked --manifest-path "$ROOT/BuildSupport/protoc-bootstrap/Cargo.toml")
    PROTOC=$(printf '%s\n' "$BOOTSTRAP_OUTPUT" | sed -n '1p')
fi
export PROTOC
case "${1:-release}" in
    release) cargo +stable build --locked --release --manifest-path "$ROOT/Daemon/Cargo.toml" ;;
    debug) cargo +stable build --locked --manifest-path "$ROOT/Daemon/Cargo.toml" ;;
    test-build) cargo +stable test --no-run --locked --manifest-path "$ROOT/Daemon/Cargo.toml" ;;
    test) cargo +stable test --locked --manifest-path "$ROOT/Daemon/Cargo.toml" ;;
    *) echo 'Use release, debug, test-build, or test' >&2; exit 2 ;;
esac
