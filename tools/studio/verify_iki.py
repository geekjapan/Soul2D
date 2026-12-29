"""Perform an Iki model, export a Studio take and replay its INX and Iki copies locally."""
import argparse
from contextlib import closing
import json
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory

sys.path.insert(0, str(Path(__file__).resolve().parent))
from host import Actor
from takes import digest, export_take


ROOT = Path(__file__).resolve().parents[2]
SIDE = 256


def capture(core, model, folder, expression):
    frames, poses = [], []
    with closing(Actor(core, model)) as actor:
        controls = {p["name"]: str(p["uuid"]) for p in actor.info["params"]}
        for ms, blink in [(0, 1), (33, .5), (67, 0), (100, .5), (133, 1)]:
            values = {controls["ParamEyeLOpen"]: [blink, 0]}
            if "ParamAngleX" in controls:
                values[controls["ParamAngleX"]] = [blink * 15, 0]
            state = dict(values=values, zoom=1, offset=0, effect="")
            if expression:
                state["layers"] = [dict(clip=expression, frame=0, mode="replace", weight=.5,
                                        targets=actor.clips[expression]["targets"])]
            image = actor.frame(state, SIDE)
            if expression:
                assert state["values"][controls["ParamEyeLOpen"]][0] == .75 * blink
            assert len(image) == SIDE * SIDE * 4
            frames.append(image)
            poses.append(dict(ms=ms, actors=[state]))
        assert frames[0] != frames[1] and frames[0] == frames[-1]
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


def check(core, source, expression=None):
    with TemporaryDirectory() as temp:
        folder = Path(temp)
        before = digest(source)
        frames = capture(core, source, folder, expression)
        take = export_take(core, [source], folder)
        project = Path(take["files"][0])
        assert project.suffix == ".inx"
        returned = folder / "take.iki"
        result = subprocess.run([core, "convert", project, returned, "--report"],
                                stdout=subprocess.PIPE, check=True)
        report = json.loads(result.stdout)["report"]["export.iki"]
        assert "skippedAnimations" not in report, report
        for path in (project, returned):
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
    if args.rig:
        check(core, args.rig.resolve())


if __name__ == "__main__":
    main()
