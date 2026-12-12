#!/usr/bin/env python3
"""Measure two synthetic workflows in fresh Linux X11 release editor processes."""
import argparse
from dataclasses import asdict, dataclass
import importlib.util
import json
import math
import os
from pathlib import Path
import platform
import shutil
import statistics
import subprocess
import sys
import time
import traceback
from typing import Literal

sys.dont_write_bytecode = True
ROOT = Path(__file__).resolve().parents[1]
SPEC = importlib.util.spec_from_file_location("preview", ROOT / "tools/verify-editor-native-preview.py")
PREVIEW = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(PREVIEW)
PEER = PREVIEW.PEER
CAPACITY = PEER.load("capacity", "tools/measure-authoring-capacity.py")
KEY = PEER.load("can3", "tools/verify-can3-key-structure.py")
KEYS = 20_000
ROUNDS = 5
CASES = {
    "edit": ("open", "pan", "opacity", "stale", "undo"),
    "playback": ("open", "attachAndSeek", "seekLast", "seekBetween", "invalidAttachment", "seekFirst"),
}
LIMITS = {"loadSeconds": {"median": 5, "max": 10}, "commandSeconds": {"median": 1, "max": 3},
          "peakResidentBytes": 2 * 1024**3}
DISPLAY_OPTIONS = {"LIBGL_ALWAYS_SOFTWARE": "1", "WINIT_X11_SCALE_FACTOR": "1"}
Outcome = Literal["applied", "staleRevisionRefused", "entryCountRefused"]


@dataclass(frozen=True)
class Phase:
    name: str
    replySeconds: float
    captureSeconds: float
    presentedSeconds: float
    captures: int
    outcome: Outcome


@dataclass(frozen=True)
class Run:
    case: Literal["edit", "playback"]
    repeat: int
    pid: int
    loadAverage: tuple[float, float, float]
    peakResidentBytes: int
    userSeconds: float
    systemSeconds: float
    phases: list[Phase]


def animation():
    def point(frame):
        value = "1" if frame % 2 else "0.5"
        pair = f'<i xs.n="pos">{frame}</i><d xs.n="doubleValue">{value}</d>'
        handles = "".join(f'<CBezierCtrlPt xs.n="{side}">{pair}<d xs.n="posF">{frame}</d>'
                          '<b xs.n="isPosOptimized">false</b></CBezierCtrlPt>' for side in ("prev", "next"))
        return f'<CBezierPt><CSeqPt xs.n="anchor">{pair}<b xs.n="isCorner">true</b></CSeqPt>{handles}</CBezierPt>'

    xml = KEY.FIXTURE.read_text(encoding="utf-8")
    xml = xml.replace('<i xs.n="duration">120</i>', f'<i xs.n="duration">{KEYS}</i>')
    xml = xml.replace('<i xs.n="start">',
                      '<CMvEffect_Live2DPartsVisible xs.n="partsVisibleEffect" xs.ref="effect"/><i xs.n="start">')
    part = f"""<CMvEffect_Live2DPartsVisible xs.id="effect">
        <CMvTrack_Live2DModel_Source xs.n="track" xs.ref="track"/>
        <hash_map xs.n="attrMap" count="1"><entry><CAttrId xs.n="key" idstr="live2DPartsOpacity:root"/>
        <CMvAttrF xs.n="value" xs.ref="opacity"/></entry></hash_map></CMvEffect_Live2DPartsVisible>
        <CMvAttrF xs.id="opacity"><CPartGuid xs.n="guid" uuid="part-guid"/>
        <CAttrId xs.n="id" idstr="live2DPartsOpacity_root"/>
        <CMvTrack_Live2DModel_Source xs.n="track" xs.ref="track"/>
        <hash_map xs.n="optionParam" count="1"><s xs.n="KEY_PARTS_VISIBLE_ID">root</s></hash_map>
        <f xs.n="rangeMin">0</f><f xs.n="rangeMax">1</f>
        <CMutableSequence xs.n="valueData"><CMvAttrF xs.n="attr" xs.ref="opacity"/>
        <array xs.n="points" count="{KEYS}" type="CBezierPt">{''.join(map(point, range(KEYS)))}</array>
        <carray_list xs.n="curveTypes" count="{KEYS}">{'<CCurveType v="LINEAR"/>' * KEYS}</carray_list>
        </CMutableSequence></CMvAttrF>"""
    return KEY.caff_pack(xml.replace("</shared>", part + "</shared>").encode())


def capture():
    data = subprocess.check_output(["import", "-window", "root", "-depth", "8", "RGB:-"],
                                   env={**os.environ, "MAGICK_THREAD_LIMIT": "1"}, timeout=5)
    assert len(data) == 1600 * 1000 * 3, "run Xvfb with -screen 0 1600x1000x24"
    return data


def save_frame(path, data):
    subprocess.run(["convert", "-size", "1600x1000", "-depth", "8", "RGB:-", "PNG24:" + str(path)],
                   input=data, timeout=10, check=True)
    return PEER.digest(path)


def editor_peak_bytes(pid):
    status = Path(f"/proc/{pid}/status").read_text()
    for row in status.splitlines():
        if row.startswith("VmHWM:"):
            _, peak, unit = row.split()
            assert unit == "kB" and int(peak) > 0, "invalid editor high-water mark"
            return int(peak) * 1024
    raise RuntimeError("missing editor VmHWM")


def wait_for_editor(proc):
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline:
        pid, status, usage = os.wait4(proc.pid, os.WNOHANG)
        if pid:
            proc.returncode = os.waitstatus_to_exitcode(status)
            assert proc.returncode == 0, f"editor exit {proc.returncode}"
            assert usage.ru_maxrss > 0, "missing editor high-water memory counter"
            return usage
        time.sleep(.01)
    raise TimeoutError("editor did not exit after Quit")


def exercise(peer, run, case, started, evidence):
    phases = []

    def begin(name):
        evidence["phase"] = name
        return time.monotonic()

    def witness(start, centre=(2, 2), colors=PREVIEW.COLORS, outcome: Outcome = "applied"):
        reply = time.monotonic()
        name = evidence["phase"]
        state = PEER.state(peer)
        PREVIEW.view_state(state, centre)
        points = state["camera"]["viewSize"]
        attempts, elapsed = 0, 0
        while time.monotonic() < start + 30:
            before = time.monotonic()
            data = capture()
            observed = time.monotonic()
            elapsed += observed - before
            attempts += 1
            path = run / f"{name}-{attempts}.png"
            record = dict(file=path.name, sha256=save_frame(path, data),
                          elapsedSeconds=observed - start, captureSeconds=observed - before)
            evidence["captures"].append(record)
            try:
                record["pixels"] = PREVIEW.check_colors(1600, 1000, data, points, centre, colors)
                break
            except AssertionError as error:
                record["mismatch"] = str(error)
        else:
            raise AssertionError(f"no matching frame for {name}")
        after = PEER.state(peer)
        PREVIEW.view_state(after, centre)
        assert state["camera"] == after["camera"]
        phases.append(Phase(name, reply - start, elapsed, observed - start, attempts, outcome))
        return peer.snapshot()

    peer.rpc("initialize", {})
    peer.op("editor_camera_set", centre=[2, 2], zoom=12, mirror=False)
    peer.op("editor_viewport_set", vertices=False, bounds=False, orientation=False, background=list(PREVIEW.BG))
    peer.op("editor_grid_set", show=False)
    peer.op("editor_guides_set", show=False)
    original = witness(started)
    assert original["documentFormat"] == "live2d.cmo3" and original["modified"] is False
    assert len(original["model"]["textures"]) == 4
    if case == "edit":
        start = begin("pan")
        peer.op("editor_camera_set", centre=[3, 2])
        panned = witness(start, (3, 2))
        assert panned == original
        args = dict(sourceGuid="mesh-guid-0", formGuid="form-guid-0", coordinateType="Canvas",
                    expectedRevision=original["revision"])
        faded = (PREVIEW.FADED, *PREVIEW.COLORS[1:])
        start = begin("opacity")
        peer.op("live2d_form_set_opacity", opacity=.5, **args)
        edited = witness(start, (3, 2), faded)
        assert edited["revision"] > original["revision"] and edited["modified"] and edited["canUndo"]
        assert edited["model"]["sources"][0]["forms"][0]["opacity"] == .5
        start = begin("stale")
        refused = peer.rpc("tools/call", dict(name="live2d_form_set_opacity", arguments=dict(opacity=.25, **args)))
        assert refused["isError"] and "revision" in refused["content"][0]["text"].lower()
        preserved = witness(start, (3, 2), faded, "staleRevisionRefused")
        assert preserved == edited
        start = begin("undo")
        peer.op("undo")
        restored = witness(start, (3, 2))
        assert restored["revision"] > edited["revision"] and restored["canRedo"]
        assert restored["model"] == original["model"] and restored["modified"] is False
    elif case == "playback":
        valid, invalid = run.parent / "timeline.can3", run.parent / "over-limit.can3"

        def seek(name, frame, opacity):
            start = begin(name)
            if name == "attachAndSeek":
                peer.op("live2d_animation_attach", path=str(valid), resourceGuid="res-guid")
            peer.op("live2d_animation_seek", sceneGuid="scene-guid", frame=frame)
            colors = tuple(tuple(round(bg + (v-bg)*opacity) for bg, v in zip(PREVIEW.BG, color))
                           for color in PREVIEW.COLORS)
            snapshot = witness(start, colors=colors)
            assert all(snapshot[k] == original[k] for k in ("model", "revision", "history", "modified"))
            playback = snapshot["nativePlayback"]
            assert playback["resourceGuid"] == "res-guid" and playback["animationPath"] == str(valid)
            active = playback["active"]
            assert (active["sceneGuid"], active["frame"], active["durationFrames"]) == ("scene-guid", frame, KEYS)
            assert active["partOpacities"] == {"part-guid": opacity} and active["poseSignals"] == {"root": opacity}
            assert snapshot["values"]["ParamTest"] == min(frame / 10, 1)
            return snapshot, colors

        seek("attachAndSeek", 0, .5)
        seek("seekLast", KEYS - 1, 1)
        active, colors = seek("seekBetween", KEYS // 2 + .5, .75)
        start = begin("invalidAttachment")
        refused = peer.rpc("tools/call", dict(name="live2d_animation_attach",
                           arguments=dict(path=str(invalid), resourceGuid="res-guid")))
        assert refused["isError"] and "entry count" in refused["content"][0]["text"]
        preserved = witness(start, colors=colors, outcome="entryCountRefused")
        assert preserved == active
        seek("seekFirst", 0, .5)
    else:
        raise ValueError(f"unknown workload {case}")
    return phases


def measure(editor, out, case, repeat):
    run = out / f"{repeat}-{case}"
    run.mkdir()
    command = [str(editor), "--mcp", "--open", str(out / "model.cmo3")]
    evidence = dict(case=case, repeat=repeat, status="FAIL", phase="setup",
                    command=command, captures=[], forced=False)
    proc = None
    try:
        env = PEER.HARNESS.editor_env(run)
        env.pop("WAYLAND_DISPLAY", None)
        env.update(DISPLAY_OPTIONS)
        settings = run / "config/settings.json"
        seed = dict(json.loads(settings.read_text()), WinW=1440, WinH=900, WinMax=False)
        settings.write_text(json.dumps(seed))
        evidence["settings"] = seed
        assert not any(capture()), "use a fresh, empty Xvfb screen"
        with (run / "wire.jsonl").open("w") as wire, (run / "editor.log").open("wb") as log:
            load = os.getloadavg()
            evidence["phase"] = "open"
            started = time.monotonic()
            proc = subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=log, env=env, bufsize=0)
            evidence["pid"] = proc.pid
            os.set_blocking(proc.stdin.fileno(), False)
            os.set_blocking(proc.stdout.fileno(), False)
            peer = PEER.Mcp(proc, wire)
            phases = exercise(peer, run, case, started, evidence)
            evidence["phase"] = "quit"
            peak = editor_peak_bytes(proc.pid)
            quit_state = peer.op("editor_quit")["quit"]
            assert quit_state["state"] == "accepted" and quit_state["attempt"] > 0
            usage = wait_for_editor(proc)
            evidence["wait4PeakIncludingLauncherBytes"] = usage.ru_maxrss * 1024
        assert not any(capture()), "window remains after editor exit"
        sample = Run(case, repeat, proc.pid, load, peak, usage.ru_utime, usage.ru_stime, phases)
        evidence.update(status="PASS", phase="complete", sample=asdict(sample))
        return sample
    except BaseException:
        evidence["error"] = traceback.format_exc()
        raise
    finally:
        if proc is not None:
            if proc.poll() is None:
                evidence["forced"] = True
                proc.terminate()
                try:
                    proc.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait()
            evidence["exit"] = proc.returncode
            proc.stdin.close()
            proc.stdout.close()
        (run / "result.json").write_text(json.dumps(evidence, indent=2) + "\n")


def stats(values):
    assert all(math.isfinite(v) and v > 0 for v in values)
    return dict(median=statistics.median(values), min=min(values), max=max(values))


def summarize(runs):
    assert [(r.repeat, r.case) for r in runs] == [(i, case) for i in range(ROUNDS) for case in CASES]
    summary, failures = {}, []
    for case, expected in CASES.items():
        rows = [run for run in runs if run.case == case]
        assert all(tuple(p.name for p in r.phases) == expected for r in rows)
        peak = stats([r.peakResidentBytes for r in rows])
        if peak["max"] > LIMITS["peakResidentBytes"]:
            failures.append(f"{case} peak RSS")
        summary[case] = dict(peakResidentBytes=peak, phases={})
        for phases in zip(*(r.phases for r in rows)):
            name = phases[0].name
            expected_outcome = {"stale": "staleRevisionRefused", "invalidAttachment": "entryCountRefused"}.get(name, "applied")
            assert all(p.outcome == expected_outcome for p in phases)
            assert all(p.captures > 0 and p.replySeconds + p.captureSeconds <= p.presentedSeconds for p in phases)
            times = {k: stats([getattr(p, k) for p in phases])
                     for k in ("replySeconds", "captureSeconds", "presentedSeconds")}
            summary[case]["phases"][name] = times
            budget = LIMITS["loadSeconds" if name in ("open", "attachAndSeek") else "commandSeconds"]
            for metric, limit in budget.items():
                if times["presentedSeconds"][metric] > limit:
                    failures.append(f"{case} {name} {metric}")
    return summary, failures


def release(receipt, executable, name):
    matches = [r for r in receipt if r.get("reason") == "compiler-artifact" and r.get("executable")
               and Path(r["executable"]).resolve() == executable and r["target"]["name"] == name]
    assert len(matches) == 1, f"missing or ambiguous Cargo receipt for {name}"
    row = matches[0]
    profile = row["profile"]
    assert profile["opt_level"] == "3" and not profile["debug_assertions"] and not profile["test"]
    assert "gui" in row["features"]
    return dict(sha256=PEER.digest(executable), profile=profile, features=row["features"])


def reference_hardware(hardware):
    return (hardware["logicalCpus"] == hardware["availableCpus"] == 4 and
            hardware["physicalMemoryBytes"] >= 15 * 1024**3)


def main():
    if not __debug__:
        raise RuntimeError("measurement requires Python assertions")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--editor", type=Path, required=True)
    parser.add_argument("--example", type=Path, required=True)
    parser.add_argument("--build-receipt", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    out, editor, example = args.out.resolve(), args.editor.resolve(), args.example.resolve()
    out.mkdir(parents=True)
    report = dict(passed=False, scope=__doc__, limits=LIMITS, runs=[], vendorAcceptance="NOT_RUN")
    try:
        assert sys.platform == "linux" and os.uname().machine == "x86_64" and os.environ.get("DISPLAY")
        receipt = [json.loads(line) for line in args.build_receipt.read_text().splitlines()]
        assert receipt[-1].get("reason") == "build-finished" and receipt[-1]["success"], "incomplete Cargo build"
        report.update(commit=CAPACITY.capture("git", "rev-parse", "HEAD"), hardware=CAPACITY.hardware(),
                      rustc=CAPACITY.capture("rustc", "-Vv"), cargo=CAPACITY.capture("cargo", "-V"),
                      python=sys.version, imageMagick=CAPACITY.capture("import", "-version"),
                      editor=release(receipt, editor, "soul2d-editor"), example=release(receipt, example, "four-color-cmo3"),
                      buildReceiptSha256=PEER.digest(args.build_receipt),
                      memoryMetric="Linux editor VmHWM in bytes after the last frame, before Quit")
        report["hardware"].update(system=platform.freedesktop_os_release()["PRETTY_NAME"],
                                  availableCpus=len(os.sched_getaffinity(0)), displayOptions=DISPLAY_OPTIONS)
        report["referenceHardware"] = reference_hardware(report["hardware"])
        if shutil.which("dpkg-query"):
            report["hardware"]["packages"] = CAPACITY.capture("dpkg-query", "-W", "xvfb", "libgl1-mesa-dri")
        sources = set((ROOT / "rust/src").rglob("*.rs")) | {
            Path(__file__).resolve(), *(Path(m.__file__) for m in (PEER, PREVIEW, PEER.HARNESS, PEER.CORE,
                                                                KEY, KEY.DRIVER, KEY.CAFF, CAPACITY)),
            KEY.FIXTURE, ROOT / "rust/Cargo.toml", ROOT / "rust/Cargo.lock", ROOT / "rust/examples/four-color-cmo3.rs",
            ROOT / "rust/tests/common/authoring_fixture.rs", ROOT / ".github/workflows/capacity.yml"}
        report["sourceHashes"] = {str(path.relative_to(ROOT)): PEER.digest(path) for path in sorted(sources)}
        subprocess.run([str(example), str(out / "model.cmo3")], check=True, timeout=30)
        assert PEER.digest(out / "model.cmo3") == PREVIEW.FIXTURE_SHA
        data = bytearray(animation())
        (out / "timeline.can3").write_bytes(data)
        data[54:58] = (int.from_bytes(data[14:18], "big") ^ 100_001).to_bytes(4, "big")
        (out / "over-limit.can3").write_bytes(data)
        report["inputHashes"] = {name: PEER.digest(out / name) for name in ("model.cmo3", "timeline.can3", "over-limit.can3")}
        runs = []
        for repeat in range(ROUNDS):
            for case in CASES:
                sample = measure(editor, out, case, repeat)
                runs.append(sample)
                report["runs"].append(asdict(sample))
                assert all(PEER.digest(out / p) == h for p, h in report["inputHashes"].items())
                print(f"Verified {repeat} {case}", flush=True)
        assert all(PEER.digest(ROOT / p) == h for p, h in report["sourceHashes"].items())
        assert PEER.digest(editor) == report["editor"]["sha256"] and PEER.digest(example) == report["example"]["sha256"]
        report["summary"], report["budgetFailures"] = summarize(runs)
        report["passed"] = not report["budgetFailures"]
    except BaseException:
        report["error"] = traceback.format_exc()
        raise
    finally:
        (out / "result.json").write_text(json.dumps(report, indent=2) + "\n")
        print(out / "result.json")
    return 0 if report["passed"] else 1


if __name__ == "__main__":
    sys.exit(main())
