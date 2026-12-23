#!/usr/bin/env bash
# Build local candidates only. No tag, upload, dependency fetch or signing.
set -euo pipefail
cd "$(dirname "$0")/.."
export LC_ALL=C
host=$(rustc -vV | awk '/^host: / {print $2}')
version=$(awk '/^version = / {gsub(/"/,"",$3); print $3; exit}' Cargo.toml)
name=tyle-${version:?}
out="$PWD/target/dist"
mkdir -p "$out"
stage=$(mktemp -d "$out/work.XXXXXXXX")
trap 'python3 -c "import shutil,sys; shutil.rmtree(sys.argv[1])" "$stage"' EXIT
src="$name-source"
bin="$name-$host"
archive() {
    tar --sort=name --mtime=@0 --owner=0 --group=0 --numeric-owner --mode='u+rwX,go+rX,go-w' \
        -C "$stage" -cf - "$1" | gzip -n > "$stage/$1.tar.gz"
}
mkdir "$stage/$src"
cp LICENSE release-plz.toml BUILD.ts WORKSPACE.ts anvix.lock "$stage/$src/"
cp --parents -t "$stage/$src" website/{BUILD.ts,README.md,package.json,bun.lock} website/src/*.{js,css}
# Only include project sources. Omit generated targets, local caches and fuzz runs.
find Cargo.toml Cargo.lock .gitignore ./*.md docs crates gui web scripts examples experiments \
    fuzz/Cargo.toml fuzz/Cargo.lock fuzz/.gitignore fuzz/fuzz_targets fuzz/seeds \
    \( -name target -o -name node_modules -o -path web/dist -o -name .tyle-cache -o -name .git \) -prune -o \
    -type f \( -name '*.rs' -o -name '*.tyl' -o -name '*.toml' -o -name '*.lock' -o -name '*.md' \
    -o -name '*.png' -o -name '*.sh' -o -name '*.py' -o -name '*.cpp' -o -name '*.c' -o -name '*.h' -o -name '*.inc' -o -name '*.rs.in' \
    -o -path 'web/playground/*' -o -path 'web/sdk/*' -o -path 'web/tests/*' \
    -o -path 'experiments/jit/workloads/*.luau' -o -path 'experiments/jit/results*.txt' \
    -o -path 'experiments/plico/*.csv' -o -path 'experiments/plico/memo-events.patch' \
    -o -path 'experiments/plico/feed/latest.json' -o -name .gitignore -o -path 'fuzz/seeds/*' \) -print0 | xargs -0 cp --parents -t "$stage/$src"
archive "$src"
mkdir "$stage/check"
tar -xzf "$stage/$src.tar.gz" -C "$stage/check"
(
    cd "$stage/check/$src"
    # Archive timestamps are normalized, so a shared target can reuse stale crates.
    export CARGO_TARGET_DIR="$stage/build"
    cargo build --offline --locked --release --target "$host" -p tyle-cli
    mkdir "$stage/$bin"
    strip -o "$stage/$bin/tyle" "$CARGO_TARGET_DIR/$host/release/tyle"
    # Exercise both generated languages from the archive, after copying the default CLI.
    cargo build --offline --locked --release --target "$host" -p tyle-cli --features aot
    "$CARGO_TARGET_DIR/$host/release/tyle" aot examples/rule.tyl --rust-out "$stage/rule.rs" > "$stage/rule.c"
    cc -std=c11 -ffp-contract=off -c "$stage/rule.c" -o "$stage/rule.o"
    OUT_DIR="$stage" rustc --edition=2024 examples/aot-rule.rs -C link-arg="$stage/rule.o" -o "$stage/rule"
    test "$("$stage/rule")" = "compile sdk/include/input.cpp"
    cp -r LICENSE examples "$stage/$bin/"
    mkdir "$stage/$bin/docs"
    cp docs/LANGUAGE.md docs/TOOLING.md docs/MODULES.md docs/RELEASE.md "$stage/$bin/docs/"
)
(
    cd "$stage/$bin"
    test "$(./tyle --version)" = "tyle $version"
    ./tyle check examples/types.tyl
    test "$(./tyle run examples/types.tyl)" = true
    test "$(./tyle run examples/constants.tyl)" = 42
    test "$(./tyle run examples/sum.tyl)" = 45
    test "$(./tyle run examples/quickstart.tyl)" = 42
    test "$(./tyle run examples/project)" = 42
    ./tyle fmt --check examples/quickstart.tyl
    ./tyle fmt --check examples/constants.tyl
    ./tyle test examples/quickstart.tyl
    ./tyle test examples/schema.tyl
    test "$(./tyle run examples/validation.tyl)" = Ada
    ./tyle test examples/validation.tyl
    status=0
    ./tyle run --fuel 1 examples/sum.tyl >"$stage/out" 2>"$stage/err" || status=$?
    test "$status" = 2 && test ! -s "$stage/out" || exit 1
    grep 'T001 OutOfFuel' "$stage/err"
)
archive "$bin"
(
    cd "$stage"
    sha256sum "$src.tar.gz" "$bin.tar.gz" > SHA256SUMS
    mv "$src.tar.gz" "$bin.tar.gz" SHA256SUMS "$out/"
)
cd "$out"
sha256sum -c SHA256SUMS
