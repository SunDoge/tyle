"""Build isolated executables and report per-column medians across fresh processes."""
import argparse
import csv
import json
from pathlib import Path
from statistics import median
import subprocess

HERE = Path(__file__).resolve().parent


def output(*args):
    return subprocess.check_output(args, cwd=HERE, text=True)


def build(binary, features=""):
    args = ["cargo", "build", "--release", "--locked", "--bin", binary,
            "--message-format=json-render-diagnostics"]
    if features:
        args.extend(["--features", features])
    events = map(json.loads, output(*args).splitlines())
    return Path(next(e["executable"] for e in events if e.get("executable")
                     and e["target"]["name"] == binary))


def rows(binary, *args):
    return list(csv.DictReader(output(binary, *args).splitlines()))


def report(name, runs, keys, memory=None):
    fields = list(runs[0][0])
    with (results / (name + ".csv")).open("w") as f:
        writer = csv.DictWriter(f, ["run", *fields], lineterminator="\n")
        writer.writeheader()
        print(",".join(fields))
        for i, ref in enumerate(runs[0]):
            samples = [run[i] for run in runs]
            if memory:
                for row in samples:
                    for key in ("peak_bytes", "allocations"):
                        row[key] = memory[i][key]
                samples_to_check = [*samples, memory[i]]
            else:
                samples_to_check = samples
            for row in samples_to_check:
                assert all(row[k] == ref[k] for k in keys)
            for n, row in enumerate(samples):
                writer.writerow(dict(run=n, **row))
            print(",".join(ref[k] if k in keys else str(median(int(r[k]) for r in samples))
                           for k in fields))


parser = argparse.ArgumentParser()
parser.add_argument("--anvix", type=Path, help="Anvix checkout with target/release/anvix")
parser.add_argument("--stack", action="store_true", help="measure VM stack scanning")
parser.add_argument("--runs", type=int, default=7)
args = parser.parse_args()
if args.runs <= 0:
    parser.error("runs must be positive")
results = HERE / "target" / "results"
results.mkdir(parents=True, exist_ok=True)
print(output("rustc", "--version").strip())
baseline = build("churn").stat().st_size
# Count allocations separately. The counting allocator changes realloc and timing.
memory = rows(build("churn", "arena,memory"))
bench = build("churn", "arena")
print(f"stripped bytes: base={baseline} combined={bench.stat().st_size}")
report("churn", [rows(bench) for _ in range(args.runs)],
       ["mode", "roots", "batch", "string_bytes", "rounds"], memory)
allocator = build("allocate")
report("allocate", [rows(allocator) for _ in range(args.runs)],
       ["payload", "batch", "rounds"])
if args.anvix:
    repo = args.anvix.resolve()
    print("Anvix", output("git", "-C", repo, "rev-parse", "HEAD").strip())
    sdk = results / "sdk.tyl"
    info = json.loads(output(repo / "target/release/anvix", "tyle", "sdk", "--lsp"))
    sdk.write_text(info["projectPrelude"]["source"])
    host = build("anvix", "anvix")
    report("anvix", [rows(host, repo, sdk) for _ in range(args.runs)],
           ["file", "mode", "rules"])
if args.stack:
    stack = build("stack", "stack")
    report("stack", [rows(stack) for _ in range(args.runs)],
           ["params", "depth", "frame_size", "collections"])
