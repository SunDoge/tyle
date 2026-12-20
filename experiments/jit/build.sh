#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
out=$PWD/target/compare
mkdir -p "$out"
rev=658989e5a686c2983fc47bbf28c20a4733aef232
luau=${LUAU_DIR:-$out/luau}
if [[ ! -d "$luau/.git" ]]; then
    git init "$luau"
    git -C "$luau" fetch --depth=1 https://github.com/luau-lang/luau.git "$rev"
    git -C "$luau" checkout --detach FETCH_HEAD
fi
test "$(git -C "$luau" rev-parse HEAD)" = "$rev"
cmake -S "$luau" -B "$luau/build" -G Ninja -DCMAKE_BUILD_TYPE=Release -DLUAU_BUILD_TESTS=OFF -DLUAU_BUILD_CLI=OFF
cmake --build "$luau/build" --target Luau.CodeGen Luau.Compiler Luau.VM -j 8
cxx=(-std=c++17 -O3 -DNDEBUG -ffunction-sections -fdata-sections -Wl,--gc-sections -s)
for p in VM Ast Compiler Bytecode CodeGen Common; do cxx+=("-I$luau/$p/include"); done
libs=(-L"$luau/build" -lLuau.Compiler -lLuau.Ast -lLuau.VM -lLuau.Bytecode -lLuau.Common)
g++ "${cxx[@]}" -DNATIVE luau.cpp -lLuau.CodeGen "${libs[@]}" -o "$out/native"
g++ "${cxx[@]}" luau.cpp "${libs[@]}" -o "$out/luau-vm"
rustc --edition 2024 -O -C overflow-checks=yes -C strip=symbols rust.rs -o "$out/rust"
for mode in vm jit; do
    features=()
    if [[ $mode == jit ]]; then features+=(--features jit); fi
    cargo build --release --locked --target-dir target --example timing "${features[@]}"
    cp target/release/examples/timing "$out/$mode"
done
