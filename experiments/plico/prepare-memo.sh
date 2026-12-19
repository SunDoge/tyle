#!/usr/bin/env bash
# Create an isolated Plico tree for the optional interactive-memo experiment.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
src=$(cd "${1:?usage: prepare-memo.sh PLICO_PATH}" && pwd)
dest=$(mktemp -d)
cp "$src/Cargo.toml" "$src/Cargo.lock" "$dest/"
cp -R "$src/crates" "$dest/"
for name in apps examples repos src; do
    if [[ -e "$src/$name" ]]; then ln -s "$src/$name" "$dest/$name"; fi
done
# Refuse to apply against mismatched source. Never patch the user's checkout.
(cd "$dest" && git apply "$here/memo-events.patch")
echo "$dest"
