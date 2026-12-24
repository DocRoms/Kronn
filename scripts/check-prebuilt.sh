#!/usr/bin/env bash
# KT-2640: short local checks on the same target. Even prebuilt tests can
# wait behind Clippy for Cargo's build lock. Keep both in the foreground
# and pass the nextest arguments through without changing the selection.
set -eu

if [ "$#" -eq 0 ]; then
    echo "Usage: scripts/check-prebuilt.sh <cargo nextest run arguments>" >&2
    exit 2
fi
cd "$(dirname "$0")/../backend"

tests=0
lint=0
cargo nextest run "$@" || tests=$?
cargo clippy --workspace --locked --all-targets -- -D warnings || lint=$?
if [ "$tests" -ne 0 ]; then exit "$tests"; fi
exit "$lint"
