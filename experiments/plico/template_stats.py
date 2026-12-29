"""Match initial mount and steady updates to Plico presentation feedback."""

import csv
import json
import math
import sys
from pathlib import Path


def pct(values, p):
    return round(sorted(values)[math.ceil(len(values) * p / 100) - 1], 4)


def measure(path):
    mode, run = path.stem.rsplit("-", 1)
    with path.open() as f:
        samples = list(csv.DictReader(f))
    assert [int(s["committed"]) for s in samples] == list(range(1, 451))
    log = path.with_suffix(".log").read_text().splitlines()
    (prep,) = [int(s.split("=")[1]) for s in log if s.startswith("prepare_us=")]
    cpu, display = {}, {}
    with path.with_suffix(".jsonl").open() as stream:
        for line in stream:
            if not line.endswith("\n"):
                break
            event = json.loads(line)
            frame = event.get("frame_id", 0)
            if event["kind"] == "cpu":
                cpu[frame] = event
            if event["kind"] == "display":
                display[frame] = event["displayed_ns"]
    stable = range(61, 401)
    nodes = 3018 if mode in ("auto", "template") or mode.endswith("-memo") else 3002
    if mode in ("template-windowed", "auto-windowed"):
        nodes = 123
    for i in [1, *stable]:
        assert cpu[i]["node_count"] == nodes and cpu[i]["presented"], (path, i)
        assert display[i] is not None, (path, i)
    updates = [cpu[i]["redraw_ms"] for i in stable]
    show = [int(samples[i - 1]["show_us"]) / 1000 for i in stable]
    intervals = [(display[i] - display[i - 1]) / 1e6 for i in stable[1:]]
    assert min(intervals) > 0
    # A separate process warms the window with a single row for 30 frames.
    warm = path.with_stem(path.stem + "-warm")
    with warm.open() as stream:
        mount = next(csv.DictReader(stream))
    assert int(mount["committed"]) == 1
    with warm.with_suffix(".jsonl").open() as stream:
        frames = [json.loads(line) for line in stream if line.endswith("\n")]
    (first,) = [e for e in frames if e.get("frame_id") == 31 and e["kind"] == "cpu"]
    assert first["presented"] and first["node_count"] == nodes
    assert any(
        e.get("frame_id") == 31 and e["kind"] == "display" and e["displayed_ns"]
        for e in frames
    )
    return {
        "mode": mode,
        "run": run,
        "nodes": nodes,
        "prepare_ms": prep / 1000,
        "mount_show_ms": int(samples[0]["show_us"]) / 1000,
        "first_redraw_ms": round(cpu[1]["redraw_ms"], 4),
        "warm_mount_show_ms": int(mount["show_us"]) / 1000,
        "warm_mount_build_ms": round(first["build_ms"], 4),
        "warm_mount_redraw_ms": round(first["redraw_ms"], 4),
        "show_p50_ms": pct(show, 50),
        "show_p99_ms": pct(show, 99),
        "redraw_p50_ms": pct(updates, 50),
        "redraw_p99_ms": pct(updates, 99),
        "redraw_late": sum(x > 1000 / 120 for x in updates),
        "interval_p99_ms": pct(intervals, 99),
        "interval_late": sum(x > 1000 / 120 for x in intervals),
        "fps": round(1000 * len(intervals) / sum(intervals), 2),
    }


if __name__ == "__main__":
    rows = [measure(p) for p in sorted(Path(sys.argv[1]).glob("*-[012].csv"))]
    if "--immediate" in sys.argv:
        modes = ("rust", "live", "template-full", "immediate", "dense",
                 "rust-memo", "live-memo", "template", "immediate-memo", "dense-memo")
        assert {(r["mode"], r["run"]) for r in rows} == {
            (mode, str(i)) for mode in modes for i in range(3)
        }
    elif "--component" in sys.argv:
        assert {(r["mode"], r["run"]) for r in rows} == {
            (mode + suffix, str(i))
            for mode in ("auto", "template")
            for suffix in ("", "-full", "-windowed")
            for i in range(3)
        }
    else:
        assert len(rows) == 18
    writer = csv.DictWriter(sys.stdout, fieldnames=list(rows[0]), lineterminator="\n")
    writer.writeheader()
    writer.writerows(rows)
