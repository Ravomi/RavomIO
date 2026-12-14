#!/usr/bin/env bash
# Cross-link only; never opens a serial port.
set -euo pipefail
mio=$(realpath "${1:-target/debug/mio}")
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
export CARGO_TARGET_DIR="$root/target"
cd "$root"
"$mio" new dashboard --ui
cd dashboard
cp Cargo.toml ../base
for pair in '1.0.0 0.4.0' '1.3.0 0.7.0'; do
    read -r hal boot <<< "$pair"
    for output in jtag-serial uart; do
        echo "HAL=$hal boot=$boot output=$output"
        sed -e "s/=1\.0\.0/=$hal/" -e "s/\"0\.4\"/\"=$boot\"/" -e "s/jtag-serial/$output/" ../base > Cargo.toml
        grep -Fq "version = \"=$hal\"" Cargo.toml
        grep -Fq "version = \"=$boot\"" Cargo.toml
        grep -Fq "\"$output\"" Cargo.toml
        image=$("$mio" b --release)
        test -s "$image"
    done
done
