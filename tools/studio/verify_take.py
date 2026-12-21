"""Use MCP to edit one mouth key, reopen the take, and encode video with its saved microphone track."""
import argparse
import json
from pathlib import Path
import subprocess
import sys
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
from takes import parameters, digest, export_take


def wait_for_video(call, job):
    last_progress = time.monotonic()
    done = 0
    while True:
        status = call("export_video_status", job=job)
        if status["state"] != "running":
            break
        now = time.monotonic()
        if status["framesDone"] > done:
            done = status["framesDone"]
            last_progress = now
        assert now - last_progress < 240, f"Encoder timeout at frame {done}"
        time.sleep(.15)
    assert status["state"] == "finished", status
    assert status["framesDone"] == status["framesTotal"] > 0, status
    return status["framesTotal"]


def edit(core, source, clip, output):
    from portrait import Client

    project = output/"mouth-edit.inx"
    video = output/"mouth-edit.mp4"
    with subprocess.Popen([core,"--mcp"],stdin=subprocess.PIPE,stdout=subprocess.PIPE,encoding="utf-8") as proc:
        try:
            call = Client(proc)
            call("open",path=str(source))
            model = call("snapshot")["model"]
            animation = model["animations"][clip]
            assert len(animation["audio"])==1
            param = next(p for p in parameters(model["param"]) if p["name"]=="ParamMouthOpenY")
            lane = next(l for l in animation["lanes"] if l["uuid"]==param["uuid"] and l["target"]==0)
            key = lane["keyframes"][len(lane["keyframes"])//2]
            old = key["value"]
            key["value"] = max((param["min"][0],param["max"][0]),key=lambda x:abs(x-old))
            assert key["value"]!=old
            call("animation_key_set",name=clip,parameter=param["uuid"],axis=0,frame=key["frame"],value=key["value"])
            call("save",path=str(project))
            call("open",path=str(project))
            reopened = call("snapshot")["model"]["animations"]
            assert reopened==model["animations"], "Other keys, clips or audio changed"
            call("animation_seek",name=clip,frame=key["frame"])
            pose = call("snapshot")["values"]
            assert abs(pose[str(param["uuid"])][0]-key["value"])<1e-5
            result = call("export_video_start",path=str(video),preset="mp4",animation=clip,framerate=30)
            assert not result.get("audioLeftOut")
            frames = wait_for_video(call, result["job"])
        finally:
            proc.stdin.close()
            if proc.wait(timeout=10):
                raise RuntimeError("MCP session failed")
    metadata = json.loads(subprocess.check_output(["ffprobe","-loglevel","error","-show_entries",
        "stream=codec_type,codec_name,width,height,duration","-of","json",video]))
    assert {s["codec_type"] for s in metadata["streams"]}=={"video","audio"}
    decoded = subprocess.check_output(["ffmpeg","-nostdin","-v","error","-xerror","-i",video,
        "-map","0:v","-map","0:a","-progress","pipe:1","-f","null","-"],text=True)
    final = dict(line.split("=",1) for line in decoded.splitlines() if "=" in line)
    assert final["progress"]=="end" and int(final["frame"])==frames, final
    return dict(clip=clip,frames=frames,lanes=len(animation["lanes"]),keys=sum(len(l["keyframes"]) for l in animation["lanes"]),
                frame=key["frame"],before=old,after=key["value"],streams=metadata["streams"])


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--core",type=Path,required=True)
    parser.add_argument("--recording",type=Path,required=True)
    parser.add_argument("--clip",default="Studio Take")
    parser.add_argument("model",type=Path)
    args=parser.parse_args()
    if not __debug__:
        parser.error("Enable assertions")
    before=digest(args.model)
    args.core=args.core.resolve()
    result=export_take(args.core,[args.model],args.recording)
    source=Path(result["files"][0])
    original=digest(source)
    report=edit(args.core,source,args.clip,source.parent)
    assert original==digest(source) and before==digest(args.model)
    (source.parent/"verified.json").write_text(json.dumps(report,indent=2)+"\n",encoding="utf-8")
    print("PASS",report)


if __name__=="__main__":
    main()
