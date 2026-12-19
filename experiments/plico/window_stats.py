"""Summarize Plico's PLICO_FRAME_FILE and matching probe CSV by path stem."""

import csv
import itertools
import json
import math
import sys
from pathlib import Path


def percentile(xs, p):
    return sorted(xs)[math.ceil(len(xs) * p / 100) - 1]


COUNTERS = ("build_ms", "scene_ms", "present_ms", "upload_bytes", "draw_calls")


def summarize(path, details=False):
    with path.with_suffix(".csv").open() as file:
        rows = list(csv.DictReader(file))
        commits = [int(row["committed"]) for row in rows]
    assert len(commits) in (450, 4050)
    stop = len(commits) - 50
    cpu = {}
    shown = {}
    # The probe exits without a final recorder flush. Ignore an incomplete
    # trailing line and require full coverage of the measured range below.
    with path.with_suffix(".jsonl").open() as file:
        for line in file:
            if not line.endswith("\n"):
                break
            event = json.loads(line)
            frame = event.get("frame_id", 0)
            if 60 < frame <= stop:
                if event["kind"] == "cpu":
                    cpu[frame] = event
                if event["kind"] == "display":
                    shown[frame] = event["displayed_ns"]
    assert len(cpu) == stop - 60
    changed = [i for i in range(61, stop + 1) if commits[i - 1] > commits[i - 2]]
    assert changed == [i for i in sorted(cpu) if cpu[i]["presented"]]
    assert set(changed) == set(shown)
    times = sorted(t for t in shown.values() if t is not None)
    intervals = [(b - a) / 1e6 for a, b in itertools.pairwise(times)]
    fps = 1e9 * (len(times) - 1) / (times[-1] - times[0])
    work = [
        sum(cpu[i]["redraw_ms"] for i in range(a + 1, b + 1))
        for a, b in itertools.pairwise(changed)
    ]
    values = [percentile(xs, p) for xs in (intervals, work) for p in (50, 95, 99)]
    extra = []
    if details:
        assert len(times) == len(cpu) == len(changed)
        nodes = {frame["node_count"] for frame in cpu.values()}
        assert len(nodes) == 1
        show = [int(row["show_us"]) / 1000 for row in rows[60:stop]]
        slowest = max(b - a for a, b in zip(times, times[120:]))
        extra = [
            nodes.pop(),
            percentile(show, 50),
            percentile(show, 99),
            round(120e9 / slowest, 2),
            *(round(percentile([f[k] for f in cpu.values()], 50), 3) for k in COUNTERS),
        ]
    return [
        path.name,
        len(changed),
        len(times),
        round(fps, 2),
        *(round(v, 3) for v in values),
        sum(t > 1000 / 120 for t in work),
        len(work),
        sum(t > 1000 / 120 for t in intervals),
        len(intervals),
        *extra,
    ]


details = sys.argv[1:2] == ["--details"]
extra = (
    [
        "nodes",
        "show_p50_ms",
        "show_p99_ms",
        "minimum_120_interval_fps",
        *(k + "_p50" for k in COUNTERS),
    ]
    if details
    else []
)
writer = csv.writer(sys.stdout, lineterminator="\n")
writer.writerow(
    [
        "run",
        "commits",
        "displayed",
        "fps",
        "interval_p50_ms",
        "interval_p95_ms",
        "interval_p99_ms",
        "redraw_p50_ms",
        "redraw_p95_ms",
        "redraw_p99_ms",
        "redraw_over_8.33ms",
        "redraw_samples",
        "interval_over_8.33ms",
        "interval_samples",
        *extra,
    ]
)
for stem in sys.argv[2 if details else 1 :]:
    writer.writerow(summarize(Path(stem), details))
