#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
build=$(mktemp -d)
trap 'for file in "$build"/*; do if [ -f "$file" ]; then unlink "$file"; fi; done; rmdir "$build"' EXIT
cargo build --locked -p tyle-ffi --release --message-format=json > "$build/artifacts"
lib=$(python3 - "$build/artifacts" <<'PY'
import json, sys
for line in open(sys.argv[1]):
    event = json.loads(line)
    if event.get("target",{}).get("name") == "tyle_ffi":
        for path in event.get("filenames",[]):
            if path.endswith((".so",".dylib")):
                print(path)
                sys.exit(0)
sys.exit("missing shared library")
PY
)
for name in host records task; do
    "${CC:-cc}" -std=c11 -Wall -Wextra -Werror -Icrates/ffi/include \
        "crates/ffi/tests/$name.c" "$lib" -Wl,-rpath,"$(dirname "$lib")" -o "$build/$name"
    "$build/$name"
done
for name in host async; do
    "${CXX:-c++}" -std=c++17 -pthread -Wall -Wextra -Werror -Icrates/ffi/include \
        "crates/ffi/tests/$name.cpp" "$lib" -Wl,-rpath,"$(dirname "$lib")" -o "$build/$name-cpp"
    "$build/$name-cpp"
done
