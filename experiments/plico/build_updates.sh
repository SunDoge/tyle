#!/usr/bin/env bash
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
plico=$(cd "${1:?pass the Plico checkout}" && pwd)
tyle=$(cd "$here/../.." && pwd)
out=$(mktemp -d)
mkdir "$out/src"
cp "$here"/{updates.tyl,fetch.tyl,panel.rs,component_core.rs} "$out/src/"
cp "$here/updates.rs" "$out/src/main.rs"
cat > "$out/Cargo.toml" <<TOML
[workspace]
[package]
name = "tyle-updates"
version = "0.0.0"
edition = "2024"
[dependencies]
plico-tree = { path = "$plico/crates/plico-tree" }
plico-desktop = { path = "$plico/crates/plico-desktop", features = ["profiling"] }
tyle = { path = "$tyle/crates/tyle" }
tokio = { version = "1", features = ["rt-multi-thread","time","net"] }
reqwest = { version = "0.12", default-features = false, features = ["rustls-tls"] }
[dev-dependencies]
plico-renderer = { path = "$plico/crates/plico-renderer" }
TOML
cd "$out"
target=${PLICO_TARGET_DIR:-"$out/target"}
cargo test --release --target-dir "$target" >&2
cargo build --release --target-dir "$target" >&2
echo "$target/release/tyle-updates"
