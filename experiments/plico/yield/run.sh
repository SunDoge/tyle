#!/usr/bin/env bash
set -euo pipefail
source "$(dirname "$0")/../probe-build.sh"
cargo build --release
echo "run,rows,mode,phase,samples,p50_ns,p95_ns,declaration_p50_ns" >time.csv
for run in 1 2 3; do
    run_probe | sed "s/^time,/$run,/" >>time.csv
done
cargo build --release --locked --features memory
run_probe >memory.log
echo "rows,mode,phase,samples,allocated_p50_bytes,net_p50_bytes" >alloc.csv
sed -n 's/^alloc,//p' memory.log >>alloc.csv
echo "labels,rows,mode,after_1,after_100,after_1000,after_5000,after_10000,max_after_frame_bytes" >live.csv
grep -E '^(live|repeat),' memory.log >>live.csv
cp time.csv alloc.csv live.csv "$out/"
echo "Results in $out"
