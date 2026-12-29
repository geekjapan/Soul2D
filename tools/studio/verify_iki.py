"""Perform an Iki model, export a Studio take and replay its INX and Iki copies locally."""
import argparse
from contextlib import closing, ExitStack
import json
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
import host
from host import Actor
from portrait import Client
from takes import digest, export_take


ROOT = Path(__file__).resolve().parents[2]
SIDE = 256


def capture(core, model, folder, expression, dynamics):
    frames, poses = [], []
    with ExitStack() as stack:
        actor = stack.enter_context(closing(Actor(core, model)))
        if dynamics:
            assert actor.info["ikiPhysics"] is True
            replica = stack.enter_context(closing(Actor(core, model)))
            studio = stack.enter_context(closing(host.Studio([actor], replicas=[[replica]])))
            clock = stack.enter_context(patch.object(host, "time"))
        controls = {p["name"]: str(p["uuid"]) for p in actor.info["params"]}
        for ms, blink in [(0, 1), (33, .5), (67, 0), (100, .5), (133, 1)]:
            values = {controls["ParamEyeLOpen"]: [blink, 0]}
            if "ParamAngleX" in controls:
                values[controls["ParamAngleX"]] = [blink * 15, 0]
            state = dict(values=values, zoom=1, offset=0, effect="")
            if expression:
                state["layers"] = [dict(clip=expression, frame=0, mode="replace", weight=.5,
                                        targets=actor.clips[expression]["targets"])]
            if dynamics:
                clock.monotonic.return_value = 10 + ms / 1000
                state["ikiPhysics"] = True
                data = studio.render(dict(size=SIDE, background="alpha", actors=[state]))
                image = data.split(b"\n", 1)[1]
                assert "dynamics" not in state
                if ms > 0:
                    for name in ("Sway", "Swing"):
                        assert state["values"][controls[name]][0] != 0, (ms, name)
            else:
                image = actor.frame(state, SIDE)
            if expression:
                assert state["values"][controls["ParamEyeLOpen"]][0] == .75 * blink
            assert len(image) == SIDE * SIDE * 4
            frames.append(image)
            poses.append(dict(ms=ms, actors=[state]))
        assert frames[0] != frames[1] and (frames[0] != frames[-1]) == dynamics
    subprocess.run([
        "ffmpeg", "-hide_banner", "-loglevel", "error", "-nostdin", "-f", "rawvideo",
        "-pix_fmt", "rgba", "-s", f"{SIDE}x{SIDE}", "-r", "30", "-i", "pipe:0",
        "-vf", "scale=540:540,pad=960:540:(ow-iw)/2:0", "-c:v", "libvpx-vp9",
        "-threads", "3", "-speed", "6", "-an", str(folder / "program.webm")
    ], input=b"".join(frames), check=True)
    info = dict(version=1, fps=30, frames=len(frames), durationMs=166, width=960, height=540,
                audio=False, models=[dict(name=model.name, sha256=digest(model))])
    (folder / "session.json").write_text(json.dumps(info), encoding="utf-8")
    (folder / "poses.jsonl").write_text("".join(json.dumps(p) + "\n" for p in poses), encoding="utf-8")
    return frames


def studio_export(core, source, folder):
    """Use the Studio embedded in the binary, without a browser, a device or a running desk."""
    root = folder.parent
    command = [core, "--studio", "--mcp", "--exit-with-client", "--no-browser", "--workers", "1",
               "--config-dir", root / "config", "--desk-file", root / "desk", "--recordings", root,
               "--agent-allow", "none,record", source]
    with subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, encoding="utf-8") as process:
        try:
            client = Client(process)
            request = dict(operation="export_iki", take=folder.name, id="copy", wait="ended")
            result = client("studio_record", **request)
            assert result["state"] == "ended", result["state"]
            assert client("studio_record", **request) == result
            path, = result["data"]["files"]
            output = Path(path)
            assert output.parent.parent == folder and output.is_file()
        finally:
            process.stdin.close()
            if process.wait(timeout=30):
                raise RuntimeError("The Studio process did not close cleanly")
    print(f"{source.name} -> studio_record exported one Iki copy, including on retry")
    return output


def check(core, source, expression=None, dynamics=False):
    with TemporaryDirectory() as temp:
        folder = Path(temp).resolve() / "Studio-test"
        folder.mkdir()
        before = digest(source)
        frames = capture(core, source, folder, expression, dynamics)
        take = export_take(core, [source], folder)
        project = Path(take["files"][0])
        assert project.suffix == ".inx"
        returned = folder / "take.iki"
        result = subprocess.run([core, "convert", project, returned, "--report"],
                                stdout=subprocess.PIPE, check=True)
        report = json.loads(result.stdout)["report"]["export.iki"]
        assert "skippedAnimations" not in report, report
        if dynamics:
            assert report["physicsOverrides"] == ["Sway", "Swing"]
            returned = folder / "keyed.iki"
            result = subprocess.run([core, "convert", project, returned, "--iki-prefer-keys", "--report"],
                                    stdout=subprocess.PIPE, check=True)
            report = json.loads(result.stdout)["report"]["export.iki"]
            assert report["preferredKeys"] == ["Sway", "Swing"]
            assert report["physics"] == report["physicsChains"] == 0
        direct = studio_export(core, source, folder)
        assert direct.suffix == ".iki" and direct.parent != project.parent
        note = json.loads(direct.with_suffix(".iki.report.json").read_bytes())
        assert note["motion"] == "Studio Take" and note["path"] == direct.name
        assert note["project"] == direct.with_suffix(".inx").name and direct.with_suffix(".inx").is_file()
        assert direct.read_bytes() == returned.read_bytes()
        if dynamics:
            assert note["preferredKeys"] == ["Sway", "Swing"]
        for path in (project, direct):
            with closing(Actor(core, path)) as actor:
                clip = actor.clips["Studio Take"]
                for i, expected in enumerate(frames):
                    state = dict(clip="Studio Take", frame=i / 30 / clip["dt"], zoom=1, offset=0, effect="")
                    played = actor.frame(state, SIDE)
                    assert played == expected, (path.name, i, sum(a != b for a, b in zip(played, expected)))
            print(f"{source.name} -> {path.suffix} reproduced {len(frames)} frames exactly")
        assert before == digest(source), "Studio changed the source"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin", type=Path, default=ROOT / "out/rust/debug")
    parser.add_argument("--rig", type=Path, help="optional second Iki fixture with ParamEyeLOpen and ParamAngleX")
    args = parser.parse_args()
    core = args.bin.resolve() / ("soul2d-core.exe" if sys.platform == "win32" else "soul2d-core")
    eye = ROOT / "rust/tests/fixtures/eye.iki"
    check(core, eye)
    with TemporaryDirectory() as temp:
        layered = Path(temp) / "layered.iki"
        source = json.loads(eye.read_text(encoding="utf-8"))
        source["expressions"] = [dict(id="half", description="Half open", parameters=[
            dict(parameter="ParamEyeLOpen", value=.5, blend="multiply")])]
        layered.write_text(json.dumps(source), encoding="utf-8")
        check(core, layered, expression="Expression / half")
        moving = Path(temp) / "moving.iki"
        source["parameters"].extend(dict(id=name, min=-20, max=20, default=0) for name in ("Sway", "Swing"))
        source["parts"][0]["bindings"].extend([
            {"parameter": "Sway", "channel": "translateX", "from": -20, "to": 20},
            {"parameter": "Swing", "channel": "rotate", "from": -20, "to": 20}])
        source["physics"] = [dict(id="lag", input=dict(parameter="ParamEyeLOpen", weight=1, mode="lag"),
                                  output=dict(parameter="Sway", scale=10), mass=1, stiffness=60, damping=4)]
        source["deformers"] = [dict(id="pin", pivot=dict(x=0, y=0))]
        source["physicsChains"] = [dict(id="chain", anchorDeformer="pin", gravity=dict(angle=-90, strength=8),
            segments=[dict(mass=1, stiffness=10, damping=3, output=dict(parameter="Swing", scale=1))])]
        moving.write_text(json.dumps(source), encoding="utf-8")
        check(core, moving, dynamics=True)
    if args.rig:
        check(core, args.rig.resolve())


if __name__ == "__main__":
    main()
