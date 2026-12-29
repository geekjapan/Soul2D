"""Convert a finished Studio recording to editable INX clips and optional Iki copies."""
import argparse
import contextlib
import hashlib
from itertools import islice
import json
import math
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
from typing import NamedTuple
import wave


FPS = 30
MODEL_OPERATIONS = {".inx": "open", ".inp": "open", ".iki": "import.iki"}
MAX_KEYS = 250_000
RATE = 48_000
MAX_POSE = 128 * 1024
MAX_ROW = MAX_POSE + 4096
# A Ctrl+C in the terminal reaches the whole group. The host must save the recording before its children end.
OWN_GROUP = (dict(creationflags=subprocess.CREATE_NEW_PROCESS_GROUP) if os.name == "nt"
             else dict(start_new_session=True))
FRAMES_PER_100_MS = FPS // 10
RECORDER_DRAIN_SECONDS = .5
running = set()  # The programs of the export that runs.


class TakeError(ValueError):
    """An error safe to show on the operator desk."""


class Rig(NamedTuple):
    defaults: dict
    vectors: set
    name: str
    bounds: tuple | None = None


def digest(path):
    result = hashlib.sha256()
    with path.open("rb") as source:
        for block in iter(lambda: source.read(1024 * 1024), b""):
            result.update(block)
    return result.hexdigest()


@contextlib.contextmanager
def process(command, label, interactive=False, timeout=10, cwd=None):
    try:
        child = subprocess.Popen(command, stdin=subprocess.PIPE if interactive else subprocess.DEVNULL, cwd=cwd,
                                 stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, **OWN_GROUP)
    except OSError:
        raise TakeError(f"Cannot start {label}. Check the installation.") from None
    with child:
        running.add(child)
        try:
            yield child
            if child.stdin:
                child.stdin.close()
            if child.wait(timeout=timeout):
                raise TakeError(f"{label} failed during take export")
        finally:
            running.discard(child)
            if child.poll() is None:
                child.kill()


def call(child, op, **args):
    child.stdin.write(json.dumps(dict(op=op, **args), separators=(",", ":"), allow_nan=False).encode() + b"\n")
    child.stdin.flush()
    reply = json.loads(child.stdout.readline())
    if reply.get("succeeded") is not True:
        raise TakeError(f"Core refused {op}. Verify the recording and core version.")
    return reply["result"]


def read_session(folder, models):
    with (folder / "session.json").open("rb") as source:
        data = source.read(65537)
    if len(data) > 65536:
        raise TakeError("Recording metadata exceeds the size limit")
    info = json.loads(data)
    if (type(info["version"]) is not int or info["version"] != 1
            or type(info["fps"]) is not int or info["fps"] != FPS):
        raise TakeError("Unsupported Studio recording version or frame rate")
    if (type(info["audio"]) is not bool or type(info["durationMs"]) is not int or info["durationMs"] <= 0
            or type(info["frames"]) is not int or info["frames"] <= 0 or not (folder / "program.webm").is_file()):
        raise TakeError("Incomplete Studio recording")
    if not 1 <= len(models) <= 2 or len(info["models"]) != len(models):
        raise TakeError("Select the same models in recording order")
    for path, recorded in zip(models, info["models"]):
        if path.suffix.lower() not in MODEL_OPERATIONS or not path.is_file() or digest(path) != recorded["sha256"]:
            raise TakeError("Source model changed. Select the original INX, INP or Iki files in recording order.")
    return info


def parameters(items):
    for item in items:
        if "groupUUID" in item:
            yield from parameters(item["children"])
        else:
            yield item


def rig(child, path):
    model = call(child, MODEL_OPERATIONS[path.suffix.lower()], path=str(path))["model"]
    defaults = {}
    vectors = set()
    for p in parameters(model.get("param", [])):
        pair = p.get("defaults", [0, 0])
        uid = str(p["uuid"])
        defaults[uid] = [pair[0], pair[1] if p.get("is_vec2") else 0]
        if p.get("is_vec2"):
            vectors.add(uid)
    name = "Studio Take"
    suffix = 2
    while name in (model.get("animations") or {}):
        name = f"Studio Take {suffix}"
        suffix += 1
    def has_camera(node):
        return node.get("type") == "Camera" or any(has_camera(n) for n in node.get("children", []))
    bounds = None if has_camera(model["nodes"]) else tuple(call(child, "bounds")["bounds"])
    return Rig(defaults, vectors, name, bounds)


def add_camera(child, bounds, height, framing):
    zoom, offset = framing["zoom"], framing["offset"]
    if not .75 <= zoom <= 5 or not -1 <= offset <= 1 or height not in (540,1080):
        raise TakeError("Invalid program framing")
    x0, y0, x1, y1 = bounds
    scale = max(x1-x0, y1-y0)*1.05/(zoom*height)
    center = [(x0+x1)/2, (y0+y1)/2 + offset*(y1-y0)/2, 0]
    camera = call(child, "node.create", className="Camera", name="Studio program")["created"][0]["uuid"]
    call(child, "node.property.set", id=camera, property="lockToRoot", value=True)
    call(child, "node.transform", id=camera, translation=center, scale=[scale,scale])
    call(child, "node.property.set", id=camera, property="viewport", value=[height*16//9, height])


def frames(source, info, rigs):
    """Resample complete displayed poses. The last pose in a frame wins and gaps hold it."""
    length = (info["durationMs"] * FPS + 999) // 1000
    count = index = 0
    previous = 0
    current = [{} for _ in rigs]
    while line := source.readline(MAX_ROW):
        if len(line) >= MAX_ROW:
            raise TakeError("Recorded pose exceeds the size limit")
        row = json.loads(line)
        ms = row["ms"]
        if type(ms) is not int or not previous <= ms <= info["durationMs"] or len(row["actors"]) != len(rigs):
            raise TakeError("Invalid recording timestamps or actor count")
        count += 1
        previous = ms
        target = min((ms * FPS + 500) // 1000, length - 1)
        while index < target:
            yield current
            index += 1
        current = []
        for actor, model in zip(row["actors"], rigs):
            values = actor["values"]
            for uid, pair in values.items():
                if (uid not in model.defaults or not isinstance(pair, list) or len(pair) != 2
                        or any(type(v) not in (int, float) or not math.isfinite(v) for v in pair)):
                    raise TakeError("Invalid recorded parameter")
                if uid not in model.vectors:
                    pair[1] = 0
            current.append({} if actor["effect"] == "away" else values)
    if count != info["frames"]:
        raise TakeError("Incomplete pose journal")
    while index < length:
        yield current
        index += 1


def segments(poses, rigs):
    """Count touched axes only. Each actor has an independent key budget and the same cut points."""
    def axes(lanes):
        return max(len(ids) + len(ids & model.vectors) for ids, model in zip(lanes, rigs))

    chunk = []
    active = [set() for _ in rigs]
    while group := list(islice(poses, FRAMES_PER_100_MS)):
        incoming = [{uid for row in group for uid in row[i]} for i in range(len(rigs))]
        combined = [old | new for old, new in zip(active, incoming)]
        if len(chunk) == 60 * FPS or (len(chunk) + len(group)) * axes(combined) > MAX_KEYS:
            if len(group) * axes(incoming) > MAX_KEYS:
                raise TakeError("Too many active parameter axes for a Studio take")
            yield chunk, active
            chunk, combined = [], incoming
        chunk.extend(group)
        active = combined
    if chunk:
        yield chunk, active


def audio_reader(folder, duration):
    # Keep program time zero. Rebasing on the container start can add Opus pre-roll
    # to the decoded audio or remove a real delay before the first sample.
    filters = (f"aresample={RATE}:async=1:first_pts=0,apad=pad_dur={RECORDER_DRAIN_SECONDS},"
               f"atrim=end_sample={duration * RATE // 1000}")
    return process(["ffmpeg", "-nostdin", "-v", "error", "-xerror", "-copyts", "-protocol_whitelist", "file",
                    "-f", "matroska", "-i", str(folder / "program.webm"), "-map", "0:a:0", "-af", filters,
                    "-ac", "1", "-ar", str(RATE), "-f", "s16le", "pipe:1"], "FFmpeg")


def write_audio(source, paths, duration):
    with contextlib.ExitStack() as stack:
        writers = []
        for path in paths:
            output = stack.enter_context(path.with_suffix(".wav").open("xb"))
            writer = stack.enter_context(wave.open(output, "wb"))
            writer.setparams((1, 2, RATE, 0, "NONE", ""))
            writers.append(writer)
        remaining = duration * RATE // 1000 * 2
        while remaining:
            data = source.read(min(remaining, 65536))
            if not data:
                raise TakeError("Missing or truncated microphone audio in program.webm")
            for writer in writers:
                writer.writeframesraw(data)
            remaining -= len(data)


def iki_copy(child, project, motion):
    """Keep the full rig in INX. The separate Iki copy gives recorded keys priority."""
    path = project.with_suffix(".iki")
    try:
        report = call(child, "export.iki", path=str(path), preferKeys=True)
    except TakeError:
        raise TakeError("This rig cannot be exported as Iki. Make editable INX and check it in the editor.") from None
    if (not path.is_file() or not report.get("motions")
            or any(item["name"] == motion for item in report.get("skippedAnimations", []))):
        raise TakeError("An actor or segment has no exportable parameter motion. Make editable INX instead.")
    # A report per file keeps long recordings out of the desk and MCP replies.
    with path.with_suffix(".iki.report.json").open("x", encoding="utf-8") as output:
        json.dump(dict(report, path=path.name, project=project.name, motion=motion), output,
                  ensure_ascii=False, indent=2, allow_nan=False)
    return path


def convert(core, models, folder, info, directory, *, iki=False):
    files = []
    with contextlib.ExitStack() as stack:
        child = stack.enter_context(process([str(core)], "Soul2D core", interactive=True))
        rigs = [rig(child, path) for path in models]
        audio = stack.enter_context(audio_reader(folder, info["durationMs"])) if info["audio"] else None
        journal = stack.enter_context((folder / "poses.jsonl").open("rb"))
        initial = json.loads(journal.readline(MAX_ROW))["actors"]
        journal.seek(0)
        poses = frames(journal, info, rigs)
        start = 0
        for number, (chunk, active) in enumerate(segments(poses, rigs), 1):
            duration = min(len(chunk) * 1000 // FPS, info["durationMs"] - start)
            start += duration
            paths = [directory / f"take-{number:04d}-actor-{i+1}.inx" for i in range(len(models))]
            if audio:
                write_audio(audio.stdout, paths, duration)
            for i, (src, dest) in enumerate(zip(models, paths)):
                model = rigs[i]
                neutral = {uid: pair for uid, pair in model.defaults.items() if uid in active[i]}
                samples = [dict(ms=(frame * 1000 + FPS // 2) // FPS, values=neutral | row[i])
                           for frame, row in enumerate(chunk)]
                if number > 1 or len(models) > 1:
                    call(child, MODEL_OPERATIONS[src.suffix.lower()], path=str(src))
                if model.bounds:
                    add_camera(child, model.bounds, info["height"], initial[i])
                call(child, "animation.take.import", name=model.name, fps=FPS, durationMs=duration, samples=samples)
                if audio:
                    call(child, "animation.audio.add", name=model.name, frame=0, path=str(dest.with_suffix(".wav")))
                call(child, "save", path=str(dest))
                files.append(str(iki_copy(child, dest, model.name) if iki else dest))
    return dict(directory=str(directory), files=files)


def export_take(core, models, folder, *, iki=False):
    """Always keep new projects and WAV sidecars. With iki, return the accompanying Iki files."""
    try:
        folder = Path(folder).resolve()
        models = [Path(path).resolve() for path in models]
        info = read_session(folder, models)
        directory = Path(tempfile.mkdtemp(prefix="takes-", dir=folder))
        try:
            result = convert(Path(core).resolve(), models, folder, info, directory, iki=iki)
            if any(digest(p) != m["sha256"] for p, m in zip(models, info["models"])):
                raise TakeError("Source model changed during export")
            return result
        except BaseException:
            shutil.rmtree(directory, ignore_errors=True)
            raise
    except TakeError:
        raise
    except (OSError, ValueError, KeyError, AttributeError, TypeError, IndexError, OverflowError,
            RecursionError, subprocess.SubprocessError, wave.Error):
        raise TakeError("Cannot export Studio take. Check the recording, core and available disk space.") from None


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--core", type=Path, required=True)
    parser.add_argument("--recording", type=Path, required=True)
    parser.add_argument("--iki", action="store_true", help="Also write Iki models and reports, preferring recorded keys")
    parser.add_argument("models", type=Path, nargs="+")
    args = parser.parse_args()
    try:
        print(json.dumps(export_take(args.core, args.models, args.recording, iki=args.iki)))
    except TakeError as error:
        parser.error(str(error))
