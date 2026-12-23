#!/usr/bin/env bash
# Exercise private declaration/commit hooks in an isolated copy of plico-tyle.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
tyle=$(cd "$here/../../.." && pwd)
plico=$(cd "${1:?pass the Plico checkout}" && pwd)
mkdir -p "${2:?pass a results directory}"
out=$(cd "$2" && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
cd "$tmp"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$tyle/target/plico-yield}"
cp -r "$plico/crates/plico-tyle/src" .
cp "$here/probe.rs" "$here/health.tyl" src/
if [[ -f "$here/exchange.tyl" ]]; then cp "$here/exchange.tyl" src/; fi
if [[ -f "$here/surface.rs" ]]; then
    cp "$here/element.tyl" src/
    cp "$here/surface.rs" src/content/
    echo "pub(crate) mod surface;" >>src/content.rs
    cat "$here/leaf.rs" >>src/native.rs
fi
if [[ -f "$here/patch.rs" ]]; then
    cat "$here/patch.rs" >>src/content.rs
fi
echo 'pub mod probe;' >> src/lib.rs
echo 'fn main(){plico_tyle::probe::run()}' >src/main.rs
cat >Cargo.toml <<TOML
[package]
name="plico-tyle"
version="0.0.0"
edition="2024"
[features]
default=["compiler"]
compiler=[]
memory=["dep:stats_alloc"]
bytecode=[]
packages=[]
desktop=[]
watch=[]
[dependencies]
tyle={path="$tyle/crates/tyle"}
tyle-compiler={path="$tyle/crates/compiler"}
plico={path="$plico/crates/plico"}
plico-tree={path="$plico/crates/plico-tree"}
plico-macros={path="$plico/crates/plico-macros",features=["tyle-properties"]}
snafu="0.9"
stats_alloc={version="0.1.10",optional=true}
TOML
run_probe() {
    if [[ -n ${CPU:-} ]]; then
        taskset -c "$CPU" "$CARGO_TARGET_DIR/release/plico-tyle"
    else
        "$CARGO_TARGET_DIR/release/plico-tyle"
    fi
}
