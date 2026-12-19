"""Run two builds of the same Plico example on a single CPU."""
import csv
import statistics
import subprocess
import sys

cpu, before, after = sys.argv[1:]
samples = {}
with open("comparison.csv", "w", newline="") as file:
    writer = csv.writer(file, lineterminator="\n")
    writer.writerow(["run", "build", "metric", "rows", "p50", "p95", "max"])
    builds = [("before", before), ("after", after)]
    for run in range(5):
        for name, path in builds:
            output = subprocess.check_output(["taskset", "-c", cpu, path], text=True)
            for line in output.splitlines():
                metric, rows, *values = line.split(",")
                key = (name, metric, int(rows))
                writer.writerow([run, *key, *values])
                samples.setdefault(key, []).append(list(map(float, values)))
        builds.reverse()
for key, runs in samples.items():
    print(*key, *map(statistics.median, zip(*runs)))
