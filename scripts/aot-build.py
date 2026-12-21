#!/usr/bin/env python3
"""Compare warm-toolchain edit/build latency on Linux x86_64 with Go."""
import argparse
import os
from pathlib import Path
from statistics import median
import subprocess
from tempfile import TemporaryDirectory
import time


def workload(n, seed):
    tyl = [f"fn add{i}(x:i64)->i64 {{ x + {i} }}" for i in range(n)]
    go = ['package main', 'import "fmt"']
    go.extend(f"func add{i}(x int64) int64 {{ return x + {i} }}" for i in range(n))
    tyl.append(f"fn main()->i64 {{ let mut x = {seed};")
    go.append(f"func main() {{ var x int64 = {seed};")
    for i in range(n):
        for src in [tyl, go]:
            src.append(f"x = add{i}(x);")
    tyl.append("x }")
    go.append("fmt.Println(x) }")
    return "\n".join(tyl), "\n".join(go)


def measure(name, cmd, ext, n, arch, rounds, folder):
    env = dict(os.environ, GOOS="linux", GOARCH=arch, CGO_ENABLED="0",
               TYLE_AOT_CACHE=str(folder / "cache"))
    times = []
    for i in range(1 + 2 * rounds):
        seed = 10000 + min(i, rounds)
        if i <= rounds:
            src = workload(n, seed)[ext == "go"]
            (folder / f"main.{ext}").write_text(src)
        start = time.perf_counter()
        subprocess.run(cmd, check=True, cwd=folder, env=env)
        times.append(1000 * (time.perf_counter() - start))
        path = folder / "app"
        with path.open("rb") as f:
            elf = f.read(20)
        assert elf[:4] == b'\x7fELF' and elf[18] == dict(amd64=62, arm64=183)[arch]
        if arch == "amd64":
            actual = int(subprocess.check_output([path]))
            assert actual == seed + n * (n - 1) // 2
    print(f"{arch:5} {n:4} {name:9} {times[0]:8.1f} {median(times[1:rounds+1]):8.1f}"
          f" {median(times[rounds+1:]):8.1f}", flush=True)


parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--tyle", type=Path, default=Path("target/release/tyle"))
parser.add_argument("--before", type=Path)
parser.add_argument("--rounds", type=int, default=7)
args = parser.parse_args()
print("arch  funcs backend      first     edit    no-op  (ms)")
for arch in ["amd64", "arm64"]:
    target = [] if arch == "amd64" else ["--target", "aarch64-linux-musl"]
    for n in [3, 100]:
        with TemporaryDirectory() as tmp:
            params = n, arch, args.rounds, Path(tmp)
            aot = ["aot", "main.tyl", "-o", "app"]
            if args.before and not target:
                measure("before", [args.before.resolve(), *aot], "tyl", *params)
            measure("tyle", [args.tyle.resolve(), *aot, *target], "tyl", *params)
            measure("go", ["go", "build", "-o", "app", "main.go"], "go", *params)
