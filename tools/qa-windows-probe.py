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


def verified_msvc(directory):
    expected = {"njc.exe":"24d7e00f379842da9553958e5792ccec95bc7822bbbf54c578a30b54b980433d","soul2d-core.exe":"215f3932aaae02310338c5c44786b8c64a404669fcb613a5f349d76665e1350b","soul2d-editor.exe":"b21f5a9dc1a3b9d61ae26503efe222376047231f95f1297c9e7889acc996f62e"}
    assert {p.name for p in directory.iterdir()} == set(expected)|{"checks.json"}
    assert json.loads((directory/"checks.json").read_bytes()) == expected
    assert all(not (directory/name).is_symlink() and sha(directory/name)==v for name,v in expected.items())
    print("PASS the exact three MSVC executables from run 50968234069")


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


def media(work, directory, size, seconds):
    # Attach existing tracker counters and body/hand controls to the verifier in memory.
    # Leave every application file, synchronization check and deadline intact.
    sys.path.insert(0, str(STUDIO))
    import verify_media
    harness = STUDIO/"verify_media.py"
    code = harness.read_text(encoding="utf-8")

    def patch(old, new):
        nonlocal code
        assert code.count(old) == 1
        code = code.replace(old, new)

    if os.environ.get("PROBE_GPU") == "1":
        patch('with pw.chromium.launch(args=flags)',"with pw.chromium.launch(args=flags+['--enable-gpu'])")
    patch('desk.goto(url)', '''desk.goto(url)
        status=browser.new_browser_cdp_session()
        try:
            features=status.send('SystemInfo.getInfo')['gpu']['featureStatus']
            fields={k:features[k] for k in ('gpu_compositing','2d_canvas','video_encode','webgl','rasterization') if k in features}
        finally:status.detach()
        details=desk.evaluate("""()=>{
            const canvas=document.createElement('canvas')
            const gl=canvas.getContext('webgl2')||canvas.getContext('webgl')
            const e=gl?.getExtension('WEBGL_debug_renderer_info')
            if(!e)return {family:'unavailable'}
            const d=gl.getParameter(e.UNMASKED_RENDERER_WEBGL)
            const family=['SwiftShader','llvmpipe','Microsoft Basic Render','NVIDIA','Apple','AMD','Intel'].find(k=>d.includes(k))||'unknown'
            const api=['Metal','Direct3D11','Direct3D12','Vulkan','OpenGL'].find(k=>d.includes(k))||'unknown'
            gl.getExtension('WEBGL_lose_context')?.loseContext()
            return {family,api}
        }""")
        details.update(fields)
        print('Rendering configuration',details,flush=True)''')
    patch('result = dict(pulses_ms=events, runs=runs,', 'result = dict(graphics=details,pulses_ms=events, runs=runs,')
    patch("desk.add_init_script(SOURCE)", r"""desk.add_init_script(SOURCE+'\n;(()=>{'+benchmark.TRACKERS+'})()')""")
    patch('desk.check("#webcam")', 'desk.check("#webcam")\n            desk.check("#body")')
    patch("desk.evaluate(MARKERS, pulses)", '''verify.until(desk, "samples.some(s=>s.face) && samples.some(s=>s.pose) && samples.some(s=>s.hands)", 45)
        desk.evaluate(MARKERS, pulses)''')
    patch('desk.evaluate("fixture.start=performance.now()")', 'desk.evaluate("samples.length=0;fixture.start=performance.now()")')
    patch("print(row,flush=True)", '''stats=desk.evaluate("""()=>{
                const entries=samples.splice(0)
                return ['face','pose','hands'].map(k=>entries.filter(s=>s[k]).length)
            }""")
            assert all(v>0 for v in stats),stats
            row["detections"]=stats
            row["pending"]={k:v for k,v in desk.evaluate("qa").items() if type(v) in (int,float)}
            print(row,flush=True)''')
    patch('desk.fill("#server", destination)', '''desk.evaluate("""()=>{
                window.qa={state:[],writes:0,maxPending:0,firstLimit:null,firstLoss:null,
                           backlogLosses:0,otherLosses:0,peakLatency:0}
                const now=()=>Math.round(performance.now()-fixture.start)
                const realFetch=window.fetch.bind(window)
                window.fetch=async(path,options)=>{
                    const t=performance.now()
                    const result=await realFetch(path,options)
                    if(path==='/live/chunk' && result.ok){
                        const row=await result.clone().json()
                        const qty=row.pending||0
                        qa.writes++
                        qa.peakLatency=Math.max(qa.peakLatency,Math.round(performance.now()-t))
                        qa.maxPending=Math.max(qa.maxPending,qty)
                        if(qty>=6 && qa.firstLimit===null) qa.firstLimit=now()
                        if(row.state==='lost'){
                            if(qa.firstLoss===null) qa.firstLoss=now()
                            if(row.backlog)qa.backlogLosses++
                            else qa.otherLosses++
                        }
                    }
                    return result
                }
                const target=document.getElementById("liveStatus")
                new MutationObserver(()=>{
                    const state=target.dataset.state
                    if(qa.state[qa.state.length-1]!==state) qa.state.push(state)
                }).observe(target,{attributes:true})
            }""")
            desk.fill("#server", destination)''')
    patch('if destination:\n                assert desk.get_attribute("#liveStatus"', '''if destination:
                print("progress", desk.evaluate("qa"), desk.evaluate("fixture.catchUp()"), flush=True)
                print("recent", len(draws), round(len(draws)*1000/duration, 2), desk.evaluate("samples.length"), flush=True)
                assert desk.get_attribute("#liveStatus"''')
    patch('desk.click("#stop")', '''desk.click("#stop")
        verify.until(desk,"tracks.length>=2 && tracks.every(t=>t.readyState==='ended')")''')
    exec(compile(code, str(harness), "exec"), vars(verify_media))
    target = 60 if size == 384 else 30
    count = max(3, 1+seconds//30)
    destination = work/("size"+str(size)+"-"+os.environ["PROBE_GPU"])
    sys.argv = ["verify_media.py", "--bin", str(directory), "--height", "1080", "--size", str(size),
                "--fps", str(target), "--workers", "4", "--embedded", "--both", "--selected-mic",
                "--inputs", str(work/"inputs"), "--assets", str(work/"inputs/vision"),
                "--drop-live-reply", "--drop-record-reply", "--drop-render-reply",
                "--seconds", str(seconds), "--markers", str(count), "--output", str(destination),
                str(work/"model/portrait.inx")]
    verify_media.main()
    output = dict(selected_fps=target, pixels=size, seconds=seconds, outputs=[])
    for extra, name in enumerate(("sync.json", "receiver-sync.json")):
        row = json.loads((destination/name).read_bytes())
        assert row["render_reply_recovered"] and row["record_reply_recovered"] and row["live_reply_recovered"]
        assert row["video_kbps"] == 3200 and row["rate_control"] == "capped" and row["broadcast_retries"] == 0
        assert len(row["audio_minus_video_ms"]) == count+extra and max(map(abs,row["audio_minus_video_ms"])) <= 80
        if "graphics" in output:
            assert output["graphics"] == row["graphics"]
        output["graphics"] = row["graphics"]
        rows = row["runs"]
        assert len(rows) == (seconds+59)//60
        assert all(min(r["detections"]) > 0 for r in rows)
        assert all(row[k] >= seconds-.5 for k in ("audio_seconds", "video_seconds"))
        output["outputs"].append({k:row[k] for k in (
            "audio_minus_video_ms", "audio_seconds", "video_seconds", "streams", "render_limit", "video_kbps",
            "render_reply_recovered", "record_reply_recovered", "live_reply_recovered", "broadcast_retries")})
    output["minutes"] = [{k:r[k] for k in ("detections","fps","p95_ms","max_ms","seconds","frames")} for r in rows]
    for minute, sample in zip(output["minutes"], rows):
        minute["pending"] = sample["pending"]
        minute["tracking"] = {k:v for k,v in sample["tracking"].items() if type(v) in (int,float)}
    output["gpu_flag"] = os.environ["PROBE_GPU"]
    output["source_hash"] = INPUT_SHA
    (work/"reports"/(str(size)+"-"+os.environ["PROBE_GPU"]+".json")).write_text(json.dumps(output, indent=2), encoding="utf-8")
    print("PASS trial", size, target, seconds, "markers", 2*count+1, flush=True)


def try_media(work, directory, size, seconds):
    # Restrict CI output to summary statistics. No browser URLs or unfiltered logs.
    trial = sp.run([sys.executable, "-I", __file__, "media", work, directory, str(size), str(seconds)],
                   capture_output=True, timeout=seconds+240)
    lines = trial.stdout.decode("utf-8", "replace").splitlines()
    for line in lines:
        if line.startswith(("progress ", "recent ")):
            print(line,flush=True)
        if line.startswith("{'seconds'"):
            stats = ast.literal_eval(line)
            print("Viewer",stats["frames"],stats["fps"],stats["detections"],flush=True)
    if trial.returncode:
        err = trial.stderr.decode("utf-8", "replace")
        print("FAILED trial", size, trial.returncode, flush=True)
        print("stack", re.findall(r'([a-z_]+\.py)", line (\d+)', err)[-8:])
        print("error", re.findall(r"^(\w+(?:Error|Timeout|Exception)):", err, re.M)[-2:])
        for hint in ("Studio disconnected", "Viewer stalled", "Broadcast stopped", "RTMP", "capture", "timeout",
                     "Lost live reply", "Lost record reply", "Lost render", "Virtual face tracking stalled",
                     "Marker", "decoder", "audio_minus_video_ms", "Could not", "ffprobe", "ffmpeg", "selector",
                     "Broadcast fell behind", "live encoder cannot keep up", "storage is too slow", "Signal lost",
                     "Failed to fetch", "Offline", "media upload", "timed out", "does not support", "AssertionError"):
            if hint in err:
                print("observed", hint)
        stamp = re.findall(r'Receiver failed to reach (\d+) ms before Stop, last position (\d+|None) ms', err)
        if stamp:
            print("receiver", stamp)
        flv = work/("size"+str(size)+"-"+os.environ["PROBE_GPU"])/"received.flv"
        if flv.exists():
            d = sp.run(["ffprobe", "-v", "error", "-show_entries", "format=duration,size", "-of",
                        "csv=p=0", flv], capture_output=True, text=True, timeout=15)
            if re.fullmatch(r"[\d.,\s]+", d.stdout):
                print("received", d.stdout.strip())
        for name in ("sync.json", "receiver-sync.json"):
            p = work/("size"+str(size)+"-"+os.environ["PROBE_GPU"])/name
            if p.exists():
                row = json.loads(p.read_bytes())
                print(name, len(row["runs"]), row["audio_minus_video_ms"])
        raise SystemExit(1)
    assert any(line.startswith("PASS trial") for line in lines)
    print("PASS published", size, "seconds", seconds, "with recording and all detectors")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("action", choices=["source","binaries","dependencies","model","media","trial"])
    parser.add_argument("work", type=Path)
    parser.add_argument("directory", type=Path)
    parser.add_argument("size", type=int, choices=[384,512,704], nargs="?")
    parser.add_argument("seconds", type=int, choices=[18,60,600], nargs="?")
    args = parser.parse_args()
    assert __debug__
    work, directory = args.work.resolve(), args.directory.resolve()
    if args.action == "source":
        return verify_source()
    if args.action == "binaries":
        return verified_msvc(directory)
    if args.action == "dependencies":
        return dependencies(work)
    if args.action == "model":
        return model(work, directory)
    if os.name == "nt":
        os.environ["PATH"] = str(work)+os.pathsep+os.environ["PATH"]
        assert Path(shutil.which("ffmpeg")).resolve() == work/"ffmpeg.exe"
    assert args.size and args.seconds
    (media if args.action == "media" else try_media)(work, directory, args.size, args.seconds)


if __name__ == "__main__":
    main()
