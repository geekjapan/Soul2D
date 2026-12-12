#!/usr/bin/env python3
"""Exercise INX and linked media editing with a local MCP host and synthetic files."""

import argparse
import importlib.util
import json
import math
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
import time
import wave

sys.dont_write_bytecode = True
ROOT = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location("can3_keys", ROOT / "tools/verify-can3-key-structure.py")
KEYS = importlib.util.module_from_spec(spec)
spec.loader.exec_module(KEYS)
DRIVER = KEYS.DRIVER


def check_video(call, run):
    call("open", path=str(run / "media.inx"))
    call("node_create", className="Camera", name="Stage")
    nodes = call("snapshot")["model"]["nodes"]["children"]
    camera, = [node for node in nodes if node["type"] == "Camera"]
    call("node_property_set", id=camera["uuid"], property="viewport", value=[128, 64])
    target = run / "media.mkv"
    video = call("export_video_start", path=str(target), codec="ffv1", animation="Idle",
                 framerate=60, background=[0, 0, 0])
    assert not video.get("imagesLeftOut") and not video.get("audioLeftOut"), video
    deadline = time.monotonic() + 60
    while True:
        status = call("export_video_status", job=video["job"])
        if status["state"] != "running":
            break
        assert time.monotonic() < deadline, status
        time.sleep(0.2)
    assert status["state"] == "finished" and status["framesDone"] == 60, status

    def decode(*args):
        return subprocess.check_output(["ffmpeg", "-nostdin", "-v", "error", "-threads", "1",
                                        "-i", str(target), *args, "-"], timeout=30)

    pixels = decode("-map", "0:v:0", "-vsync", "0", "-pix_fmt", "rgb24", "-threads", "1", "-f", "rawvideo")
    assert len(pixels) == 128 * 64 * 60 * 3
    for frame, expected in [(0, {63, 64}), (5, {66, 67, 83, 84}),
                            (10, {69, 70, 103, 104}), (20, {69, 70, 103, 104})]:
        start = frame * 128 * 64 * 3
        data = pixels[start:start + 128 * 64 * 3]
        columns = {i % 128 for i, pixel in enumerate(struct.iter_unpack("BBB", data)) if min(pixel) > 200}
        assert columns == expected, (frame, columns)

    pcm = decode("-map", "0:a:0", "-ac", "1", "-ar", "8000", "-f", "s16le")
    samples = [value for value, in struct.iter_unpack("<h", pcm)]
    assert abs(samples[100]) < 3
    for sample in [800, 1333, 2500]:
        local_frame = (sample / 8000 - 0.083) * 60
        expected_db = -24 + 2 * min(local_frame, 10)
        actual_db = 20 * math.log10(samples[sample] / 4096)
        # Matroska's default Vorbis encoder is lossy. The stereo PCM test checks exact sample levels.
        assert abs(actual_db - expected_db) < 1, (sample, actual_db, expected_db)


def exercise(host, with_video):
    png, wav = host.run / "image & guide.png", host.run / "sound.wav"
    png.write_bytes(DRIVER.png())
    with wave.open(str(wav), "wb") as sound:
        sound.setparams((1, 2, 8000, 0, "NONE", "not compressed"))
        sound.writeframes(b"\x00\x10" * 8000)
    inputs = {path: path.read_bytes() for path in (png, wav)}
    calls = 0

    def call(tool, fail=False, **args):
        nonlocal calls
        calls += 1
        return host.call(f"{calls}-{tool}", tool, args, expected_error=fail)

    def edit(tool, **args):
        before = KEYS.snapshot(host, f"{calls}-before")
        reply = call(tool, expectedRevision=before["revision"], **args)
        after = KEYS.snapshot(host, f"{calls}-after")
        assert after["revision"] == before["revision"] + 1, tool
        assert reply["model"] == after["model"], tool
        return reply

    def refuse(tool, **args):
        before = KEYS.snapshot(host, f"{calls}-refuse-before")
        history = call("history_summary")
        call(tool, fail=True, **args)
        assert KEYS.snapshot(host, f"{calls}-refuse-after") == before
        assert call("history_summary") == history

    def roundtrip(file):
        model = KEYS.snapshot(host, f"{calls}-save")["model"]
        call("save", path=str(file))
        call("open", path=str(file))
        assert KEYS.snapshot(host, f"{calls}-reopened")["model"] == model
        assert all(path.read_bytes() == data for path, data in inputs.items())

    call("new")
    call("merge_images", paths=[str(png)])
    part, = call("scene_geometry")["parts"]
    assert part["vertices"]
    base = host.run / "model.inx"
    call("save", path=str(base))
    inputs[base] = base.read_bytes()
    call("open", path=str(base))
    assert call("scene_geometry")["parts"] == [part]
    call("animation_create", name="Idle")
    call("animation_form_key", name="Idle", node=part["id"], mode=2, frame=0, reset=True)
    call("animation_form_key", name="Idle", node=part["id"], mode=2, frame=10, delta=[6, -2])

    def check_pose():
        call("animation_seek", name="Idle", frame=5)
        drawn, = call("scene_geometry")["parts"]
        assert drawn["id"] == part["id"]
        assert drawn["vertices"] == [[x + 3, y - 1] for x, y in part["vertices"]]

    edit("animation_image_add", name="Idle", path=str(png))
    edit("animation_image_add", name="Idle", path=str(png), guide=True, front=True)
    edit("animation_audio_add", name="Idle", path=str(wav), frame=5, volumeDb=-6)
    for frame in (10, 0):
        for index, key in enumerate(["x", "rotate"]):
            edit("animation_image_set", name="Idle", index=index,
                 motionKey={"id": key, "frame": frame, "value": frame * 4, "interpolation": "Linear"})
        edit("animation_audio_set", name="Idle", index=0, volumeKey={"frame": frame, "value": frame * 2 - 24})
    sample = call("animation_sample", name="Idle", frame=7.5)
    image, guide = sample["images"]
    assert image["values"]["x"] == 30 and guide["guide"] and guide["values"]["rotate"] == 30
    assert sample["audio"][0]["volumeDb"] == -19
    refuse("animation_audio_set", name="Idle", index=0, volumeDb=8)
    refuse("animation_image_set", name="Idle", index=0, deleteMotionChannel="x", expectedRevision=0)
    edit("animation_image_set", name="Idle", index=0, deleteMotionChannel="x")
    call("undo")
    assert call("animation_sample", name="Idle", frame=7.5) == sample
    call("redo")
    call("undo")
    check_pose()
    roundtrip(host.run / "media.inx")
    check_pose()
    assert call("animation_sample", name="Idle", frame=7.5) == sample

    project = edit("live2d_animation_create", name="Linked", fps=30, durationFrames=60)
    scene = project["sceneGuid"]
    for kind in ["image", "guide", "sound"]:
        path = {"audioPath": str(wav)} if kind == "sound" else {"imagePath": str(png)}
        resource = edit(f"live2d_animation_{kind}_resource_add", **path)
        track = edit("live2d_animation_track_add", sceneGuid=scene, resourceGuid=resource["resourceGuid"], name=kind)
        target = {"sceneGuid": scene, "trackGuid": track["trackGuid"]}
        if kind == "sound":
            edit("live2d_animation_channel_add", **target, curveId="volume")
            for frame, db in [(0, -20), (10, -10)]:
                edit("live2d_animation_key_add", **target, curveId="volume", anchorFrame=frame, value=db)
        else:
            for frame in (0, 10):
                edit("live2d_animation_point_add", **target, curveId="xy", anchorFrame=frame,
                     x=frame * 2, y=-frame, corner=True)
    sample = call("live2d_animation_sample", sceneGuid=scene, frame=5)
    assert len(sample["tracks"]) == 3
    for track in sample["tracks"]:
        assert track["active"]
        if track["family"] == "Sound":
            assert track["values"]["volume"] == -15
        else:
            assert track["values"]["xy"] == [10, -5]
    refuse("live2d_animation_create", name="Discard", fps=30, durationFrames=1, expectedRevision=0)
    assert KEYS.state(host, "linked")[1]["soul2dAnimationVersion"] == 1
    roundtrip(host.run / "media.can3")
    assert call("live2d_animation_sample", sceneGuid=scene, frame=5) == sample
    if with_video:
        check_video(call, host.run)
    return calls


def main():
    if not __debug__:
        raise SystemExit("Run with Python assertions enabled to verify media editing.")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--core", required=True, type=Path)
    parser.add_argument("--njc", required=True, type=Path)
    parser.add_argument("--check-video", action="store_true",
                        help="Export and decode a video using local FFmpeg with FFV1 and Vorbis support")
    args = parser.parse_args()
    directory = ROOT / "out/verification/animation-media"
    directory.mkdir(parents=True, exist_ok=True)
    run = Path(tempfile.mkdtemp(prefix="mcp-", dir=directory))
    host = DRIVER.Host(run, args.core.resolve(), args.njc.resolve(), DRIVER.free_port())
    try:
        host.wait_ready()
        calls = exercise(host, args.check_video)
    finally:
        host.close()
    assert host.child.poll() is not None
    print(json.dumps({"status": "PASS", "calls": calls, "video": args.check_video, "evidence": str(run)}))


if __name__ == "__main__":
    main()
