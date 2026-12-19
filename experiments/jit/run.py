"""Linux comparison. Run ./build.sh once first. Keep raw samples in target/compare."""
import os
import statistics
import subprocess
import time
from pathlib import Path

os.chdir(Path(__file__).resolve().parent)
out = Path("target/compare")
cpu = int(os.environ.get("CPU", min(os.sched_getaffinity(0))))
os.sched_setaffinity(0, {cpu})
rustc = subprocess.check_output(["rustup", "which", "rustc"], text=True).strip()
engines = ["vm", "jit", "luau-vm", "native", "rust"]
iterations = int(os.environ.get("N", 100000))
print("CPU", cpu, "iterations", iterations)
print("host file_bytes text_bytes")
for engine in engines:
    path = out / engine
    sections = subprocess.check_output(["size", "-A", path], text=True)
    text = next(row.split()[1] for row in sections.splitlines() if row.startswith(".text "))
    print(engine, path.stat().st_size, text)

print("case host first_compile_us compile_us backend_us first_call_us warm_us warm_p95_us code_bytes result")
for case in ["branch", "affine", "sum"]:
    answers = set()
    for engine in engines:
        data = subprocess.check_output([out / engine, case, str(iterations)], text=True)
        (out / f"{case}-{engine}-{iterations}.csv").write_text(data)
        rows = [line.split(",") for line in data.splitlines()]
        assert len(rows) == 31
        answers.update(row[5] for row in rows)
        cols = list(zip(*rows[1:]))
        def us(values, rank=0.5):
            values = sorted(map(int, values))
            return round(values[int(len(values) * rank)] / 1000, 2)
        extra = [int(r[1]) - int(r[0]) for r in rows[1:]]
        print(case, engine, int(rows[0][1]) / 1000, us(cols[1]), us(extra),
              us(cols[2]), us(cols[3]), us(cols[3], .95), cols[4][0], cols[5][0])
    assert len(answers) == 1, answers
    samples = []
    for _ in range(11):
        start = time.perf_counter_ns()
        subprocess.run([rustc, "--edition=2024", "-O", "-C", "overflow-checks=yes",
                        "--crate-type=lib", "--emit=obj", f"workloads/{case}.rs",
                        "-o", out / f"{case}.o"], check=True)
        samples.append(time.perf_counter_ns() - start)
    print(case, "rustc_to_object_us", statistics.median(samples) / 1000)
