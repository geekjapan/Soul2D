"""One-shot verification of the MSVC build on a Windows CI runner using virtual devices only."""
import argparse
import ast
import hashlib
import io
import json
import os
from pathlib import Path
import re
import shutil
import subprocess as sp
import sys
import urllib.request
import zipfile

ROOT = Path(__file__).resolve().parents[1]
STUDIO = ROOT / "tools/studio"
INPUT_SHA = "26ba42ed2b1cc7bab622b9fae6fed370ce0ee214e1f65221b9eb0f42daf674cb"
INPUTS = {
    "portrait": "a6f11efaa834706db23f275b6115058fa87fc7f14362681e6abe14e82749de3e",
    "pose": "c8a830ed683c0276d713dd5aeda28f415f10cd6291972084a40d0d8b934ed62b",
    "right_hands": "4b5134daa4cb60465535239535f9f74c2842aba3aa5fd30bf04ef5678f93d87f",
}


def sha(file):
    return hashlib.sha256(file.read_bytes()).hexdigest()


def verify_source():
    names = ["rust/Cargo.lock", "rust/Cargo.toml"]
    types = {".ttf", ".otf", ".jpg", ".png", ".rs", ".py", ".js", ".css", ".html", ".ico", ".json", ".wgsl", ".bin"}
    for tree in ("rust/src", "tools/studio", "res"):
        names.extend(
            p.relative_to(ROOT).as_posix() for p in (ROOT/tree).rglob("*")
            if p.is_file() and "__pycache__" not in p.parts and not p.name.startswith(".") and p.suffix.lower() in types
        )
    h = hashlib.sha256()
    for name in sorted(names):
        h.update(name.encode() + b"\0" + sha(ROOT/name).encode() + b"\n")
    assert h.hexdigest() == INPUT_SHA, (h.hexdigest(), len(names))
    print("PASS identical build inputs", len(names), INPUT_SHA, flush=True)


def get(url, digest, limit):
    with urllib.request.urlopen(url, timeout=120) as res:
        contents = res.read(limit+1)
    assert len(contents) <= limit and hashlib.sha256(contents).hexdigest() == digest
    return contents


def dependencies(work):
    work.mkdir()
    inputs = work/"inputs"
    inputs.mkdir()
    for name, digest in INPUTS.items():
        (inputs/(name+".jpg")).write_bytes(get("https://storage.googleapis.com/mediapipe-assets/"+name+".jpg", digest, 1<<20))
    sp.run([sys.executable, "-I", STUDIO/"fetch.py", inputs/"vision"], check=True, timeout=300)
    if os.name == "nt":
        release = "ffmpeg-8.0.1-essentials_build"
        data = get("https://github.com/GyanD/codexffmpeg/releases/download/8.0.1/"+release+".zip",
                   "e2aaeaa0fdbc397d4794828086424d4aaa2102cef1fb6874f6ffd29c0b88b673", 110<<20)
        with zipfile.ZipFile(io.BytesIO(data)) as package:
            for name in ("ffmpeg.exe", "ffprobe.exe"):
                (work/name).write_bytes(package.read(release+"/bin/"+name))
        print("PASS pinned FFmpeg and FFprobe")


def model(work, directory):
    sys.path.insert(0, str(STUDIO))
    from broadcast import available_cpus
    assert available_cpus() >= 1
    print("logical CPUs", os.cpu_count(), "available to encoder", available_cpus(), flush=True)
    art, model = work/"art", work/"model"
    sp.run([sys.executable, "-I", ROOT/"tools/qa-portrait.py", art], check=True, timeout=40)
    cmd = [sys.executable, "-EsB", STUDIO/"verify_portrait.py", "--source", art/"iris.png",
           "--guide", art/"guide.json", "--core", directory/("soul2d-core.exe" if os.name == "nt" else "soul2d-core"), model]
    raw = sp.check_output(cmd, timeout=120)
    result = json.loads(raw)
    assert result["layers"] == 38 and result["poses"] == 27 and result["controls"] == 57
    for file in (model/"portrait.inx", model/"layers.psd", model/"controls.csv"):
        assert file.stat().st_size > 0
    from PIL import Image
    with Image.open(art/"iris.png") as illustration:
        result["rgba"] = hashlib.sha256(illustration.convert("RGBA").tobytes()).hexdigest()
        assert result["rgba"] == "870795fe018e3ef417a47fd5a5285aba5dac691373d574d9ff151c6614a5ed59"
    result["sha"] = {f.name:sha(f) for f in [art/"iris.png", model/"portrait.inx", *sorted((model/"poses").glob("*.png"))]}
    assert len(result["sha"]) == 39
    (work/"reports").mkdir()
    (work/"reports"/"portrait.json").write_text(json.dumps(result, indent=2), encoding="utf-8")
    print("PASS 27 poses, 38 layers, 57 controls. Portrait", sha(model/"portrait.inx"), flush=True)


def verified_msvc(directory):
    expected = {"njc.exe":"24d7e00f379842da9553958e5792ccec95bc7822bbbf54c578a30b54b980433d","soul2d-core.exe":"215f3932aaae02310338c5c44786b8c64a404669fcb613a5f349d76665e1350b","soul2d-editor.exe":"b21f5a9dc1a3b9d61ae26503efe222376047231f95f1297c9e7889acc996f62e"}
    assert {p.name for p in directory.iterdir()} == set(expected)|{"checks.json"}
    assert json.loads((directory/"checks.json").read_bytes()) == expected
    assert all(not (directory/name).is_symlink() and sha(directory/name)==v for name,v in expected.items())
    print("PASS the exact three MSVC executables from run 50968234069")


def hour(work, directory, hz):
    """Run the unmodified verifier with synthetic face and mic plus loopback recording."""
    import statistics

    assert hz in (30,60)
    verified_msvc(directory)
    dst = work/("hour"+str(hz))
    cmd = [sys.executable, "-IBu", STUDIO/"verify_media.py", "--bin", directory, "--height", "1080",
           "--size", "384", "--fps", str(hz), "--workers", "4", "--embedded", "--both", "--selected-mic",
           "--inputs", work/"inputs", "--assets", work/"inputs/vision", "--drop-live-reply", "--drop-record-reply",
           "--drop-render-reply", "--seconds", "3600", "--markers", "61", "--output", dst]
    if hz==30:
        cmd.append("--drop-face-reply")
    cmd.append(work/"model/portrait.inx")
    assert shutil.disk_usage(work).free > 6200000000
    proc=sp.run(cmd, capture_output=True, timeout=4400)
    lines=proc.stdout.decode("utf-8","replace").splitlines()
    intervals=[ast.literal_eval(s) for s in lines if s.startswith("{'seconds'")]
    print("Minutes",len(intervals), "target",hz,flush=True)
    for minute,obs in enumerate(intervals,1):
        if minute%10==0 or minute==len(intervals):
            print("Viewer",minute,obs["frames"],obs["fps"],obs["p95_ms"],obs["tracking"]["used"],round(obs["tracking"]["max_gap_ms"],2))
    if proc.returncode:
        err=proc.stderr.decode("utf-8","replace")
        print("stack",re.findall(r'([a-z_]+\.py)", line (\d+)',err)[-7:])
        print("error",re.findall(r"^(\w+(?:Error|Timeout|Exception)):",err,re.M)[-2:])
        for hint in ("Viewer stalled", "Studio disconnected", "Broadcast stopped", "RTMP", "capture", "timeout",
                     "Virtual face tracking stalled", "audio_minus_video_ms", "Marker", "decoder", "ffprobe",
                     "Broadcast fell behind", "live encoder cannot keep up", "storage is too slow", "Signal lost"):
            if hint.lower() in err.lower():
                print("observed",hint)
        raise SystemExit(1)
    a,b=[json.loads((dst/f).read_bytes()) for f in ("sync.json","receiver-sync.json")]
    name="Windows CI"
    row=dict(os=name,target=hz,decoded=[],peak=[],offset=[],fileFps=[],stamps=0)
    assert a['runs']==b['runs'] and len(a['runs'])==60 and a['pulses_ms']==b['pulses_ms'][:61]
    row['seconds']=round(sum(z['seconds'] for z in a['runs']),3)
    assert 3599.5<row['seconds']<3602
    row['fps']=round(sum(z['frames'] for z in a['runs'])/row['seconds'],3)
    row['p95median']=round(statistics.median(q['p95_ms'] for q in a['runs']),3)
    row['maxgap']=max(q['max_ms'] for q in a['runs'])
    last = a['runs'][-1]['tracking']
    assert last['withheld'] == (hz == 30)
    assert (last['recovered_ms'] is not None)==(hz==30)
    if hz==30:assert 0 < last['recovered_ms']<=12000
    samples=[v['tracking'] for v in a['runs']]
    for k in ('sent','replies','used','video_frames','source_frames','delivered_frames'):
        assert all(x[k]<y[k] for x,y in zip(samples,samples[1:])) and samples[0][k]>0,k
    assert all(0<t['max_gap_ms']<=12000 and t['sent']>=t['replies']>=t['used'] for t in samples)
    row['recoveryMs']=round(last['recovered_ms'],2) if hz==30 else None
    row['worstTrackingMs']=round(max(x['max_gap_ms'] for x in samples),2)
    row['fresh']=last['used']
    assert all(not v['paused'] and not v['camera_muted'] for v in samples)
    assert all(v['source_frames']>=v['delivered_frames'] for v in samples)
    row['sourceFrames']=last['source_frames']
    row['deliveredFrames']=last['delivered_frames']
    row['chunksWithPose']=len(samples)
    for i,x in enumerate([a,b]):
        assert x["rate_control"]=="capped" and x["video_kbps"]==3200
        stamp=x["receiver_stop"]
        assert stamp["position_ms"]>=stamp["target_ms"]>3590000 and 0<=stamp["waited_ms"]<12100
        assert x['render_reply_recovered'] and x['live_reply_recovered'] and x['record_reply_recovered'] and x['broadcast_retries']==0
        assert x['target_fps']==hz and x['workers']==4 and x['render_size']==384
        v,s=x['streams']
        assert (v['width'],v['height'],s['sample_rate'])==(1920,1080,'48000')
        assert (v['codec_name'],s['codec_name'])==[('vp9','opus'),('h264','aac')][i]
        assert x['video_seconds']>=3599 and x['bytes']>1000000
        errs=x['audio_minus_video_ms']
        assert len(errs)==len(x['flashes'])==len(x['tones'])==len(x['pulses_ms'])==61+i
        for times in [x['flashes'],x['tones']]:
            assert all(a<b for a,b in zip(times,times[1:]))
        for flash,tone,delta in zip(x['flashes'],x['tones'],errs):
            assert round(round((tone-flash)*48000)/48,3)==delta
        peak=max(map(abs,errs))
        offset=round((x['audio_seconds']-x['video_seconds'])*1000,3)
        assert peak<=80 and abs(offset)<250
        row['stamps']+=len(errs)
        row['peak'].append(peak)
        row['offset'].append(offset)
        row['decoded'].append(x['frames'])
        row['fileFps'].append(round((x['frames']-1)/(x['video_seconds']-float(v.get('start_time','0'))),3))
    assert a['receiver_stop']==b['receiver_stop']
    row['stop']=a['receiver_stop']
    row['limit']=a['render_limit']
    row['rate_kbps']=round(b['bytes']*.008/b['video_seconds'])
    row["input_hash"]=INPUT_SHA
    row["outputs"]=[]
    for record in (a,b):
        fields=("pulses_ms","target_fps","render_size","workers","video_kbps","broadcast_retries","receiver_stop",
                "render_limit","record_reply_recovered","live_reply_recovered","render_reply_recovered",
                "frames","video_seconds","audio_seconds","flashes","tones","audio_minus_video_ms","bytes")
        short={k:record[k] for k in fields}
        short["codecs"]=[x["codec_name"] for x in record["streams"]]
        row["outputs"].append(short)
    row["minutes"]=[{k:v for k,v in x.items() if k in ("seconds","frames","fps","p95_ms","max_ms","tracking","render_limit")} for x in a["runs"]]
    out=work/"reports"/("hour"+str(hz)+".json")
    out.write_text(json.dumps(row,allow_nan=False,indent=1),encoding="utf-8")
    print("PASS hour", hz, row["decoded"],row["fps"],row["stamps"],row["peak"],flush=True)


def main():
    assert __debug__
    parser=argparse.ArgumentParser()
    parser.add_argument("action", choices=["source","binaries","dependencies","model","hour"])
    parser.add_argument("work",type=Path)
    parser.add_argument("directory",type=Path)
    parser.add_argument("hz",type=int,choices=[30,60],nargs="?")
    args=parser.parse_args()
    work,directory=args.work.resolve(),args.directory.resolve()
    if args.action=="source":
        return verify_source()
    if args.action=="binaries":
        return verified_msvc(directory)
    if args.action=="dependencies":
        return dependencies(work)
    if args.action=="model":
        return model(work,directory)
    if os.name=="nt":
        os.environ["PATH"]=str(work)+os.pathsep+os.environ["PATH"]
        assert Path(shutil.which("ffmpeg")).resolve()==work/"ffmpeg.exe"
    hour(work,directory,args.hz)


if __name__=="__main__":
    main()
