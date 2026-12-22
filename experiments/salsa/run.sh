#!/usr/bin/env bash
# Linux / GNU time + binutils. Optionally run under taskset.
set -euo pipefail
cd "$(dirname "$0")"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
for build in base salsa; do
    flags=()
    if [[ "$build" == salsa ]]; then flags+=(--features incremental); fi
    cargo build --release --locked "${flags[@]}"
    strip -o "$tmp/$build" "${CARGO_TARGET_DIR:-target}/release/tyle-salsa-experiment"
    echo "$build stripped bytes $(stat -c %s "$tmp/$build")" >&2
done
echo functions,mode,entries,cold_us,local_us,signature_us,dependency_body_us,repeat_us,peak_kib
for shape in 10:10 100:100 500:500 1000:250 1000:10; do
    n=${shape%:*}
    width=${shape#*:}
    for mode in current manual coarse fine split; do
        bin="$tmp/salsa"
        if [[ "$mode" == current || "$mode" == manual ]]; then bin="$tmp/base"; fi
        "$bin" "$mode" "$n" "$width" validate
        row=$(/usr/bin/time -o "$tmp/rss" -f %M "$bin" "$mode" "$n" "$width")
        echo "$n,$row,$(cat "$tmp/rss")"
    done
done
