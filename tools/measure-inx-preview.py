#!/usr/bin/env python3
"""Time repeated renders of the Arch-chan turn.inx from verify-model-animation.py on Linux."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import statistics
import subprocess
import time

ROOT = Path(__file__).resolve().parents[1]
# A desktop view with the editor's side panels visible.
BOUNDS = [-4653.22434649133, -1044.285615509281, 8269.947541689906, 5940.349407062822]
FRAMES = (0, 8, 16, 4, 12, 0)


def measure(core, project):
    ticks = os.sysconf("SC_CLK_TCK")
    rows = []
    with subprocess.Popen([core], stdin=subprocess.PIPE, stdout=subprocess.PIPE) as process:
        proc = Path("/proc") / str(process.pid)

        def cpu():
            fields = (proc / "stat").read_text().rsplit(")", 1)[1].split()
            return int(fields[11]) + int(fields[12])

        def call(op, **args):
            request = json.dumps(dict(op=op, **args)).encode() + b"\n"
            start, before = time.perf_counter(), cpu()
            process.stdin.write(request)
            process.stdin.flush()
            data = process.stdout.readline()
            wall, used = time.perf_counter() - start, cpu() - before
            reply = json.loads(data)
            if not reply["succeeded"]:
                raise RuntimeError(reply["message"])
            rows.append(dict(op=op, cpuSeconds=used / ticks, elapsedSeconds=round(wall, 5),
                             bytes=len(data), sha256=hashlib.sha256(data).hexdigest()))
            return reply["result"]

        animation = call("open", path=str(project))["model"]["animations"]["Turn"]
        assert animation["length"] == 17 and len(animation["lanes"]) == 3
        call("bounds")
        call("snapshot")
        assert rows[0]["sha256"] == rows[-1]["sha256"]
        pictures = []
        for frame in FRAMES:
            state = call("animation.seek", name="Turn", frame=frame, compact=True)
            assert state["animation"] == {"name": "Turn", "frame": frame}
            assert call("render", width=759, height=410, bounds=BOUNDS)["png"].startswith("iVBORw0")
            pictures.append(rows[-1])
        assert pictures[0]["sha256"] == pictures[-1]["sha256"]
        assert len({picture["sha256"] for picture in pictures}) == 5
        call("animation.advance", dt=.04, loop=True)
        call("snapshot")
        assert rows[-2]["sha256"] == rows[-1]["sha256"]
        peak = int((proc / "status").read_text().split("VmHWM:")[1].split()[0])
        process.stdin.close()
        assert process.wait(timeout=15) == 0
    first = rows.index(pictures[0]) + 1
    return dict(peakKiB=peak, firstCpuSeconds=pictures[0]["cpuSeconds"],
                repeatCpuSeconds=statistics.median(p["cpuSeconds"] for p in pictures[1:]),
                throughFirstCpuSeconds=round(sum(r["cpuSeconds"] for r in rows[:first]), 6),
                totalCpuSeconds=round(sum(r["cpuSeconds"] for r in rows), 6), requests=rows)


def main():
    if not __debug__:
        raise RuntimeError("preview checks require Python assertions")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("project", type=Path)
    parser.add_argument("--core", type=Path, default=ROOT / "out/rust/release/soul2d-core")
    parser.add_argument("--reference", type=Path, help="Also run this earlier core and compare all replies")
    parser.add_argument("--runs", type=int, default=5)
    args = parser.parse_args()
    if args.runs < 1 or not Path("/proc/self/stat").exists():
        parser.error("use Linux and at least one run")
    project = args.project.resolve()
    binaries = {"current": args.core.resolve()}
    if args.reference:
        binaries["reference"] = args.reference.resolve()
    source = hashlib.sha256(project.read_bytes()).hexdigest()
    expected = None
    results = {name: [] for name in binaries}
    for index in range(args.runs):
        for name in reversed(binaries) if index % 2 else binaries:
            run = measure(binaries[name], project)
            hashes = [row["sha256"] for row in run["requests"]]
            if expected is None:
                expected = hashes
            assert hashes == expected, (name, index, "different JSONL responses")
            results[name].append(run)
    assert hashlib.sha256(project.read_bytes()).hexdigest() == source
    for name, runs in results.items():
        medians = {key: statistics.median(run[key] for run in runs)
                   for key in ("peakKiB", "firstCpuSeconds", "repeatCpuSeconds",
                               "throughFirstCpuSeconds", "totalCpuSeconds")}
        print(json.dumps(dict(build=name, core=hashlib.sha256(binaries[name].read_bytes()).hexdigest(),
                              project=source, medians=medians, runs=runs)))


if __name__ == "__main__":
    main()
