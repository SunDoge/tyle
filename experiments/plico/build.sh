#!/usr/bin/env bash
# Compile against a local Plico checkout without changing either workspace.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
plico=$(cd "${2:?usage: build.sh settings|updates|templates PLICO_PATH}" && pwd)
tyle=$(cd "$here/../.." && pwd)
case "$1" in
    settings|updates) source=$1; name=tyle-$1 ;;
    templates) source=template_window; name=tyle-window-probe ;;
    *) echo "unknown example: $1" >&2; exit 2 ;;
esac
out=$(mktemp -d)
cat > "$out/Cargo.toml" <<TOML
[workspace]
[package]
name = "$name"
version = "0.0.0"
edition = "2024"
[[bin]]
name = "$name"
path = "$here/$source.rs"
[dependencies]
plico-tree = { path = "$plico/crates/plico-tree" }
plico-desktop = { path = "$plico/crates/plico-desktop", features = ["profiling"] }
tyle = { path = "$tyle/crates/tyle" }
TOML
case "$1" in
    settings) echo 'tempfile = "3"' ;;
    templates) echo 'tracing-subscriber = "0.3"'
        echo '[features]'
        echo 'default = ["tyle/signals"]' ;;
    updates) cat <<TOML
tokio = { version = "1", features = ["rt-multi-thread","time","net"] }
reqwest = { version = "0.12", default-features = false, features = ["rustls-tls"] }
[dev-dependencies]
plico-renderer = { path = "$plico/crates/plico-renderer" }
TOML
        ;;
esac >> "$out/Cargo.toml"
target=${PLICO_TARGET_DIR:-"$out/target"}
cargo test --manifest-path "$out/Cargo.toml" --release --target-dir "$target" >&2
cargo build --manifest-path "$out/Cargo.toml" --release --target-dir "$target" >&2
echo "$target/release/$name"
