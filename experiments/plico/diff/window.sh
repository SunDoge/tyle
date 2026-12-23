#!/usr/bin/env bash
set -euo pipefail
source "$(dirname "$0")/../probe-build.sh" "${1:?pass the Plico checkout}" "${TMPDIR:-/tmp}"
sed -i 's/^desktop=\[\]/desktop=["dep:plico-desktop"]/' Cargo.toml
echo "plico-desktop={path=\"$plico/crates/plico-desktop\",optional=true}" >>Cargo.toml
echo 'fn main(){plico_tyle::probe::window()}' >src/main.rs
cat >>Cargo.toml <<'TOML'
[[bin]]
name="health-window"
path="src/main.rs"
TOML
cargo run --bin health-window --release --features desktop
