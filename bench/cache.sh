#!/usr/bin/env bash
# Local experiments only. No device access or global Cargo config changes.
set -euo pipefail
mio=$(realpath "${1:-target/debug/mio}")
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
# esp-bootloader-esp-idf embeds wall time unless this input is fixed.
export SOURCE_DATE_EPOCH=1700000000
export CARGO_NET_OFFLINE=true CARGO_TARGET_DIR="$root/shared"
cd "$root"
mkdir a b store
for p in a b; do "$mio" new "$p/dashboard" --ui; done
build() {
    local image digest
    image=$("$mio" b --release)
    digest=$(sha256sum "$image" | cut -d' ' -f1)
    if [[ -f $root/store/$digest ]]; then
        cmp "$image" "$root/store/$digest"
    else
        cp "$image" "$root/store/$digest"
    fi
    echo "$digest"
}
cd a/dashboard
first=$(build)
cp Cargo.lock ../../b/dashboard/
cd ../../b/dashboard
second=$(build)
echo "first=$first second=$second"
[[ $first == "$second" ]]
# Change an observable string in the temporary copy only.
printf '\n' >>src/main.rs
perl -pi -e 's/Progress:/Edited:/' src/main.rs
edited=$(build)
[[ $edited != "$first" ]]
clean=$(CARGO_TARGET_DIR="$root/clean" build)
echo "edited=$edited clean=$clean"
[[ $edited == "$clean" ]]
