#!/usr/bin/env python3
"""Linux, stock Bellard QuickJS. Run from any working directory."""
import hashlib
import os
from pathlib import Path
from statistics import median
from subprocess import check_output, run

root = Path(__file__).resolve().parents[1]
os.chdir(root)
out = root / "target" / "quickjs-bench"
out.mkdir(parents=True, exist_ok=True)
src = out / "quickjs-2026-06-04"
archive = out / "qjs.tar.xz"
if not archive.exists():
    run(["curl", "-fsSL", f"https://bellard.org/quickjs/{src.name}.tar.xz", "-o", archive], check=True)
if hashlib.sha256(archive.read_bytes()).hexdigest() != "b376e839b322978313d929fd20663b11ba58b75df5a46c126dd19ea2fa70ad2a":
    raise ValueError("Unexpected QuickJS source checksum")
run(["tar", "xJf", archive, "-C", out], check=True)
run(["make", "-C", src, "-j4", "libquickjs.a"], check=True)
js = out / "quickjs-host"
run(["gcc", "-O2", "-I", src, "scripts/quickjs_bench.c", src / "libquickjs.a",
     "-lm", "-lpthread", "-ldl", "-o", js], check=True)
run(["cargo", "build", "--locked", "--release", "-p", "tyle-wasm",
     "--example", "register", "--target-dir", out], check=True)
reg = out / "release" / "examples" / "register"
cpu = min(os.sched_getaffinity(0))
os.sched_setaffinity(0, {cpu})
print("CPU", cpu, "all times in ns, 11 processes x 2000 calls")
print("case tyle_cold js_cold tyle_warm js_warm_named js_warm_cached")
for case in ("short", "path", "provider", "host", "loop", "loop1000","range1000","pipeline", "float1000", "map","path_arg","map_arg","layout_arg"):
    commands = [[reg, case, "1", "pages"], [js, case, "named"], [js, case, "cached"]]
    samples = [[], [], []]
    for i in range(11):
        for j in range(3):
            k = (i + j) % 3
            samples[k].append(list(map(int, check_output(commands[k]).split()[:2])))
    cold, named, cached = [[median(col) for col in zip(*rows)] for rows in samples]
    print(case, cold[0], named[0], cold[1], named[1], cached[1], flush=True)
