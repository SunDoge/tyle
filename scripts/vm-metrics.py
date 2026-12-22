"""Linux VM size gates and timing trends. Run from any directory with Python 3."""
import os
from pathlib import Path
import statistics
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
os.chdir(ROOT)
TARGET = Path(os.environ.get("CARGO_TARGET_DIR", "target/measure")).resolve()
os.environ["CARGO_TARGET_DIR"] = str(TARGET)


def run(*args):
    return subprocess.check_output(args, text=True)


def sizes(path):
    with tempfile.TemporaryDirectory() as tmp:
        dest = Path(tmp) / "stripped"
        run("strip", "-o", dest, path)
        run(dest)
        text = next(int(line.split()[1]) for line in run("size", "-A", dest).splitlines()
                    if line.startswith(".text "))
        return dest.stat().st_size, text


def metrics(path):
    samples = {}
    for _ in range(9):
        for field in run(path).split():
            key, value = field.split("=")
            samples.setdefault(key, []).append(int(value))
    return {key: int(statistics.median(values)) for key, values in samples.items()}


def measure(profile, core, loops=False):
    flags = ["--no-default-features"] if core else []
    if loops:
        flags.extend(["--features", "loop-specialization"])
    subprocess.run(["cargo", "build", "--locked", "--profile", profile, "-p",
                    "tyle-vm", "--examples", *flags], check=True)
    examples = TARGET / profile / "examples"
    empty, base_text = sizes(examples / "empty")
    size, text = sizes(examples / "minimal")
    result = dict(empty_B=empty, minimal_B=size, delta_B=size-empty,
                  text_delta_B=text-base_text)
    result.update(metrics(examples / "timing"))
    if not core:
        result.update(metrics(examples / "runtime_metrics"))
    return result


if __name__ == "__main__":
    print(run("rustc", "-Vv"))
    rows = {}
    for name, profile, core in [("default", "release", False),
                                ("core", "release", True), ("core-loops", "release", True),
                                ("small-core", "small", True)]:
        rows[name] = measure(profile, core, name == "core-loops")
        print(name, rows[name], flush=True)
    if summary := os.getenv("GITHUB_STEP_SUMMARY"):
        with open(summary, "a", encoding="utf-8") as out:
            print("### VM metrics (median of 9 runs for timings)", file=out)
            print("|metric|default|core|core-loops|small-core|\n|---|---:|---:|---:|---:|", file=out)
            for key in rows["default"]:
                print("", key, *(row.get(key, "—") for row in rows.values()), "", sep="|", file=out)
    # Wall times are noisy on shared runners. Gate deterministic budgets only.
    for name, limit_kib in [("default", 610), ("core", 385), ("core-loops", 430), ("small-core", 245)]:
        row = rows[name]
        if row["delta_B"] > limit_kib * 1024 or row["slot_B"] != 8 or row["frame_B"] > 32:
            raise SystemExit(f"{name}: VM size budget exceeded")
    if rows["default"]["map_fuel"] > 8:
        raise SystemExit("warm indexed lookup exceeded fuel budget")
