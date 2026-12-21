"""Measure completed draws in Studio's separate viewer. Alternate a 540p baseline with the candidate."""
import argparse
from collections import defaultdict
import json
import math
import os
from pathlib import Path
import platform
import re
import statistics
import subprocess
import sys
import tempfile
import time

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import verify


TRACKERS = """
window.samples=[]
window.tracks=[]
const capture=navigator.mediaDevices?.getUserMedia.bind(navigator.mediaDevices)
if (capture) navigator.mediaDevices.getUserMedia=async options=>{
    const stream=await capture(options)
    tracks.push(...stream.getTracks())
    return stream
}
window.Worker=class extends Worker {
    constructor(url,...args) {
        super(url,...args)
        if (!String(url).endsWith('/vision.js')) return
        this.addEventListener('message',({data})=>{
            if (data.error) throw Error('Tracker failed')
            if (data.ready) return
            const t=performance.now()
            samples.push({time:performance.timeOrigin+t,group:this.group,ms:t-this.sent,
                face:!!data.matrix,pose:!!data.pose,hands:!!data.hands?.length})
        })
    }
    postMessage(data,...args) {
        if (data.init) this.group=data.group||(data.body?'combined':'face')
        if (data.image) this.sent=performance.now()
        return super.postMessage(data,...args)
    }
}
"""

VIEWER = """
actors=>{
    const ctx=document.getElementById('stage').getContext('2d')
    const draw=ctx.drawImage, clear=ctx.clearRect
    let layers=0
    window.draws=[]
    ctx.clearRect=function(...args){layers=0;return clear.apply(this,args)}
    ctx.drawImage=function(image,...args){
        draw.call(this,image,...args)
        if (++layers===actors) draws.push({t:performance.now(),side:image.width})
    }
}
"""

CHECK_VIEW = """
async () => {
    const c=document.getElementById('stage')
    const rgba=c.getContext('2d').getImageData(0,0,c.width,c.height).data
    let visible=0,clear=0
    for(let i=3;i<rgba.length;i+=4){if(rgba[i])visible++;else clear++}
    const token=new URLSearchParams(location.hash.slice(1)).get('view')
    const options={method:'POST',headers:{Authorization:'Bearer '+token}}
    const denied=(await fetch('/info',options)).status===403
    const response=await fetch('/view',options)
    if (!token || !denied || response.status!==200) return null
    const bytes=new Uint8Array(await response.arrayBuffer()), split=bytes.indexOf(10)
    const header=JSON.parse(new TextDecoder().decode(bytes.subarray(0,split)))
    if (typeof header==='number') {
        const frame=JSON.parse(new TextDecoder().decode(bytes.subarray(split+1)))
        if (Object.keys(frame).sort().join()!=='background,layers' ||
            frame.layers.some(l=>Object.keys(l).sort().join()!=='effect,image')) return null
    } else if (Object.keys(header).sort().join()!=='background,effects,height,phase,seq,size,width' ||
        bytes.length!==split+1+header.size**2*4*header.effects.length) return null
    const gl=document.createElement('canvas').getContext('webgl')
    const ext=gl?.getExtension('WEBGL_debug_renderer_info')
    return {visible,clear,canvas:[c.width,c.height],
        webgl:gl?.getParameter(ext?.UNMASKED_RENDERER_WEBGL??gl.RENDERER)??null}
}
"""


def resources():
    """Estimate Linux descendant CPU and summed RSS. Shared pages can count more than once."""
    if sys.platform != "linux":
        return None
    children = defaultdict(list)
    for path in Path("/proc").glob("[0-9]*/stat"):
        try:
            fields = path.read_text().rsplit(")", 1)[1].split()
            children[int(fields[1])].append((int(path.parent.name), int(fields[11])+int(fields[12]), int(fields[21])))
        except (OSError, UnicodeError):
            continue
    pending = [os.getpid()]
    ticks = {}
    pages = 0
    while pending:
        for pid, cpu, rss in children[pending.pop()]:
            pending.append(pid)
            ticks[pid] = cpu
            pages += rss
    return time.monotonic(), ticks, round(pages*os.sysconf("SC_PAGE_SIZE")/2**20), os.getloadavg()[0]


def p95(values):
    return round(sorted(values)[math.ceil(.95*len(values))-1], 2)


def measure(desk, viewer, args, height):
    before = resources()
    start, duration, draws = viewer.evaluate("""async ms=>{
        draws.length=0
        const t=performance.now()
        await new Promise(resolve=>setTimeout(resolve,ms))
        return [performance.timeOrigin+t,performance.now()-t,draws.map(d=>[d.t-t,d.side])]
    }""", args.seconds*1000)
    after = resources()
    samples = desk.evaluate("([a,b])=>samples.filter(s=>s.time>=a&&s.time<b)", [start, start+duration])
    assert len(draws) >= 2 and all(side == args.size for _, side in draws), "Missing draws or wrong layer size"
    times = [t for t, _ in draws]
    intervals = [b-a for a, b in zip(times, times[1:])]
    view = viewer.evaluate(CHECK_VIEW)
    assert view and view["visible"] > 100 and view["clear"] > 100, "Blank, opaque or unprotected viewer"
    assert view["canvas"] == [height*16//9, height], "Wrong program resolution"
    timings = defaultdict(list)
    for sample in samples:
        timings[sample["group"]].append(sample["ms"])
    expected = {"demo": [set()], "face": [{"face"}], "full": [{"face", "body"}, {"combined"}]}
    assert set(timings) in expected[args.mode], "Missing or unexpected detector group"
    seconds = duration/1000
    view.update(seconds=round(seconds, 4), frames=len(times), fps=round(len(times)/seconds, 2),
                p95_interval_ms=p95(intervals), draws_ms=[round(t, 2) for t in times],
                detections={k: sum(s[k] for s in samples) for k in ("face", "pose", "hands")},
                trackers={k: dict(count=len(ms), hz=round(len(ms)/seconds, 2), p95_ms=p95(ms),
                                  ms=[round(t, 2) for t in ms]) for k, ms in timings.items()})
    if before and after:
        ticks = sum(t-before[1].get(pid, 0) for pid, t in after[1].items())
        view.update(cpu_percent=round(100*ticks/os.sysconf("SC_CLK_TCK")/(after[0]-before[0]), 1),
                    rss_mib=[before[2], after[2]], load1=[before[3], after[3]])
    return view


def trial(browser, args, side):
    baseline = side == "baseline"
    height = 540 if baseline else args.height
    folder = args.baseline_bin if baseline else args.bin
    if baseline or args.embedded:
        cmd = [folder/"soul2d-editor", "--studio"]
    else:
        cmd = [sys.executable, "-I", HERE/"host.py", "--core", folder/"soul2d-core"]
    if not baseline:
        cmd.extend(["--height", str(height)])
    if args.assets:
        cmd.extend(["--assets", args.assets])
    cmd.extend(["--no-browser", "--workers", str(args.workers), *args.models])
    errors = []
    with browser.new_context(viewport={"width": 1440, "height": 1024}) as context, tempfile.TemporaryFile() as log:
        context.set_default_timeout(20000)
        context.on("weberror", lambda _: errors.append("browser error"))
        context.on("response", lambda r: errors.append(r.status) if r.status >= 400 and
                   r.url.endswith(("/render", "/view")) else None)
        desk = context.new_page()
        desk.add_init_script(TRACKERS)
        with subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=log, text=True) as app:
            try:
                url = app.stdout.readline().strip()
                if not url.startswith("http://127.0.0.1:") or "/#desk=" not in url:
                    log.seek(0)
                    raise RuntimeError("Studio did not start. " + log.read().decode(errors="replace")[-500:])
                desk.goto(url)
                verify.until(desk, "document.getElementById('gauges').textContent.includes('mapped')")
                desk.select_option("#fps", str(args.fps))
                desk.select_option("#size", str(args.size))
                if len(args.models) == 2:
                    desk.select_option("#actor", "1")
                    desk.select_option("#source", "demo")
                    desk.select_option("#actor", "0")
                with desk.expect_popup() as popup:
                    desk.click("#output")
                viewer = popup.value
                viewer.wait_for_selector("#stage")
                assert viewer.locator("#desk").is_hidden() and url.split("#desk=")[1] not in viewer.url
                viewer.evaluate(VIEWER, len(args.models))
                desk.bring_to_front()
                if args.mode != "demo":
                    desk.check("#webcam")
                    desk.check("#mic")
                    desk.set_checked("#body", args.mode == "full")
                    desk.click("#start")
                    body = " && samples.some(s=>s.pose) && samples.some(s=>s.hands)" if args.mode == "full" else ""
                    verify.until(desk, "samples.some(s=>s.face) && document.getElementById('level').value>0"+body, 45)
                verify.until(viewer, f"draws.length>=2 && draws.at(-1).side==={args.size}")
                desk.wait_for_timeout(2000)
                result = measure(desk, viewer, args, height)
                if args.mode != "demo":
                    desk.click("#stop")
                    assert desk.evaluate("tracks.length>0 && tracks.every(t=>t.readyState==='ended')")
                assert not errors, errors
                viewer.close()
                desk.click("#quit")
                assert app.wait(timeout=15) == 0, "Studio did not exit cleanly"
                log.seek(0)
                assert not re.search(b"Traceback|Fatal Python error", log.read()), "Studio host error"
                return result
            finally:
                if app.poll() is None:
                    app.terminate()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("models", nargs="+", type=Path)
    parser.add_argument("--bin", type=verify.binary_directory, default=verify.ROOT/"out/rust/release")
    parser.add_argument("--embedded", action="store_true", help="Use the candidate editor's embedded host")
    parser.add_argument("--baseline-bin", type=verify.binary_directory, help="Alternate with this editor and core at fixed 540p")
    parser.add_argument("--workers", type=int, choices=range(1, 5), default=4)
    parser.add_argument("--size", type=int, choices=(256, 384, 512, 704, 960, 1080), default=384)
    parser.add_argument("--height", type=int, choices=(540, 1080), default=1080)
    parser.add_argument("--fps", type=int, choices=(15, 30, 60), default=60)
    parser.add_argument("--mode", choices=("demo", "face", "full"), default="demo")
    parser.add_argument("--repeat", type=int, default=5)
    parser.add_argument("--seconds", type=float, default=10)
    parser.add_argument("--inputs", type=Path)
    parser.add_argument("--assets", type=Path)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    if not __debug__ or args.repeat < 1 or not 0 < args.seconds < math.inf:
        parser.error("Enable assertions and use positive durations and repeats")
    if len(args.models) > 2 or (len(args.models) == 2 and args.workers != 1):
        parser.error("Use one actor or two with --workers 1")
    if args.mode != "demo" and not (args.inputs and args.assets):
        parser.error("Tracking needs --inputs and --assets")
    if args.baseline_bin and args.size == 1080:
        parser.error("The baseline supports avatar sizes up to 960")
    if args.output.exists():
        parser.error("Choose a new output file")
    args.output.parent.mkdir(parents=True, exist_ok=True)
    builds = {"candidate": (args.bin, args.embedded)}
    if args.baseline_bin:
        builds = {"baseline": (args.baseline_bin, True), **builds}
    suffix = ".exe" if os.name == "nt" else ""
    hashes = {side: {name: verify.digest(folder/(name+suffix)) for name in
                     (["soul2d-core", "soul2d-editor"] if embedded else ["soul2d-core"])}
              for side, (folder, embedded) in builds.items()}
    models = list(map(verify.digest, args.models))
    runs = []
    if not args.embedded:
        hashes["candidate"].update({p.name: verify.digest(p) for p in HERE.iterdir()
                                    if p.suffix in (".js", ".html", ".css") or p.name in ("host.py", "signals.py")})
    report = dict(model_sha256=models, binary_sha256=hashes, embedded=args.embedded,
                  system=platform.platform(), cpus=os.cpu_count(), workers=args.workers, mode=args.mode,
                  size=args.size, target_fps=args.fps, requested_seconds=args.seconds, runs=runs, summary={})
    with tempfile.TemporaryDirectory() as folder, verify.sync_playwright() as pw:
        media = verify.media(Path(folder), args.inputs.resolve() if args.mode != "demo" else None)
        with pw.chromium.launch(args=media) as browser:
            report["browser"] = browser.version
            for i in range(args.repeat):
                for side in builds:
                    row = trial(browser, args, side)
                    assert models == list(map(verify.digest, args.models)), "Source model changed"
                    runs.append(dict(side=side, repeat=i+1, **row))
                    print(i+1, side, row["canvas"], row["fps"], "fps, p95", row["p95_interval_ms"], "ms", flush=True)
    for side in builds:
        fps = [r["fps"] for r in runs if r["side"] == side]
        report["summary"][side] = dict(median_fps=statistics.median(fps), range_fps=[min(fps), max(fps)])
    with args.output.open("x", encoding="utf-8") as out:
        json.dump(report, out, allow_nan=False)
        out.write("\n")


if __name__ == "__main__":
    try:
        main()
    except Exception as error:
        raise SystemExit(re.sub(r"http://127\.0\.0\.1:\d+/\S*", "[local Studio]", str(error))) from None
