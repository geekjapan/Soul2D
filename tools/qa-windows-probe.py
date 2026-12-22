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
INPUT_SHA = "32344a785a67ee618635de29052c7c99ca525f114a494925ef19059db9438a13"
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


def copy_binaries(directory, folder):
    assert os.name == "nt"
    verify_source()
    folder.mkdir()
    hashes = {}
    for name in ("njc.exe", "soul2d-editor.exe", "soul2d-core.exe"):
        src = directory/name
        data = src.read_bytes()
        assert not src.is_symlink() and data[:2] == b"MZ"
        labels = ("workspace", "workspace-slashes", "profile", "users", "users-slashes", "home")
        prefixes = (str(ROOT), ROOT.as_posix(), str(Path.home()), "\\Users\\", "/Users/", "/home/")
        lowered = data.lower()
        matches = []
        for label, prefix in zip(labels, prefixes):
            for encoding in ("utf-8", "utf-16-le"):
                count = lowered.count(prefix.encode(encoding).lower())
                if count:
                    matches.append((label, encoding, count))
        assert not matches, ("Build contains local paths", name, matches)
        hashes[name] = sha(src)
        (folder/name).write_bytes(data)
        print(name, hashes[name])
    (folder/"checks.json").write_text(json.dumps(hashes, indent=2), encoding="utf-8")
    print("PASS three release binaries")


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
    destination = work/("size"+str(size))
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
        rows = row["runs"]
        assert len(rows) == (seconds+59)//60
        assert all(min(r["detections"]) > 0 for r in rows)
        assert all(row[k] >= seconds-.5 for k in ("audio_seconds", "video_seconds"))
        output["outputs"].append({k:row[k] for k in (
            "audio_minus_video_ms", "audio_seconds", "video_seconds", "streams", "render_limit", "video_kbps",
            "render_reply_recovered", "record_reply_recovered", "live_reply_recovered", "broadcast_retries")})
    output["minutes"] = [{k:r[k] for k in ("detections","fps","p95_ms","max_ms","seconds","frames")} for r in rows]
    output["source_hash"] = INPUT_SHA
    (work/"reports"/(str(size)+".json")).write_text(json.dumps(output, indent=2), encoding="utf-8")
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
        flv = work/("size"+str(size))/"received.flv"
        if flv.exists():
            d = sp.run(["ffprobe", "-v", "error", "-show_entries", "format=duration,size", "-of",
                        "csv=p=0", flv], capture_output=True, text=True, timeout=15)
            if re.fullmatch(r"[\d.,\s]+", d.stdout):
                print("received", d.stdout.strip())
        for name in ("sync.json", "receiver-sync.json"):
            p = work/("size"+str(size))/name
            if p.exists():
                row = json.loads(p.read_bytes())
                print(name, len(row["runs"]), row["audio_minus_video_ms"])
        raise SystemExit(1)
    assert any(line.startswith("PASS trial") for line in lines)
    print("PASS published", size, "seconds", seconds, "with recording and all detectors")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("action", choices=["source","copy","dependencies","model","media","trial","binaries","compare"])
    parser.add_argument("work", type=Path)
    parser.add_argument("directory", type=Path)
    parser.add_argument("size", type=int, choices=[384,512,704], nargs="?")
    parser.add_argument("seconds", type=int, choices=[18,60,600], nargs="?")
    args = parser.parse_args()
    assert __debug__
    work, directory = args.work.resolve(), args.directory.resolve()
    if args.action == "source":
        return verify_source()
    if args.action == "copy":
        return copy_binaries(directory, work)
    if args.action == "dependencies":
        return dependencies(work)
    if args.action == "binaries":
        return verified_msvc(directory)
    if args.action == "model":
        return model(work, directory)
    if os.name == "nt":
        os.environ["PATH"] = str(work)+os.pathsep+os.environ["PATH"]
        assert Path(shutil.which("ffmpeg")).resolve() == work/"ffmpeg.exe"
    assert args.size and args.seconds
    if args.action == "compare":
        return compare(work, directory, args.size, args.seconds)
    (media if args.action == "media" else try_media)(work, directory, args.size, args.seconds)


def verified_msvc(directory):
    expected = {"njc.exe":"e6cab8554b0bef6c0b9ecfc6dfb839aac3f950a9b7cda4ae0c2d3f7300a67a8f",
                "soul2d-core.exe":"63f828e4219de80d27348743803573aecaba6752456587cfd1d6361b1ff81208",
                "soul2d-editor.exe":"b13926bf7da84b987b8aece0ac0ba8f2f83336899f115394d9dc064e7337bb8a"}
    assert {p.name for p in directory.iterdir()} == set(expected)|{"checks.json"}
    assert all(not (directory/name).is_symlink() and sha(directory/name)==v for name,v in expected.items())
    print("PASS the exact three MSVC executables from run 50959520529")


def compare(work, directory, size, seconds):
    # Contrasts the embedded control with otherwise identical standalone copies of its Studio sources.
    # Only the selected x264 preset changes in the control group at fixed height.
    verify_source()
    if os.name == "nt":
        verified_msvc(directory)
    config = os.environ["SOUL2D_PROBE"]
    options = {"embedded", "medium", "veryfast", "superfast", "ultrafast", "540p"}
    assert config in options
    base = work/config
    base.mkdir(exist_ok=True)
    folder = base/str(size)
    folder.mkdir()
    print("config", config, "logical CPUs", os.cpu_count(), "size", size, flush=True)
    copied = folder/"tools/studio"
    shutil.copytree(STUDIO, copied, ignore=shutil.ignore_patterns("__pycache__"))
    p = copied/"broadcast.py"
    original = p.read_text(encoding="utf-8")
    assert original.count('("medium", "24")')==1
    if config not in {"embedded", "medium", "540p"}:
        updated = original.replace('("medium", "24")', f'("{config}", "24")')
        p.write_text(updated, encoding="utf-8", newline="\n")
    elif config == "540p":
        assert '("veryfast", "22")' in original
    source = Path(__file__).read_text(encoding="utf-8").split("\ndef verified_msvc")[0]
    if config != "embedded":
        assert source.count('"--embedded", "--both"') == 1
        source = source.replace('"--embedded", "--both"', '"--both"')
    if config == "540p":
        assert source.count('"--height", "1080"') == 1
        source = source.replace('"--height", "1080"', '"--height", "540"')
    source = source.replace('work/("size"+str(size))', 'Path(__file__).parent.parent/("size"+str(size))')
    source = source.replace('(work/"reports"/(str(size)+".json"))',
                            '(work/"reports"/("'+config+'-"+str(size)+".json"))')
    source += '\nif __name__ == "__main__":\n    main()\n'
    runner = folder/"tools/qa-windows-probe.py"
    runner.write_text(source, encoding="utf-8")
    t = sp.run([sys.executable,"-IBu",runner,"trial",work,directory,str(size),str(seconds)],timeout=seconds+300,
               capture_output=True)
    lines = t.stdout.decode("utf-8", "replace").splitlines()
    report = dict(preset=config,size=size,selected_seconds=seconds,logical_cpus=os.cpu_count(),code=t.returncode)
    for line in lines:
        if line.startswith("progress "):
            qa, limit = ast.literal_eval("["+line[9:].replace("} {", "},{")+"]")
            assert set(qa["state"]) <= {"connecting","live","retrying","stalled","idle","stopped","stopping","failed","error"}
            assert all(type(x) in (int, type(None)) for name,x in qa.items() if name!="state")
            assert all(type(x) in (int,type(None)) for x in limit.values())
            report.update(progress=qa,limit=limit)
        if line.startswith("recent "):
            f, rate, observations = line.split()[1:]
            report["viewer"] = [int(f),float(rate),int(observations)]
        if line.startswith(("observed ", "stack ", "FAILED trial", "error ", "received ", "receiver ", "PASS published")):
            print(line, flush=True)
    print("summary", json.dumps(report,sort_keys=True), flush=True)
    (work/"reports"/(config+"-"+str(size)+"-summary.json")).write_text(json.dumps(report), encoding="utf-8")
    raise SystemExit(t.returncode)


if __name__ == "__main__":
    main()
