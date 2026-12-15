#!/usr/bin/env bash
# Live Linux Desktop Simulator + Optional STM32C532 Hardware-in-the-Loop Hot-Reload Runner.
#
# Usage:
#   bash crates/host/scripts/hot_reload.sh [serial-port]

set -euo pipefail
cd "$(dirname "$0")/../../.."

SERIAL_ARG=()
if [[ $# -ge 1 && -e "$1" ]]; then
    SERIAL_ARG=(--sync-serial "$1")
fi

snapshot_sources() {
    find Cargo.toml crates/{host,ui,hal}/{Cargo.toml,src} crates/host/examples/simulator.rs \
        -type f -printf '%T@:%p\n' | sort | sha256sum
}

LAST_HASH=""
SIM_PID=""

cleanup() {
    if [[ -n "$SIM_PID" ]] && kill -0 "$SIM_PID" 2>/dev/null; then
        kill "$SIM_PID" 2>/dev/null || true
    fi
}
trap cleanup EXIT
trap 'exit 0' INT TERM

echo "[hot-reload] Edit crates/host/examples/live_ui.cfg or Rust sources in host, ui and hal."

while true; do
    CUR_HASH="$(snapshot_sources)"
    if [[ "$CUR_HASH" != "$LAST_HASH" ]]; then
        if cargo build --target-dir target --release -p ravomio-host --example simulator; then
            cleanup
            ./target/release/examples/simulator "${SERIAL_ARG[@]}" &
            SIM_PID=$!
            LAST_HASH="$CUR_HASH"
        fi
    fi
    if [[ -n "$SIM_PID" ]] && ! kill -0 "$SIM_PID" 2>/dev/null; then
        echo "[hot-reload] Simulator window closed by user."
        exit 0
    fi
    sleep 0.4
done
