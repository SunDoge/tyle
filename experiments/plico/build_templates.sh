#!/usr/bin/env bash
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
plico=$(cd "${1:?pass the Plico checkout}" && pwd)
tyle=$(cd "$here/../.." && pwd)
out=$(mktemp -d)
mkdir "$out/src"
cp "$here"/{template.rs,template.tyl,template_signal.tyl,component.rs,component_core.rs,component.tyl} "$out/src/"
cp "$here/template_window.rs" "$out/src/main.rs"
cat > "$out/Cargo.toml" <<TOML
[workspace]
[package]
name = "tyle-window-probe"
version = "0.0.0"
edition = "2024"
[dependencies]
plico-tree = { path = "$plico/crates/plico-tree" }
plico-desktop = { path = "$plico/crates/plico-desktop", features = ["profiling"] }
tracing-subscriber = "0.3"
tyle = { path = "$tyle/crates/tyle", features = ["signals"] }
TOML
cd "$out"
target=${PLICO_TARGET_DIR:-"$out/target"}
cargo test --target-dir "$target" --release >&2
cargo build --target-dir "$target" --release >&2
echo "$target/release/tyle-window-probe"
