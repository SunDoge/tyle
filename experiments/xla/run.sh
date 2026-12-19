#!/usr/bin/env bash
set -euo pipefail
: "${RXLA_DIR:?set RXLA_DIR to a local RXLA checkout}"
: "${PJRT_PLUGIN_PATH:?set PJRT_PLUGIN_PATH to a trusted PJRT library}"
base=$(cd "$(dirname "$0")/../.." && pwd)
host="$base/target/xla-host"
mkdir -p "$host"
cat > "$host/Cargo.toml" <<TOML
[workspace]
[package]
name = "tyle-xla-host"
version = "0.0.0"
edition = "2024"
[[bin]]
name = "tyle-xla-host"
path = "$base/experiments/xla/main.rs"
[dependencies]
tyle = { path = "$base/crates/tyle", features = ["jit-xla"] }
rxla-pjrt = { path = "$(realpath "$RXLA_DIR")/crates/rxla-pjrt" }
prost = "0.14"
rxla-xla-proto = { path = "$(realpath "$RXLA_DIR")/crates/rxla-xla-proto" }
TOML
cargo run --manifest-path "$host/Cargo.toml"
