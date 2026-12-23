#!/usr/bin/env bash
set -euo pipefail
source "$(dirname "$0")/../probe-build.sh"
cargo build --release
echo "run,rows,mode,phase,samples,p50_ns,p95_ns,prepare_p50_ns" >time.csv
for run in 1 2 3; do
    run_probe | sed "s/^time,/$run,/" >>time.csv
done
cargo build --release --locked --features memory
echo "rows,mode,phase,samples,allocated_p50_bytes,net_p50_bytes" >alloc.csv
run_probe >memory.log
grep -v '^transfer,' memory.log >>alloc.csv
echo "rows,mode,phase,captions,utf8_bytes" >transfer.csv
sed -n 's/^transfer,//p' memory.log >>transfer.csv
cp time.csv alloc.csv transfer.csv "$out/"
echo "Results in $out"
