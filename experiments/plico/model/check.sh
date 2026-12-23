#!/usr/bin/env bash
# Use the two working trees without changing either workspace's lockfile.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
tyle=$(cd "$here/../../.." && pwd)
plico=$(cd "${1:?pass the Plico checkout}" && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
cp "$here"/*.rs "$here"/*.tyl "$tmp/"
cd "$tmp"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$tyle/target/plico-model}"
cat >Cargo.toml <<TOML
[package]
name = "tyle-panel-check"
version = "0.0.0"
edition = "2024"
[[bin]]
name = "tyle-panel-check"
path = "main.rs"
[features]
preview = ["plico-tyle/compiler", "tyle/compiler"]
[dependencies]
plico-tyle = { path = "$plico/crates/plico-tyle", default-features = false, features = ["bytecode"] }
plico-tree = { path = "$plico/crates/plico-tree" }
plico-renderer = { path = "$plico/crates/plico-renderer" }
tyle = { path = "$tyle/crates/tyle", default-features = false, features = ["bytecode"] }
[build-dependencies]
plico-tyle = { path = "$plico/crates/plico-tyle", features = ["packages", "bytecode"] }
plico-tree = { path = "$plico/crates/plico-tree" }
tyle = { path = "$tyle/crates/tyle" }
[patch."https://github.com/SunDoge/tyle.git"]
tyle = { path = "$tyle/crates/tyle" }
tyle-build = { path = "$tyle/crates/build" }
tyle-compiler = { path = "$tyle/crates/compiler" }
TOML
cargo run --features preview
cargo tree --locked -e normal >deps
if grep -q 'tyle-compiler ' deps; then echo "Compiler in playback dependencies" >&2; exit 1; fi
cargo build --locked --message-format=json >artifacts
bin=$(python3 -c 'import json,sys;print(next(a["executable"] for a in map(json.loads,sys.stdin) if a.get("executable") and "bin" in a["target"]["kind"]))' <artifacts)
"$bin"
if command -v nm >/dev/null; then
  nm -C "$bin" >symbols
  grep -E 'HealthPage>?::matches' symbols >/dev/null
  if grep -E 'HealthPage>?::(__tyle_install_)?unused' symbols; then exit 1; fi
fi
echo 'Preview, bytecode-only playback and widget selection passed.'
