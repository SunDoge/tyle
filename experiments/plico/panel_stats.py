"""Run or re-read the 1000-row Plico panel test. Each process owns one window."""

from contextlib import contextmanager, nullcontext
from http.server import BaseHTTPRequestHandler, HTTPServer
from threading import Thread
import time
import csv
import json
import os
import subprocess
import sys
from pathlib import Path

from template_stats import pct


@contextmanager
def feed(env):
    # One ephemeral loopback server per window. Vary the reply so a stale
    # result, skipped decode or a missed property update fails the probe.
    class Handler(BaseHTTPRequestHandler):
        sequence = 0

        def do_GET(self):
            type(self).sequence += 1
            payload = json.dumps(dict(version=str(self.sequence), notes="ok")).encode()
            time.sleep(0.025)
            self.send_response(200)
            self.send_header("Content-Length", str(len(payload)))
            self.end_headers()
            self.wfile.write(payload)

        def log_message(self, *_):
            pass

    with HTTPServer(("127.0.0.1", 0), Handler) as server:
        env["PLICO_FEED"] = f"http://127.0.0.1:{server.server_port}/feed"
        thread = Thread(target=server.serve_forever, args=(0.05,))
        thread.start()
        try:
            yield
        finally:
            server.shutdown()
            thread.join()


def capture(probe, stem, mode, warm, count=1200):
    stem.parent.mkdir(parents=True, exist_ok=True)
    env = os.environ.copy()
    for key in ("PLICO_WARM_MOUNT", "PLICO_FULL_GC", "PLICO_STYLED"):
        env.pop(key, None)
    if mode == "default":
        env["PLICO_FULL_GC"] = "1"
    if mode in ("styled", "memo"):
        env["PLICO_STYLED"] = "1"
    if warm:
        env["PLICO_WARM_MOUNT"] = "1"
    env["PLICO_FRAME_FILE"] = str(stem.with_suffix(".jsonl").resolve())
    with stem.with_suffix(".csv").open("x") as out, stem.with_suffix(".log").open("x") as log:
        args = ["rust", "1000", "1200"] if mode == "rust" else ["45" if warm else str(count)]
        with feed(env) if mode == "live" else nullcontext():
            subprocess.run([probe, *args], check=True, timeout=45 + count / 60, stdout=out, stderr=log, env=env)


def frames(stem, warm=False, nodes=3002, count=1200):
    with stem.with_suffix(".csv").open() as f:
        samples = list(csv.DictReader(f))
    assert [int(s["committed"]) for s in samples] == list(range(1, 46 if warm else count + 1))
    cpu, display = {}, {}
    with stem.with_suffix(".jsonl").open() as f:
        for line in f:
            if not line.endswith("\n"):
                break  # Process exits inside the last show.
            event = json.loads(line)
            if event["kind"] == "cpu":
                cpu[event["frame_id"]] = event
            elif event["kind"] == "display":
                display[event["frame_id"]] = event
    for i in ([31] if warm else [1, *range(101, count - 99)]):
        assert cpu[i]["node_count"] == nodes and cpu[i]["presented"], (stem, i)
        assert display[i]["displayed_ns"] and not display[i]["discarded"], (stem, i)
    return samples, cpu, display


def measure(directory, mode, run, count=1200):
    stem = directory / f"r{run}"
    nodes = {"memo": 3018, "live": 3019}.get(mode, 3002)
    samples, cpu, display = frames(stem, nodes=nodes, count=count)
    warm_ms = None
    if mode != "rust":
        _, warm, _ = frames(directory / f"w{run}", True, nodes)
        warm_ms = round(warm[31]["redraw_ms"], 4)
    log = stem.with_suffix(".log").read_text().splitlines()
    if mode == "live":
        assert f"responses={count // 120}" in log
        assert "responses=1" in (directory / f"w{run}.log").read_text().splitlines()
    (prep,) = [int(s.split("=")[1]) for s in log if s.startswith("prepare_us=")]
    times = [display[i]["displayed_ns"] for i in range(101, count - 99)]
    intervals = [(b - a) / 1e6 for a, b in zip(times, times[1:])]
    assert min(intervals) > 0
    row = dict(mode=mode, run=run, refresh_ns=display[101]["refresh_ns"],
               prepare_ms=prep / 1000, first_redraw_ms=round(cpu[1]["redraw_ms"], 4),
               warm_redraw_ms=warm_ms)
    for label, values in [
        ("update", [] if mode == "rust" else [int(s["update_us"]) / 1000 for s in samples[100:count - 100]]),
        ("show", [int(s["show_us"]) / 1000 for s in samples[100:count - 100]]),
        ("redraw", [cpu[i]["redraw_ms"] for i in range(101, count - 99)]),
        ("interval", intervals),
    ]:
        if not values:
            continue
        for p in (50, 99, 100):
            row[f"{label}_p{p}_ms"] = pct(values, p)
        row[f"{label}_late"] = sum(t > 1000 / 120 for t in values)
    row["fps"] = round(1000 * len(intervals) / sum(intervals), 2)
    return row


if __name__ == "__main__":
    import argparse

    parser = argparse.ArgumentParser()
    parser.add_argument("directory", type=Path)
    parser.add_argument("panel", nargs="?")
    parser.add_argument("rust", nargs="?")
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--styled", action="store_true")
    group.add_argument("--memo", action="store_true")
    group.add_argument("--live", action="store_true")
    parser.add_argument("--long", action="store_true", help="one 12000-frame live run")
    parser.add_argument("--require-120", action="store_true",
                        help="fail after writing CSV if a steady redraw or display interval exceeds 1/120 s")
    args = parser.parse_args()
    if args.long and not args.live:
        parser.error("--long requires --live")
    count = 12000 if args.long else 1200
    single = args.styled or args.memo or args.live
    if (single and args.rust) or (not single and bool(args.panel) != bool(args.rust)):
        parser.error("use DIR [PANEL RUST] or (--styled | --memo | --live) DIR [PANEL]")
    base = args.directory
    selected = "live" if args.live else "memo" if args.memo else "styled"
    modes = [(selected, base)] if single else [
        ("default", base), ("incremental", base / "inc"), ("rust", base / "rust")
    ]
    rows = []
    for mode, directory in modes:
        for run in range(1, 2 if args.long else 4):
            if args.panel:
                if mode == "rust":
                    capture(args.rust, directory / f"r{run}", mode, False, count)
                else:
                    capture(args.panel, directory / f"r{run}", mode, False, count)
                    capture(args.panel, directory / f"w{run}", mode, True)
            rows.append(measure(directory, mode, run, count))
    writer = csv.DictWriter(sys.stdout, fieldnames=list(rows[0]), lineterminator="\n")
    writer.writeheader()
    writer.writerows(rows)
    if args.require_120 and any(row["redraw_late"] or row["interval_late"] for row in rows):
        sys.exit("120 FPS deadline missed. See redraw_late and interval_late in CSV.")
