#!/usr/bin/env bash
set -eu
cd "$(dirname "$0")/.."
rustc -Vv
export CARGO_TARGET_DIR="$PWD/target/measure"
cargo build --locked --release -p tyle-cli
cargo build --locked --release -p tyle-vm --examples
dir="$CARGO_TARGET_DIR/release"
for file in "$dir/examples/empty" "$dir/examples/minimal" "$dir/tyle"; do
  strip -o "$file.stripped" "$file"
  stat --format='%n %s B' "$file.stripped"
  size -A "$file.stripped" | grep '^\.text '
done
"$dir/examples/minimal.stripped"
for run in {1..9}; do "$dir/examples/timing"; done
python3 - "$dir/tyle.stripped" <<'PY'
import statistics, subprocess, sys, time
times = []
for _ in range(101):
    start = time.perf_counter_ns()
    result = subprocess.check_output([sys.argv[1], "run", "examples/sum.tyl"])
    times.append(time.perf_counter_ns() - start)
    assert result == b"45\n"
print("cli_first_ns",times[0],"cli_median_ns",statistics.median(times[1:]))
PY
