"""Run against saved INX fixtures in Chromium with virtual media devices and a loopback sender."""
import argparse
import array
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
import hashlib
import json
import math
from pathlib import Path
import socket
import struct
import subprocess
import sys
import tempfile
import time
import wave

from playwright.sync_api import sync_playwright

ROOT = Path(__file__).resolve().parents[2]


def binary_directory(value):
    # Joining a name to Path(".") would turn a local executable into a PATH lookup.
    return Path(value).absolute()


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def media(folder, inputs):
    sound = folder/"voice.wav"
    with wave.open(str(sound), "wb") as stream:
        stream.setparams((1, 2, 48000, 0, "NONE", ""))
        stream.writeframes(b"".join(struct.pack("<h", int(math.sin(i*math.tau*330/48000)*12000))
                                    for i in range(48000)))
    args = ["--use-fake-device-for-media-stream", "--use-fake-ui-for-media-stream",
            "--use-file-for-fake-audio-capture=" + str(sound)]
    if inputs:
        file = folder/"frames.y4m"
        with file.open("wb") as dest:
            for i, image in enumerate(("portrait.jpg", "pose.jpg", "right_hands.jpg")):
                frame = subprocess.check_output(["ffmpeg", "-loglevel", "error", "-i", str(inputs/image), "-vf",
                    "scale=640:480:force_original_aspect_ratio=decrease,pad=640:480:(ow-iw)/2:(oh-ih)/2,format=yuv420p",
                    "-frames:v", "1", "-f", "yuv4mpegpipe", "-"])
                header, data = frame.split(b"\n", 1)
                if i == 0:
                    dest.write(header+b"\n")
                for _ in range(30):
                    dest.write(data)
        # The file-backed camera can stop producing frames after a GPU buffer shortage.
        # Use shared memory only for this fixture. Keep browser rendering unchanged.
        args.extend(["--use-file-for-fake-video-capture=" + str(file),
                     "--disable-video-capture-use-gpu-memory-buffer"])
    return args


def until(page, expression, timeout=20):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if page.evaluate(expression):
            return
        page.wait_for_timeout(100)
    raise AssertionError((expression, page.inner_text("body")[:650], page.evaluate("window.reads?.slice(-10)")))


def quit_studio(page):
    # The click starts asynchronous cleanup. Closing the context here can cancel the Quit request.
    page.click("#quit")
    page.wait_for_url("about:blank", timeout=10000)


def stream_destination():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return f"rtmp://127.0.0.1:{sock.getsockname()[1]}/live"


@contextmanager
def receiver(server, path, progress=None):
    cmd = ["ffmpeg", "-nostdin", "-v", "error"]
    if progress is not None:
        cmd.extend(["-stats_period", "0.25", "-progress", progress])
    cmd.extend(["-listen", "1", "-timeout", "35", "-analyzeduration", "500000", "-i", server,
                "-map", "0:v:0", "-map", "0:a:0", "-c", "copy", "-flush_packets", "1", path])
    with subprocess.Popen(cmd, stderr=subprocess.DEVNULL) as proc:
        try:
            yield proc
        finally:
            if proc.poll() is None:
                proc.terminate()
                try:
                    proc.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    proc.kill()


def loopback(recording):
    ffmpeg = ["ffmpeg", "-nostdin", "-v", "error", "-xerror"]
    samples = array.array("h",subprocess.check_output([*ffmpeg, "-i", recording, "-vn", "-ac", "1",
        "-ar", "16000", "-f", "s16le", "-"],timeout=15))
    if sys.byteorder != "little":
        samples.byteswap()
    peaks = [max(map(abs,samples[i:i+320])) for i in range(0,len(samples),320)]
    spans = [i for i in range(3,len(peaks)-11) if max(peaks[i:i+9])<100
             and max(peaks[:i])>500 and max(peaks[i+9:])>500]
    assert spans and spans[-1]-spans[0]>12, "Expected two silent gaps between audible microphone tones"
    packet = subprocess.check_output([*ffmpeg, "-i", recording, "-t", "1", "-c:v", "mpeg2video",
        "-r", "25", "-pix_fmt", "yuv420p", "-c:a", "mp2", "-f", "mpegts", "pipe:1"], timeout=15)
    assert 0 < len(packet) < 16*1024*1024
    # On Windows, exiting the sender process can reset TCP with bytes still in flight.
    # Own both endpoints until the receiver has consumed the entire FFmpeg output.
    with socket.create_server(("127.0.0.1", 0)) as listener, \
            socket.create_connection(listener.getsockname(), timeout=10) as sender:
        listener.settimeout(10)
        conn, _ = listener.accept()
        with conn, ThreadPoolExecutor(max_workers=1) as pool:
            conn.settimeout(10)
            sent = pool.submit(sender.sendall, packet)
            data = bytearray()
            while len(data) < len(packet) and (chunk := conn.recv(65536)):
                data.extend(chunk)
            sent.result()
            assert data == packet, "Incomplete MPEG-TS transfer"
    decoded = subprocess.check_output([*ffmpeg, "-f", "mpegts", "-i", "pipe:0", "-map", "0:v:0",
                                       "-map", "0:a:0", "-f", "framemd5", "-"], input=data, timeout=15)
    for index in (b"0,", b"1,"):
        assert sum(line.startswith(index) for line in decoded.splitlines()) >= 5
    print("PASS local transport and decode of program video and microphone", flush=True)


def rapid_capture(page, folder):
    existing = set(folder.glob("*/program.webm"))
    changes = [("background", color) for color in ("dark", "blue") * 3]
    changes += [("height", str(height)) for height in (1080, 540) * 3]
    for key, value in changes:
        assert page.evaluate("""([key, value])=>{
            const select=document.getElementById(key)
            select.value=value
            select.dispatchEvent(new Event('change'))
            return document.getElementById('capture').disabled && document.getElementById('broadcast').disabled
        }""", [key, value])
        page.click("#capture")
        until(page, "document.getElementById('capture').textContent==='Stop recording'")
        assert page.evaluate("""()=>{
            document.getElementById('background').dispatchEvent(new Event('change'))
            return !document.getElementById('capture').disabled
        }""")
        page.wait_for_timeout(650)
        page.click("#capture")
        until(page, "!document.getElementById('download').disabled")
        created = set(folder.glob("*/program.webm")) - existing
        assert len(created) == 1
        existing.update(created)
        probe = subprocess.check_output(["ffprobe", "-v", "error", "-select_streams", "v:0", "-count_frames",
            "-show_entries", "stream=width,height,nb_read_frames", "-of", "json", created.pop()])
        stream = json.loads(probe)["streams"][0]
        height = int(page.input_value("#height"))
        assert int(stream["nb_read_frames"]) > 1 and (stream["width"], stream["height"]) == (height*16//9, height)


def missing_microphone(page):
    # A sound server can move an open stream without ending the track or raising devicechange.
    page.click("#devices")
    until(page, "document.getElementById('microphoneId').options.length>1")
    page.select_option("#microphoneId", index=1)
    tracking = page.is_checked("#webcam")
    page.check("#mic")
    page.click("#start")
    until(page, "document.getElementById('level').value>.01")
    # Staging a different input must not change which device is being monitored.
    page.select_option("#microphoneId", "")
    page.evaluate("""()=>{
        const list=navigator.mediaDevices.enumerateDevices.bind(navigator.mediaDevices)
        navigator.mediaDevices.enumerateDevices=async()=>(await list()).filter(d=>d.kind!=='audioinput')
    }""")
    until(page, "deviceTracks.every(t=>t.kind!=='audio'||t.readyState==='ended')", 3)
    until(page, "document.getElementById('mixState').textContent==='No live mic'")
    assert "disconnected" in page.inner_text("#status").lower()
    page.evaluate("delete navigator.mediaDevices.enumerateDevices")
    if tracking:
        assert page.evaluate("deviceTracks.some(t=>t.kind==='video'&&t.readyState==='live')")
        page.evaluate("reads.length=0")
        until(page, "reads.includes('face')")
    page.click("#stop")
    assert page.evaluate("deviceTracks.every(t=>t.readyState==='ended')")


def disconnected_inputs(page):
    page.evaluate("""()=>{
        navigator.mediaDevices.enumerateDevices=async()=>[0,1].flatMap(i=>[
            {kind:'audioinput',deviceId:'microphone'+i},
            {kind:'videoinput',deviceId:'camera'+i}
        ])
    }""")
    page.click("#devices")
    for actor in ("0", "1"):
        page.select_option("#actor", actor)
        for name in ("microphone", "camera"):
            page.select_option("#"+name+"Id", name+actor)
    page.evaluate("()=>{navigator.mediaDevices.enumerateDevices=async()=>[]}")
    page.click("#devices")
    until(page, "document.querySelector('#microphoneId option:checked')?.text==='Disconnected microphone'")
    for actor in ("0", "1"):
        page.select_option("#actor", actor)
        for name in ("microphone", "camera"):
            select = page.locator("#"+name+"Id")
            assert select.input_value() == name+actor, (name, actor, select.input_value())
            assert select.locator("option:checked").inner_text() == "Disconnected "+name
            assert select.locator("option").count() == 2
            select.select_option("")
            assert select.locator("option").count() == 1
    page.evaluate("delete navigator.mediaDevices.enumerateDevices")
    page.select_option("#actor", "0")


def run(page, url, port, args, folder):
    errors, poses, signals, rates = [], [], set(), []
    page.on("pageerror", lambda e: errors.append(str(e)))
    def inspect(req):
        if req.url.endswith("/render"):
            poses.append(json.loads(req.post_data)["actors"])
    page.on("request", inspect)
    def frames(count):
        target = len(poses) + count
        deadline = time.monotonic() + 15
        while len(poses) < target:
            assert time.monotonic() < deadline, "Studio stopped submitting frames"
            page.wait_for_timeout(40)

    page.add_init_script("""window.deviceTracks=[];
        const get=navigator.mediaDevices?.getUserMedia.bind(navigator.mediaDevices);
        if(get) navigator.mediaDevices.getUserMedia=async o=>{
            const stream=await get(o); deviceTracks.push(...stream.getTracks()); return stream;
        };
        const base=Worker;
        window.reads=[];
        window.Worker=class extends base{
            constructor(url){super(url);this.addEventListener('message',({data})=>{
                if(data.matrix)reads.push('face');if(data.pose)reads.push('pose');
                if(data.hands?.length)reads.push('hands');
                if(data.hands?.length===2)reads.push(data.hands.map(h=>h.side).join());
            })}
        };
    """)
    page.goto(url)
    until(page, "document.querySelector('#rate').textContent.includes('fps')")
    assert len(poses[-1])==len(args.models)
    assert page.evaluate("deviceTracks.length")==0
    assert page.evaluate("""async()=>{
        const {Motion,bindings,mapPose}=await import('/motion.js')
        const p=[{name:'Face::Yaw-Pitch',uuid:3,is_vec2:true,min:[-30,-10],max:[20,15],defaults:[0,0]}]
        const values=mapPose({yaw:-1,pitch:1},bindings(p),p)
        if(values[3][0]!==-30 || values[3][1]!==15) return false
        const m=new Motion(),opts={gain:1,smoothing:.04,prediction:.01,spring:true}
        m.calibrate({yaw:.3})
        if(m.sample(0,{yaw:.3},opts).yaw!==0)return false
        const moved=m.sample(.1,{yaw:1},opts)
        if(moved.yaw<.5||moved.hair1===0)return false
        for(let i=2;i<=20;i++)m.sample(i*.05,{},opts)
        return Math.abs(m.state.yaw)<.001 && m.state.eyeL>.999
    }"""
    )
    page.locator("#zoom").evaluate("e=>{e.value=2.7;e.dispatchEvent(new Event('input'))}")
    page.locator("#offset").evaluate("e=>{e.value=-.5;e.dispatchEvent(new Event('input'))}")
    with page.expect_download() as profile:
        page.click("#save")
    path = profile.value.path()
    mapping = json.loads(path.read_bytes())["map"]
    page.locator("#zoom").evaluate("e=>{e.value=1;e.dispatchEvent(new Event('input'))}")
    page.set_input_files("#file", path)
    until(page, "document.querySelector('#notice').textContent==='Profile loaded.'")
    assert float(page.input_value("#zoom")) == 2.7
    for name, value in (("zoom", 1), ("offset", 0)):
        page.locator("#"+name).evaluate("(e, v)=>{e.value=v;e.dispatchEvent(new Event('input'))}", value)
    page.evaluate("""()=>{window.stick=-1;navigator.getGamepads=()=>[{axes:[stick,0,0,0],buttons:[]}]}""")
    page.select_option("#source","pad")
    frames(6)
    left = poses[-1][0]["values"]
    page.evaluate("window.stick=1")
    frames(6)
    if mapping.get("yaw"):
        uid, axis = mapping["yaw"].split(":")
        assert left[uid][int(axis)] < poses[-1][0]["values"][uid][int(axis)]
    page.select_option("#source","demo")
    page.click("#presets button[data-action=wink]")
    frames(3)
    # A valid antialiased portrait can have no fully opaque pixels. Require substantial
    # coverage as well as a transparent background after compositing.
    assert page.evaluate("""()=>{const c=document.querySelector('canvas'),a=c.getContext('2d').getImageData(0,0,960,540).data;
        let empty=0,covered=0;for(let i=3;i<a.length;i+=4){if(!a[i])empty++;if(a[i]>=200)covered++}
        return empty>5000&&covered>2000}""")
    with page.expect_popup() as popup:
        page.click("#output")
    viewer = popup.value
    viewer.wait_for_selector("#stage")
    until(viewer, "document.querySelector('#stage').toDataURL().length>12000")
    assert viewer.locator("#desk").is_hidden()
    assert viewer.evaluate("""async()=> (await fetch('/info',{method:'POST',headers:{
        Authorization:'Bearer '+location.hash.split('=')[1]}})).status""")==403
    page.bring_to_front()
    for height in (1080, 540):
        page.select_option("#height", str(height))
        for target in (page, viewer):
            until(target, f"""(()=>{{const c=document.getElementById('stage')
                if (c.height!=={height} || c.width!=={height*16//9}) return false
                const data=c.getContext('2d').getImageData(0,0,c.width,c.height).data
                for(let i=3;i<data.length;i+=64) if (data[i]>32) return true
                return false}})()""")
    page.select_option("#size","1080")
    frames(2)
    page.select_option("#size","384")
    if args.benchmark:
        page.select_option("#fps","60")
        page.wait_for_timeout(1000)
        rate = viewer.evaluate("""async()=>{
            const ctx=document.querySelector('#stage').getContext('2d')
            const draw=ctx.drawImage
            let count=0
            ctx.drawImage=function(...args){draw.apply(this,args);count++}
            try {
                const start=performance.now()
                await new Promise(resolve=>setTimeout(resolve,5000))
                return count*1000/(performance.now()-start)
            } finally {ctx.drawImage=draw}
        }""")
        print(f"Viewer at size 384 with {args.workers} workers: {rate:.2f} fps", flush=True)
        assert rate>0
        page.select_option("#fps","30")
    page.select_option("#background","green")
    until(viewer, "document.querySelector('canvas').getContext('2d').getImageData(1,1,1,1).data[1]===255")
    viewer.close()
    page.select_option("#background","alpha")
    page.select_option("#source","external")
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sender:
        packet = json.dumps(dict(actor=0,values={"yaw":1,"jawOpen":.95},action="heart")).encode()
        for _ in range(8):
            sender.sendto(packet,("127.0.0.1",port))
            page.wait_for_timeout(90)
    assert any(row[0]["effect"]=="heart" for row in poses)
    if len(args.models)==2:
        assert all(row[1]["effect"]=="" for row in poses)
    page.click("#away")
    frames(2)
    assert poses[-1][0]["effect"]=="away"
    page.click("#away")
    if page.locator("#clip option").count():
        page.select_option("#source","clip")
        frames(3)
        assert poses[-1][0]["frame"] != poses[-2][0]["frame"]
        page.click("#pause")
        frames(3)
        assert poses[-1][0]["frame"]==poses[-2][0]["frame"]
    page.check("#mic")
    if args.inputs:
        page.check("#webcam")
        page.check("#body")
    page.click("#start")
    until(page, "document.getElementById('level').value>.01")
    if args.inputs:
        until(page, "['face','pose','hands'].every(k=>reads.includes(k))", timeout=45)
        # The photo shows the backs of two right hands. hands.js relies on this name.
        until(page, "reads.includes('Right,Right')", timeout=45)
        signals.update(page.evaluate("reads"))
        # The fixture alternates faces, poses and hands. A tracker update between two
        # Playwright calls can invalidate a previously live face.
        until(page, """()=>{
            if (!document.getElementById('status').textContent.includes('Face live')) return false
            document.getElementById('calibrate').click()
            const message=document.getElementById('notice').textContent
            if (message==='Wait for a tracked face before setting neutral.') return false
            if (message!=='Neutral pose set.') throw Error('Calibration failed: '+message)
            return true
        }""")
    if args.output:
        page.screenshot(path=str(args.output))
    rates.append(page.inner_text("#rate"))
    if args.loopback:
        assert page.locator("#capture").is_enabled()
    if page.locator("#capture").is_enabled():
        page.click("#capture")
        until(page, "document.getElementById('capture').textContent==='Stop recording'")
        assert page.locator("#height").is_disabled()
        page.wait_for_timeout(1200)
        page.check("#mute")
        until(page, "document.getElementById('level').value===0")
        page.wait_for_timeout(350)
        page.uncheck("#mute")
        until(page, "document.getElementById('level').value>0")
        page.wait_for_timeout(300)
        page.evaluate("deviceTracks.find(t=>t.kind==='audio'&&t.readyState==='live').dispatchEvent(new Event('ended'))")
        until(page, "document.getElementById('mixState').textContent==='No live mic'")
        page.wait_for_timeout(350)
        page.click("#start")
        until(page, "document.getElementById('level').value>.01")
        page.wait_for_timeout(350)
        page.click("#capture")
        until(page, "!document.getElementById('download').disabled")
        with page.expect_download() as out:
            page.click("#download")
        saved = list((folder/"recordings").glob("*/program.webm"))
        assert len(saved)==1 and saved[0].stat().st_size>1024 and digest(out.value.path())==digest(saved[0])
        take = saved[0].parent
        info = json.loads((take / "session.json").read_bytes())
        rows = [json.loads(line) for line in (take/"poses.jsonl").read_bytes().splitlines()]
        assert info["audio"] and info["frames"]==len(rows)>1
        assert rows[0]["ms"]==0
        assert all(0<=r["ms"]<=info["durationMs"] and len(r["actors"])==len(args.models) for r in rows)
        assert all(a["ms"]<=b["ms"] for a,b in zip(rows,rows[1:]))
        if args.loopback:
            loopback(saved[0])
            page.click("#split")
            until(page, "document.getElementById('recordStatus').textContent.includes('WebM clip(s)')")
            assert len(list(take.glob("clips-*/clip-*.webm")))==1
        if args.take:
            assert page.evaluate("""()=>{
                document.getElementById('editable').click()
                return document.getElementById('capture').disabled
            }"""), "Recording must stay locked while exporting"
            until(page, "document.getElementById('recordStatus').textContent.includes('INX project(s)')",60)
            assert len(list(take.glob("takes-*/*.inx")))==len(args.models)
    page.click("#stop")
    assert page.evaluate("deviceTracks.length>0 && deviceTracks.every(t=>t.readyState==='ended')")
    if args.rapid:
        rapid_capture(page, folder/"recordings")
    missing_microphone(page)
    if len(args.models)==2:
        disconnected_inputs(page)
    assert not errors,errors
    print("PASS",len(poses),"requests",sorted(signals),rates,flush=True)
    quit_studio(page)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("models",type=Path,nargs="+")
    parser.add_argument("--bin",type=binary_directory,default=ROOT/"out/rust/release")
    parser.add_argument("--assets",type=Path)
    parser.add_argument("--inputs",type=Path,help="Directory with the three optional MediaPipe test images")
    parser.add_argument("--output",type=Path)
    parser.add_argument("--embedded",action="store_true")
    parser.add_argument("--rapid", action="store_true", help="Record immediately after twelve scene changes and decode with ffprobe")
    parser.add_argument("--workers",type=int,choices=range(1,5),default=1)
    parser.add_argument("--loopback",action="store_true",help="Check the recording over local TCP with FFmpeg")
    parser.add_argument("--take",action="store_true",help="Export editable performance projects with WAV audio")
    parser.add_argument("--benchmark",action="store_true",help="Measure a single actor in the separate viewer")
    args = parser.parse_args()
    if (args.workers > 1 or args.benchmark) and len(args.models) != 1:
        parser.error("Use a single model with parallel workers or the viewer benchmark")
    if not __debug__ or (args.inputs and not args.assets):
        parser.error("Enable assertions and provide --assets when using --inputs")
    before = list(map(digest,args.models))
    with socket.socket(socket.AF_INET,socket.SOCK_DGRAM) as sock:
        sock.bind(("127.0.0.1",0))
        port = sock.getsockname()[1]
    cmd = ([args.bin/"soul2d-editor","--studio"] if args.embedded else
           [sys.executable,"-I",Path(__file__).with_name("host.py"),"--core",args.bin/"soul2d-core"])
    if args.assets:
        cmd.extend(["--assets",args.assets])
    cmd.extend(["--workers",str(args.workers),"--osc-port",str(port),"--no-browser",*args.models])
    with tempfile.TemporaryDirectory() as temp, sync_playwright() as pw:
        cmd.extend(["--recordings", Path(temp)/"recordings"])
        browser = pw.chromium.launch(args=media(Path(temp),args.inputs))
        # The embedded host can inherit a different console encoding from this test.
        with tempfile.TemporaryFile() as log, subprocess.Popen(
                cmd, stdout=subprocess.PIPE, stderr=log, text=True) as proc:
            try:
                url=proc.stdout.readline().strip()
                assert url.startswith("http://127.0.0.1:")
                page=browser.new_page(viewport={"width":1440,"height":1024})
                page.set_default_timeout(20000)
                run(page,url,port,args,Path(temp))
                status = proc.wait(timeout=12)
                log.seek(0)
                errors = log.read()
                assert status == 0 and b"Traceback" not in errors and b"Fatal Python error" not in errors, errors
            finally:
                if proc.poll() is None:
                    proc.terminate()
                browser.close()
    assert before==list(map(digest,args.models))


if __name__=="__main__":
    main()
