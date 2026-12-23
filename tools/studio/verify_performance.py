"""Exercise microphone vowels, expressions and a masked animation from a running Studio MCP session."""
import argparse
from contextlib import contextmanager
import json
import math
import os
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
import wave

from playwright.sync_api import sync_playwright
sys.path.insert(0, str(Path(__file__).resolve().parent))
from portrait import Client
from verify import binary_directory, digest, media, until


def prepare(core, model, out):
    with subprocess.Popen([core, "--mcp"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, encoding="utf-8") as proc:
        try:
            call = Client(proc)
            opened = call("open", path=str(model))
            ids = {p["name"].removeprefix("Param"): p["uuid"] for p in opened["model"]["param"]}
            clip = "Sway"
            call("animation_create", name=clip)
            call("animation_set", name=clip, timestep=1/30, length=90)
            for name, peaks in {"BodyAngleX": [0, 10, -10, 10, 0], "EyeLOpen": [0, 0],
                                "MouthOpenY": [0, 0]}.items():
                for i, value in enumerate(peaks):
                    call("animation_key_set", name=clip, axis=0, parameter=ids[name],
                         frame=round(89*i/(len(peaks)-1)), value=value, interpolation="Linear")
            call("save", path=str(out))
            return ids
        finally:
            proc.stdin.close()
            proc.wait(timeout=15)


def vowels(path):
    # Sustained vowels alternate with silence. The last phrase moves up the scale.
    tones = [(770, 1220, 2590), (290, 2300, 3020), (323, 1350, 2680),
             (502, 1920, 2560), (491, 855, 2620)]
    with wave.open(str(path), "wb") as audio:
        audio.setparams((1, 2, 48000, 0, "NONE", ""))
        for pitch, length in [(175, .9), (258, .32)]:
            for i, formants in enumerate(tones):
                freq = pitch if pitch == 175 else pitch + 17*i
                partials = []
                for k in range(1, int(3600/freq)+1):
                    f = k*freq
                    amp = math.prod(c*c / math.hypot(c*c-f*f, f*b)
                                    for c,b in zip(formants,(87,129,155))) / k**.81
                    partials.append((2*math.pi*f/48000, 1.4*k, amp))
                scale = .12*32767 / math.sqrt(.5*sum(a*a for _,_,a in partials))
                frames = int(48000*length)
                def sample(t):
                    gain = min(1, t/600, (frames-t)/600)
                    return round(scale*gain*sum(a*math.sin(w*t+p) for w,p,a in partials))
                audio.writeframes(b"\0\0"*13440 + b"".join(struct.pack("<h", sample(t)) for t in range(frames)))


def check_private_handoff(path):
    if os.name != "nt":
        assert path.stat().st_mode & 0o077 == 0
        return
    # Windows exposes synthetic POSIX mode bits. Inspect the file's inherited read grants
    # in the private temporary directory. The URL itself must stay out of the command.
    shell = Path(os.environ["SystemRoot"])/"System32/WindowsPowerShell/v1.0/powershell.exe"
    check = """
    $ErrorActionPreference = 'Stop'
    $acl = [IO.File]::GetAccessControl($env:STUDIO_TEST_HANDOFF)
    $sid = [Security.Principal.SecurityIdentifier]
    $user = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
    if ($acl.GetOwner($sid).Value -ne $user) { exit 1 }
    # Current user, owner rights, local system and administrators.
    $allowed = @($user, 'S-1-3-4', 'S-1-5-18', 'S-1-5-32-544')
    $readers = $acl.GetAccessRules($true, $true, $sid) | Where-Object {
        $_.AccessControlType -eq 'Allow' -and ($_.FileSystemRights -band 1)
    }
    if (!$readers) { exit 1 }
    foreach ($entry in $readers) {
        if ($entry.IdentityReference.Value -notin $allowed) { exit 1 }
    }
    """
    subprocess.run([shell, "-NoProfile", "-NonInteractive", "-Command", check],
                   env=dict(os.environ, STUDIO_TEST_HANDOFF=str(path.resolve())), timeout=10, check=True)


@contextmanager
def operator(args, temp, project, *extra):
    handoff = temp/"desk"
    command = [args.bin/"soul2d-editor", "--studio", "--mcp", "--exit-with-client", "--no-browser", "--desk-file", handoff,
               "--height", str(args.height), "--workers", str(args.workers), "--recordings", args.output]
    if args.assets:
        command.extend(["--assets", args.assets])
    command.extend([*extra, project])
    with subprocess.Popen(command, encoding="utf-8", stdin=subprocess.PIPE, stdout=subprocess.PIPE) as app:
        try:
            remote = Client(app)
            tools = remote.rpc("tools/list", {})["tools"]
            defined = json.loads(Path(__file__).with_name("tools.json").read_text(encoding="utf-8"))["tools"]
            assert {row["name"] for row in tools} == {tool["name"] for tool in defined if "hosts" not in tool}
            assert not remote("studio_status")["connected"]
            check_private_handoff(handoff)
            yield remote, handoff.read_text(encoding="ascii").strip()
        finally:
            app.stdin.close()
            try:
                app.wait(timeout=12)
            except subprocess.TimeoutExpired:
                app.terminate()
                raise
            assert app.returncode == 0


def configure(page, ids):
    page.click("#expressionPanel summary")
    page.fill("#expressionName", "照れ")
    page.select_option("#expressionAxis", str(ids["Cheek"])+":0")
    page.click("#addAxis")
    page.fill("#expressionValues input[type=number]", ".84")
    page.click("#storeExpression")
    until(page, "document.querySelector('#customPresets button.active')?.textContent==='照れ'")
    page.click("#mixPanel summary")
    page.fill("#mixName", "Dance")
    page.select_option("#mixClip", "Sway")
    page.click("#selectBody")
    page.fill("#mixFade", "1.2")
    selected = page.locator("#mixMask input:checked").evaluate_all("els=>els.map(e=>e.value)")
    assert selected == [str(ids["BodyAngleX"])+":0"], selected
    page.check("#mixLoop")
    page.click("#storeMix")
    until(page, "document.querySelector('#cues button.active')!==null")
    page.click("#cues button.active")
    page.click("#cues button[data-mix]:not(.active)")
    page.wait_for_timeout(1400)
    assert page.locator("#cues button.active").count()==1, "A fading cue should be immediately replayable"
    page.click("#springPanel summary")
    page.select_option("#strand", "cloth")
    page.fill("#frequency", "2.65")
    page.select_option("#drive", "hair1")
    page.click("#speechPanel summary")
    page.select_option("#speech", "vowels")
    with page.expect_download() as item:
        page.click("#save")
    profile = item.value.path()
    data = json.loads(profile.read_bytes())
    assert data["performance"]["expressions"][0]["name"] == "照れ"
    assert data["version"] in (2, 3) and data["performance"]["strands"]["cloth"]["frequency"] == 2.65
    assert data["performance"]["expressions"][0]["values"][str(ids["Cheek"])+":0"] == .84
    assert data["performance"]["mixes"][0]["targets"] == selected
    page.click("#deleteExpression")
    page.click("#deleteMix")
    data["origin"]["yaw"] = .125
    page.set_input_files("#file", dict(name="tuned.json",mimeType="application/json",buffer=json.dumps(data).encode()))
    until(page, "document.querySelector('#notice').textContent==='Profile loaded.'")
    assert page.input_value("#speech") == "vowels"
    assert page.locator("#customPresets button").count() == 1


def perform(page, remote, args):
    page.check("#mic")
    if args.inputs:
        page.check("#webcam")
    page.click("#start")
    until(page, "document.querySelector('#mixState').textContent.includes('live')")
    until(page, "document.querySelector('#vowel').textContent==='A'")
    page.click("#vowels button:text-is('A')")
    until(page, "document.querySelector('#vowels button.active')!==null")
    status = remote("studio_status")
    assert status["connected"] and status["actors"][0]["names"]["mixes"] == ["Dance"], status
    assert "desk=" not in json.dumps(status) and str(args.output) not in json.dumps(status)
    def play(action, **fields):
        assert remote("studio_play", actor=1, action=action, **fields)["state"] in ("applied", "settled", "ended")
    play("expression", name="照れ")
    play("mix", name="Dance")
    until(page, "document.querySelector('#cues button.active')!==null")
    page.click("#capture")
    until(page, "document.querySelector('#capture').textContent.startsWith('Stop')")
    page.wait_for_timeout(700)
    assert remote("studio_status")["record"]["state"] == "recording"
    page.evaluate("window.scrollTo(0,0)")
    page.screenshot(path=str(args.output/"performance.png"))
    history = page.evaluate("""async()=>{
        const samples=[],end=performance.now()+10500
        while(performance.now()<end) {
            samples.push(document.getElementById('vowel').textContent)
            await new Promise(done=>setTimeout(done,60))
        }
        return samples
    }""")
    assert set("AIUEO") | {"silence"} <= set(history), sorted(set(history))
    renders = {}
    def observe(request):
        if request.url.endswith("/render"):
            command = request.post_data_json
            renders[command["seq"]] = command["actors"][0]

    page.on("request", observe)
    page.click("#cues button.active")
    page.wait_for_timeout(1700)
    actor = remote("studio_status")["actors"][0]
    assert actor["source"] == "device" and actor["playing"] == []
    # Other renders can be in flight. Match the frame on stage when the stop click arrives.
    page.locator("#capture").evaluate("""button=>button.addEventListener('click',()=>{
        button.dataset.lastSequence=document.querySelector('#stage').dataset.sequence
    },{once:true,capture:true})""")
    page.click("#capture")
    page.remove_listener("request", observe)
    seq = int(page.get_attribute("#capture", "data-last-sequence"))
    last = renders[seq]
    assert not last.get("clip") and not last.get("layers"), seq
    until(page, "!document.querySelector('#editable').disabled")
    with page.expect_download() as after:
        page.click("#save")
    assert json.loads(after.value.path().read_bytes())["origin"]["yaw"]==.125
    if args.inputs:
        until(page, "document.querySelector('#status').textContent.includes('Face live')", 45)
        page.evaluate("""()=>{
            const [track]=fixtureStream.getAudioTracks()
            track.stop()
            track.dispatchEvent(new Event('ended'))
        }""")
        until(page, "document.querySelector('#status').textContent.includes('Mic disconnected · Face live')")
        until(page, "document.querySelector('#vowel').textContent==='No input'")
        assert page.evaluate("fixtureStream.getVideoTracks()[0].readyState==='live'")
        print("PASS saved neutral after device start and face tracking after microphone loss",flush=True)
    page.click("#stop")
    until(page, "document.querySelector('#vowel').textContent==='No input'")
    play("clip", name="Sway")
    until(page, "document.querySelector('#source').value==='clip'")
    play("stop")
    # Stopping a full clip gives the performer back to the source that ran before it.
    until(page, "document.querySelector('#source').value==='device'")
    page.click("#editable")
    until(page, "!document.querySelector('#editable').disabled", 120)
    print(json.dumps({"observations":{k:history.count(k) for k in set(history)}}),flush=True)
    return last["values"]


def check_take(args, ids, live_values):
    recording, = args.output.glob("Studio-*")
    info = json.loads((recording/"session.json").read_bytes())
    rows = [json.loads(r)["actors"][0]["values"] for r in (recording/"poses.jsonl").read_bytes().splitlines()]
    assert info["audio"] and info["frames"] == len(rows)
    def positions(name):
        return [row[str(ids[name])][0] for row in rows]
    def limits(name):
        values = positions(name)
        return [round(min(values),3),round(max(values),3)]
    peaks = {k:limits(k) for k in ("BodyAngleX","EyeLOpen","MouthOpenY","MouthWidth","MouthRound","Cheek")}
    print(json.dumps({"poseFrames": len(rows), "ranges": peaks}), flush=True)
    assert min(positions("BodyAngleX")) < -6 and max(positions("BodyAngleX")) > 6
    assert rows[-1] == live_values, "Final pose differs from the live controls at recording stop"
    if not args.inputs:
        assert abs(positions("BodyAngleX")[-1]) < .1
    assert min(positions("MouthOpenY")) < .15 and max(positions("MouthOpenY")) > .4
    assert min(positions("MouthWidth")) < -.15 and max(positions("MouthWidth")) > .15
    assert max(positions("MouthRound")) > .5 and max(positions("EyeLOpen")) > .8
    assert max(positions("Cheek")) > .8
    assert any(abs(x)>3 and eye>.6 and jaw>.2 for x,eye,jaw in
               zip(positions("BodyAngleX"),positions("EyeLOpen"),positions("MouthOpenY")))
    assert list(recording.glob("takes-*/*.inx"))
    path = recording/"program.webm"
    info = json.loads(subprocess.check_output(["ffprobe", "-v", "error", "-show_entries",
        "packet=stream_index,pts", "-of", "json", path]))
    for index in (0, 1):
        stamps = [p["pts"] for p in info["packets"] if p["stream_index"] == index]
        assert len(stamps) > 1 and all(b > a for a,b in zip(stamps,stamps[1:]))
        print(json.dumps({"stream":index,"packets":len(stamps),"firstMs":stamps[0],"lastMs":stamps[-1]}))
    subprocess.run(["ffmpeg", "-nostdin", "-v", "error", "-xerror", "-i", path, "-map", "0:v", "-map", "0:a",
                    "-fps_mode", "passthrough", "-enc_time_base:v", "1/1000", "-f", "null", "-"],
                   check=True, timeout=90)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("model", type=Path)
    parser.add_argument("--bin", type=binary_directory, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--inputs", type=Path)
    parser.add_argument("--assets", type=Path)
    parser.add_argument("--workers", type=int, choices=range(1,5), default=3)
    parser.add_argument("--height", type=int, choices=(540,1080), default=1080)
    parser.add_argument("--size", type=int, default=384)
    args = parser.parse_args()
    if not __debug__ or bool(args.inputs) != bool(args.assets):
        parser.error("Enable assertions and supply both or neither of --assets and --inputs")
    args.output = args.output.resolve()
    args.output.mkdir(parents=True)
    project = args.output/"Performance.inx"
    before = digest(args.model)
    ids = prepare(args.bin/"soul2d-core", args.model.resolve(), project)
    original = digest(project)
    with tempfile.TemporaryDirectory(dir=args.output) as folder, sync_playwright() as p:
        temp = Path(folder)
        flags = media(temp, args.inputs)
        vowels(temp/"voice.wav")
        errors = []
        with operator(args, temp, project) as (remote,url), p.chromium.launch(args=flags) as browser:
            page = browser.new_page(viewport={"width":1366, "height":768},accept_downloads=True)
            page.on("pageerror", lambda e: errors.append(str(e)))
            page.set_default_timeout(20000)
            page.add_init_script("""
                const openDevice=navigator.mediaDevices.getUserMedia.bind(navigator.mediaDevices)
                navigator.mediaDevices.getUserMedia=async options=>{
                    const stream=await openDevice(options)
                    if (options.audio) window.fixtureStream=stream
                    return stream
                }
            """)
            page.goto(url)
            until(page, "document.querySelector('#stage').dataset.sequence>0")
            page.select_option("#size", str(args.size))
            page.select_option("#background","dark")
            configure(page,ids)
            live_values = perform(page,remote,args)
            page.click("#quit")
            assert not errors, errors
    check_take(args,ids,live_values)
    assert digest(args.model) == before and digest(project) == original


if __name__ == "__main__":
    main()
