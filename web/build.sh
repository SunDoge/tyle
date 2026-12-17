#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
version=$(sed -n 's/^wasm-bindgen = "=\(.*\)"$/\1/p' Cargo.toml)
if [[ $(wasm-bindgen --version) != "wasm-bindgen $version" ]]; then
    echo "Install wasm-bindgen-cli $version with cargo install --locked wasm-bindgen-cli --version $version" >&2
    exit 1
fi
export CARGO_TARGET_DIR="$PWD/target"
cargo build --locked --release --target wasm32-unknown-unknown
mkdir -p dist/runtime
wasm-bindgen --target web --out-dir dist/runtime --out-name core --no-typescript \
    target/wasm32-unknown-unknown/release/tyle_web.wasm
cp sdk/* dist/runtime/
cp ../LICENSE dist/runtime/
cp playground/* dist/
cp ../examples/{types,sum,build,validation,constants}.tyl dist/
