"""Publish to a loopback RTMP receiver, interrupt it and decode both sides of the reconnect."""
import argparse
import json
from pathlib import Path
import secrets
import subprocess
import sys
import tempfile
import time

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import verify
import verify_media


def analyze(path, height, background):
    streams = json.loads(subprocess.check_output(["ffprobe", "-v", "error", "-show_entries",
        "stream=codec_type,codec_name,width,height,sample_rate", "-of", "json", path]))["streams"]
    video, = [s for s in streams if s["codec_type"]=="video"]
    audio, = [s for s in streams if s["codec_type"]=="audio"]
    assert video["codec_name"]=="h264" and audio["codec_name"]=="aac", streams
    assert video["height"]==height and video["width"]==height*16//9, video
    pixels = subprocess.check_output(["ffmpeg", "-nostdin", "-v", "error", "-xerror", "-i", path,
        "-an", "-vf", "scale=32:18:flags=area", "-pix_fmt", "rgb24", "-f", "rawvideo", "-"])
    stride = 32*18*3
    expected = {"green":(0,255,0), "blue":(0,0,255)}[background]
    seen = 0
    for i in range(0, len(pixels), stride):
        frame = pixels[i:i+stride]
        if max(abs(a-b) for a,b in zip(frame[:3], expected))>65:
            continue
        if any(max(frame[c::3])-min(frame[c::3])>60 for c in range(3)):
            seen += 1
    assert seen>=5, f"Missing actor on {background} in {path.name}"
    tones, duration = verify_media.tone_times(path)
    assert tones and duration>.25, f"Missing microphone audio in {path.name}"
    return dict(file=path.name, streams=streams, background=background, frames=len(pixels)//stride,
                program_frames=seen, audio_seconds=round(duration, 3), bytes=path.stat().st_size)


def check_argv(pid, key):
    if not Path(f"/proc/{pid}/task").is_dir():
        return None
    pending, count = [str(pid)], 0
    while pending:
        process = Path("/proc")/pending.pop()
        try:
            assert key.encode() not in (process/"cmdline").read_bytes(), "Stream key in process arguments"
            count += 1
            for children in process.glob("task/*/children"):
                pending.extend(children.read_text().split())
        except (FileNotFoundError, ProcessLookupError):
            continue
    return count


def broadcast(args, context, app, url, key):
    server = verify.stream_destination()
    errors, checks = [], []
    context.on("weberror", lambda err: errors.append(str(err.error).replace(key, "[redacted]")))
    context.on("console", lambda msg: errors.append("Stream key in console") if key in msg.text else None)
    context.on("request", lambda req: errors.append("Stream key in URL") if key in req.url else None)
    desk = context.new_page()
    desk.goto(url)
    verify.until(desk, "document.querySelector('#stage').dataset.sequence>0")
    desk.select_option("#size", str(args.size))
    desk.select_option("#background", "green")
    desk.check("#mic")
    if args.inputs:
        desk.check("#webcam")
    desk.click("#start")
    verify.until(desk, "document.getElementById('level').value>.01")
    if args.inputs:
        verify.until(desk, "document.getElementById('status').textContent.includes('Face live')", 40)
    desk.evaluate("document.getElementById('livePanel').open=true")
    assert desk.get_attribute("#streamKey", "type")=="password"
    desk.fill("#server", server)
    status = desk.locator("#liveStatus")
    assert status.get_attribute("data-state")=="idle"
    desk.click("#broadcast")
    assert status.get_attribute("data-state")=="failed" and "stream server and key" in status.inner_text()
    assert desk.evaluate("document.activeElement.id==='streamKey'")
    assert status.evaluate("e=>e.getBoundingClientRect().bottom<=innerHeight+1")
    desk.fill("#streamKey", key)
    desk.fill("#bitrate", "2400")
    assert desk.input_value("#rateControl")=="capped"
    desk.select_option("#rateControl","average")
    status.evaluate("""el=>{
        window.states=[el.dataset.state]
        new MutationObserver(records=>{
            for(const state of [...records.map(r=>r.oldValue), el.dataset.state])
                if(states.at(-1)!==state) states.push(state)
        }).observe(el,{attributes:true,attributeFilter:['data-state'],attributeOldValue:true})
    }""")

    def wait(state, proc=None, path=None):
        deadline = time.monotonic()+30
        while True:
            current = status.get_attribute("data-state")
            if proc:
                assert proc.poll() is None, "RTMP receiver exited early"
            if current==state and (not path or (path.exists() and path.stat().st_size>1024)):
                break
            assert current!="failed" and time.monotonic()<deadline, (
                state, status.inner_text().replace(key, "[redacted]"))
            desk.wait_for_timeout(100)
        if proc:
            checks.append(check_argv(app.pid, key))
            desk.wait_for_timeout(1500)
            assert proc.poll() is None and status.get_attribute("data-state")=="live"
            assert desk.is_disabled("#rateControl") and desk.input_value("#rateControl")=="average"
        for page in context.pages:
            assert key not in page.content() and key not in page.url, "Stream key in page"
            assert not page.input_value("#streamKey"), "Stream key left in password field"
            assert key not in page.evaluate("JSON.stringify([localStorage,sessionStorage])"), "Stream key in storage"
        assert not errors, errors

    first, second = args.output/"first.flv", args.output/"reconnected.flv"
    desk.click("#capture")
    verify.until(desk,"document.getElementById('capture').textContent==='Stop recording'")
    with verify.receiver(server, first) as proc:
        desk.click("#broadcast")
        wait("live", proc, first)
        with desk.expect_download() as profile:
            desk.click("#save")
        assert key not in profile.value.path().read_text(encoding="utf-8"), "Stream key in saved profile"
        with desk.expect_popup() as popup:
            desk.click("#output")
        viewer = popup.value
        viewer.wait_for_selector("#stage")
        verify.until(viewer, "document.querySelector('#stage').dataset.sequence>0")
        assert viewer.evaluate("""async()=> (await fetch('/live/stop',{method:'POST',body:'{}',headers:{
            Authorization:'Bearer '+location.hash.split('=')[1]}})).status""")==403
        desk.bring_to_front()
    wait("retrying")
    assert desk.evaluate("""()=>{
        const background=document.getElementById('background')
        background.value='blue'
        background.dispatchEvent(new Event('change'))
        return !document.getElementById('broadcast').disabled
    }"""), "A broadcast must remain stoppable during a scene change"
    with verify.receiver(server, second) as proc:
        wait("live", proc, second)
        desk.click("#broadcast")
        wait("idle")
        assert proc.wait(timeout=10)==0, "Receiver did not finish after operator stop"
    states = desk.evaluate("states")
    assert "connecting" in states and "stopping" in states, states
    assert desk.is_disabled("#height") and desk.inner_text("#capture")=="Stop recording"
    assert desk.is_enabled("#rateControl")
    desk.click("#capture")
    verify.until(desk,"!document.getElementById('capture').disabled")
    assert desk.is_enabled("#download") and desk.is_enabled("#height"), desk.inner_text("#recordStatus")
    viewer.close()
    desk.click("#stop")
    verify.quit_studio(desk)
    return dict(states=states, processes_checked=checks)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("model", type=Path)
    parser.add_argument("--bin", type=verify.binary_directory, default=verify.ROOT/"out/rust/release")
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--embedded", action="store_true")
    parser.add_argument("--height", type=int, choices=(540,1080), default=540)
    parser.add_argument("--size", type=int, default=384)
    parser.add_argument("--workers", type=int, choices=range(1,5), default=4)
    parser.add_argument("--inputs", type=Path)
    parser.add_argument("--assets", type=Path)
    args = parser.parse_args()
    if not __debug__ or (args.inputs and not args.assets):
        parser.error("Enable assertions and provide --assets with --inputs")
    args.output.mkdir(parents=True, exist_ok=False)
    cmd = ([args.bin/"soul2d-editor", "--studio"] if args.embedded else
           [sys.executable, "-I", HERE/"host.py", "--core", args.bin/"soul2d-core"])
    if args.assets:
        cmd += ["--assets", args.assets]
    cmd += ["--height", str(args.height), "--workers", str(args.workers), "--recordings", args.output,
            "--no-browser", args.model]
    original = verify.digest(args.model)
    key = secrets.token_hex(16)
    with tempfile.TemporaryDirectory() as temp, verify.sync_playwright() as pw:
        flags = verify.media(Path(temp), args.inputs.resolve() if args.inputs else None)
        with pw.chromium.launch(args=flags) as browser, tempfile.TemporaryFile() as log, subprocess.Popen(
                cmd, stdout=subprocess.PIPE, stderr=log, text=True) as app:
            try:
                url = app.stdout.readline().strip()
                assert url.startswith("http://127.0.0.1:")
                with browser.new_context(viewport={"width":1440, "height":1080}) as context:
                    report = broadcast(args, context, app, url, key)
                assert app.wait(timeout=20)==0
                log.seek(0)
                assert key.encode() not in log.read() and key not in app.stdout.read(), "Stream key in Studio logs"
            finally:
                if app.poll() is None:
                    app.terminate()
    assert verify.digest(args.model)==original
    take, = args.output.glob("Studio-*")
    for path in [take/"program.webm", take/"poses.jsonl", take/"session.json",
                 args.output/"first.flv", args.output/"reconnected.flv"]:
        assert key.encode() not in path.read_bytes(), "Stream key in saved output"
    assert verify_media.tone_times(take/"program.webm")[0]
    verify_media.flash_times(take/"program.webm")
    report["captures"] = [analyze(args.output/"first.flv", args.height, "green"),
                          analyze(args.output/"reconnected.flv", args.height, "blue")]
    (args.output/"live.json").write_text(json.dumps(report, indent=2)+"\n", encoding="utf-8")
    print("PASS RTMP publish, reconnect, operator stop and key privacy", report, flush=True)


if __name__=="__main__":
    main()
