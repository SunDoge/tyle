#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

# Only the first corpus directory is writable. Keep examples and seeds intact.
run_target() {
    local target=$1 seeds=$2 max_len=$3
    local corpus="fuzz/corpus/$target"
    mkdir -p "$corpus"
    cargo +nightly fuzz run "$target" "$corpus" "$seeds" -- \
        -runs="${RUNS:-10000}" -seed="${SEED:-42}" -max_len="$max_len"
}

case "${1:-all}" in
    all) run_target compile examples 4096; run_target verify fuzz/seeds/verify 512 ;;
    compile) run_target compile examples 4096 ;;
    verify) run_target verify fuzz/seeds/verify 512 ;;
    *) echo "usage: $0 [all|compile|verify]" >&2; exit 2 ;;
esac
