#!/usr/bin/env bash
# Compile against a local Plico checkout without changing either workspace.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
plico=$(cd "${2:?usage: build.sh settings|updates|templates|reactive|live PLICO_PATH}" && pwd)
tyle=$(cd "$here/../.." && pwd)
case "$1" in
    settings|updates) source=$1; name=tyle-$1 ;;
    live) source=panel; name=tyle-live-probe ;;
    reactive) source=panel; name=tyle-panel-probe ;;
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
[features]
window-probe = []
interactive-memo = []
live = ["window-probe", "interactive-memo"]
[dependencies]
plico-tree = { path = "$plico/crates/plico-tree" }
plico-desktop = { path = "$plico/crates/plico-desktop", features = ["profiling"] }
tyle = { path = "$tyle/crates/tyle", features = ["signals"] }
TOML
case "$1" in
    settings) echo 'tempfile = "3"' ;;
    reactive|templates) echo 'tracing-subscriber = "0.3"' ;;
    updates|live) cat <<TOML
tracing-subscriber = "0.3"
tokio = { version = "1", features = ["rt-multi-thread","time","net"] }
reqwest = { version = "0.12", default-features = false, features = ["rustls-tls"] }
[dev-dependencies]
plico-renderer = { path = "$plico/crates/plico-renderer" }
TOML
        ;;
esac >> "$out/Cargo.toml"
target=${PLICO_TARGET_DIR:-"$out/target"}
features=()
if [[ $1 == live ]]; then features=(--features live); fi
if [[ $1 == reactive ]]; then features=(--features window-probe); fi
if [[ ${PLICO_MEMO:-0} == 1 ]]; then features+=(--features interactive-memo); fi
cargo test "${features[@]}" --manifest-path "$out/Cargo.toml" --release --target-dir "$target" >&2
cargo build "${features[@]}" --manifest-path "$out/Cargo.toml" --release --target-dir "$target" >&2
echo "$target/release/$name"
