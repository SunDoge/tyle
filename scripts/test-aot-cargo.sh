#!/usr/bin/env bash
# An rlib consumer must link and rebuild without a Tyle CLI or extra link flags.
set -euo pipefail
cd "$(dirname "$0")/.."
root=$PWD
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
unset TYLE TYLE_TARGET
export CARGO_TARGET_DIR="$work/target"
mkdir -p "$work"/{app/src,rules/src,rules/ui/model}
cd "$work"
cat >Cargo.toml <<'TOML'
[workspace]
members = ["app", "rules", "left", "right"]
resolver = "3"
TOML
cat >app/Cargo.toml <<'TOML'
[package]
name="consumer"
version="0.1.0"
edition="2024"
[dependencies]
rules={path="../rules"}
left={path="../left"}
right={path="../right"}
TOML
cat >rules/Cargo.toml <<TOML
[package]
name="rules"
version="0.1.0"
edition="2024"
[build-dependencies]
tyle-build={path="$root/crates/build"}
TOML
# Two dependencies can own independent C state behind identical Tyle APIs.
for pkg in left right; do
    mkdir -p "$pkg/src"
    sed "s/name=\"rules\"/name=\"$pkg\"/" rules/Cargo.toml >"$pkg/Cargo.toml"
    cat >"$pkg/build.rs" <<'RS'
fn main() -> std::io::Result<()> {
    tyle_build::Builder::new("counter").ffi("bindings.toml").compile("counter.tyl")
}
RS
    echo 'headers=["counter.h"]
[imports]
next="counter_next"' >"$pkg/bindings.toml"
    echo '#include <stdint.h>
static int64_t counter_next(void) { static int64_t n; return ++n; }' >"$pkg/counter.h"
    echo 'import fn next()->i64; pub fn step()->i64 { next() }' >"$pkg/counter.tyl"
    echo 'mod counter { include!(concat!(env!("OUT_DIR"), "/counter.rs")); }
pub fn step()->i64 { counter::step().unwrap() }' >"$pkg/src/lib.rs"
done
cat >rules/build.rs <<'RS'
use std::io::Write;
fn main() -> std::io::Result<()> {
    writeln!(std::fs::OpenOptions::new().create(true).append(true).open("../runs")?, "build")?;
    tyle_build::Builder::new("ui").fuel(500).export("calculate").compile("ui")?;
    tyle_build::Builder::new("extra").ffi("native code/bindings.toml").compile("extra.tyl")
}
RS
cat >rules/src/lib.rs <<'RS'
mod ui { include!(concat!(env!("OUT_DIR"), "/ui.rs")); }
mod extra { include!(concat!(env!("OUT_DIR"), "/extra.rs")); }
pub fn value()->i64 { ui::calculate().unwrap()+extra::offset().unwrap() }
RS
echo 'fn main(){
    assert_eq!([left::step(),right::step(),left::step()], [1,1,2]);
    println!("{}",rules::value());
}' >app/src/main.rs
native="rules/native code"
mkdir "$native"
cat >"$native/bindings.toml" <<'TOML'
headers=["add.h"]
sources=["native.c"]
[imports]
adjust="native_adjust"
TOML
echo '#define AMOUNT 0' >"$native/amount.h"
echo '#include <stdint.h>
int64_t native_adjust(int64_t);' >"$native/add.h"
echo '#include "add.h"
#include "amount.h"
int64_t native_adjust(int64_t n){ return n + AMOUNT; }' >"$native/native.c"
echo 'import fn adjust(n:i64)->i64; pub fn offset()->i64 {adjust(2)}' >rules/extra.tyl
printf '[package]\nname="example/ui"\n' >rules/ui/tyle.toml
echo 'import "local/model"; pub fn calculate()->i64 {model::read()}' >rules/ui/lib.tyl
echo 'pub fn read()->i64 {40}' >rules/ui/model/value.tyl
run() {
    local result
    result=$(cargo run -q --offline -p consumer)
    [[ "$result" == "$1" && $(wc -l <runs) -eq $2 ]] ||
        { echo "unexpected result $result or build count $(wc -l <runs)" >&2; exit 1; }
}
run 42 1
run 42 1
echo 'pub fn read()->i64 {41}' >rules/ui/model/value.tyl
run 43 2
echo 'import fn adjust(n:i64)->i64; pub fn offset()->i64 {adjust(4)}' >rules/extra.tyl
run 45 3
echo 'pub fn read()->i64 {missing}' >rules/ui/model/value.tyl
if cargo build --offline -p consumer >log 2>&1; then
    echo "invalid source reused a stale build" >&2
    exit 1
fi
grep -E 'model/value.tyl:1:[0-9]+: E[0-9]+' log
echo 'pub fn read()->i64 {answer()}' >rules/ui/model/value.tyl
echo 'fn answer()->i64 {44}' >rules/ui/model/answer.tyl
run 48 5
echo '#define AMOUNT 1' >"$native/amount.h"
run 49 6
echo '#include "add.h"
#include "amount.h"
int64_t native_adjust(int64_t n){ return n + AMOUNT + 2; }' >"$native/native.c"
run 51 7
run 51 7
echo '# update' >>"$native/bindings.toml"
run 51 8
echo 'Cargo transitive linking, rebuilds, diagnostics and recovery passed'
