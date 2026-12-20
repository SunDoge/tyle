"""Linux, run with Python 3 and a Godot 4.3 Linux release template."""

import math
import os
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path

godot = Path(sys.argv[1]).resolve()
os.chdir(Path(__file__).resolve().parents[1])
out = Path("target/godot").resolve()
out.mkdir(parents=True, exist_ok=True)
for engine in ["vm", "jit"]:
    features = ["--features", "jit"] if engine == "jit" else []
    subprocess.run(
        ["cargo", "build", "--locked", "--release", "--example", "timing", *features],
        check=True,
    )
    shutil.copy("target/release/examples/timing", out / engine)
cli = Path("../../target/release/tyle").resolve()
cpu = int(os.getenv("CPU", min(os.sched_getaffinity(0))))
os.sched_setaffinity(0, {cpu})
n = 100000
print("CPU", cpu, "iterations", n)
print("case engine median_us p95_us result")
with tempfile.TemporaryDirectory() as tmp:
    project = Path(tmp)
    (project / "project.godot").write_text("config_version=5\n")
    (project / ".godot").mkdir()
    (project / ".godot/global_script_class_cache.cfg").write_text(
        "list=Array[Dictionary]([])\n"
    )
    shutil.copy("godot/bench.gd", project)
    for case in ["branch", "affine", "sum", "mixed", "calls", "hot", "lookup"]:
        expected = None
        for engine in ["gd", "vm", "jit"]:
            if engine == "jit" and case in {"hot", "lookup"}:
                continue
            if engine == "gd":
                data = subprocess.check_output(
                    [godot, "--headless", "--script", "bench.gd", "--", case, str(n)],
                    cwd=project,
                    text=True,
                    timeout=60,
                )
                if "debug=false" not in data:
                    raise RuntimeError("Use a release template")
                rows = [
                    line.split(",")[1:]
                    for line in data.splitlines()
                    if line.startswith("sample,")
                ]
            else:
                data = subprocess.check_output(
                    [out / engine, case, str(n)], text=True, timeout=60
                )
                rows = [line.split(",")[3::2] for line in data.splitlines()]
            (out / f"{case}-{engine}.txt").write_text(data)
            assert len(rows) == 31
            if expected is None:
                expected = float(rows[0][1])
            assert all(math.isclose(float(v), expected, rel_tol=1e-14) for _, v in rows)
            values = sorted(int(t) / 1000 for t, _ in rows[1:])
            print(
                case,
                engine,
                round(statistics.median(values), 2),
                values[28],
                expected,
                flush=True,
            )
    if os.environ.get("SKIP_STARTUP") == "1":
        sys.exit(0)
    (project / "startup.gd").write_text(
        "extends SceneTree\nfunc _init() -> void:\n    print(42)\n    quit()\n"
    )
    (project / "startup.tyl").write_text("fn main()->i64{42}\n")
    for cmd in [
        [cli, "run", "startup.tyl"],
        [godot, "--headless", "--script", "startup.gd"],
    ]:
        samples = []
        for _ in range(12):
            start = time.perf_counter_ns()
            data = subprocess.check_output(cmd, cwd=project, text=True, timeout=20)
            samples.append((time.perf_counter_ns() - start) / 1e6)
            assert data.strip().splitlines()[-1] == "42"
        print("process_ms", cmd[0].name, round(statistics.median(samples[1:]), 3))
