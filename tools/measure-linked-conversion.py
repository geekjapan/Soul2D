#!/usr/bin/env python3
"""Measure the active CAN3 to INX conversion and verify every reopened key on a synthetic model."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import runpy
import subprocess
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
FIXTURES = ROOT / "rust/tests/fixtures"
pack = runpy.run_path(str(ROOT / "tools/verify-can3-key-structure.py"))["caff_pack"]


def dense_clip(n):
    xml = (FIXTURES / "can3-key-editor.xml").read_text(encoding="utf-8")
    start = xml.index('<array xs.n="points"')
    end = xml.index('<d xs.n="curMin"')
    last = xml[xml.rindex("<CBezierPt>"):xml.rindex("</CBezierPt>") + len("</CBezierPt>")]
    assert last.count(">10<") == 5 and last.count('xs.n="doubleValue">1<') == 3

    def point(i):
        return last.replace(">10<", f">{i}<").replace('xs.n="doubleValue">1<', f'xs.n="doubleValue">{i % 2}<')

    points = "".join(point(i) for i in range(n))
    kinds = '<CCurveType v="LINEAR"/>' * n
    curve = (f'<array xs.n="points" count="{n}" type="CBezierPt">{points}</array>'
             f'<carray_list xs.n="curveTypes" count="{n}">{kinds}</carray_list>')
    xml = (xml[:start] + curve + xml[end:]).replace('xs.n="duration">120<', f'xs.n="duration">{n}<')
    return pack(xml.encode("utf-8"))


def measure(core, folder, keys):
    project, target = folder / f"{keys}.can3", folder / f"{keys}.inx"
    project.write_bytes(dense_clip(keys))
    with subprocess.Popen([core], stdin=subprocess.PIPE, stdout=subprocess.PIPE) as process:
        def call(op, path):
            process.stdin.write(json.dumps(dict(op=op, path=str(path))).encode() + b"\n")
            process.stdin.flush()
            reply = json.loads(process.stdout.readline())
            if not reply["succeeded"]:
                raise RuntimeError(reply["message"])
            return reply["result"]

        def cpu():
            stat = Path(f"/proc/{process.pid}/stat")
            if not stat.is_file():
                return None
            fields = stat.read_text().rsplit(")", 1)[1].split()
            return (int(fields[11]) + int(fields[12])) / os.sysconf("SC_CLK_TCK")

        call("open", project)
        call("live2d.model.attach", FIXTURES / "physics3-editor.cmo3")
        before = cpu()
        start = time.perf_counter()
        report = call("live2d.convert.inx", target)
        elapsed = time.perf_counter() - start
        duration = None if before is None else round(cpu() - before, 4)
        assert report["animations"]["keyframes"] == keys
        saved = call("open", target)["model"]["animations"]["Scene"]
        lane, = saved["lanes"]
        assert saved["length"] == keys and len(lane["keyframes"]) == keys
        for i, key in enumerate(lane["keyframes"]):
            assert key["frame"] == i and key["value"] == i % 2, (i, key)
        process.stdin.close()
        assert process.wait(timeout=15) == 0
    return dict(keys=keys, cpuSeconds=duration, elapsedSeconds=round(elapsed, 4),
                sha256=hashlib.sha256(target.read_bytes()).hexdigest())


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--core", type=Path, default=ROOT / "out/rust/debug/soul2d-core")
    parser.add_argument("--keys", type=int, nargs="+", default=[500, 1500, 20000])
    args = parser.parse_args()
    for count in args.keys:
        if not 2 <= count <= 20000:
            parser.error("choose from 2 to 20000 synthetic keys")
        with tempfile.TemporaryDirectory(prefix="soul2d-conversion-") as directory:
            print(json.dumps(measure(args.core.resolve(), Path(directory), count)), flush=True)
