"""Pair independent Studio desks in Chromium and verify consent, motion, rejection and recovery."""
import argparse
from contextlib import ExitStack
import json
import os
from pathlib import Path
import sys
import tempfile
import time

from playwright.sync_api import sync_playwright

sys.path.insert(0, str(Path(__file__).resolve().parent))
from verify import binary_directory, digest, media, until
from verify_performance import operator

PROBE = """
window.track={pcs:[],devices:0,drop:false,frames:0,paused:0,ticks:0,invalid:0}
Object.defineProperty(navigator,'clipboard',{value:{
    writeText:()=>new Promise((resolve,reject)=>track.failCopy=reject)
}})
const nativePC=RTCPeerConnection
window.RTCPeerConnection=class extends nativePC {
    constructor(settings) {
        super(settings)
        track.pcs.push(this)
    }
}
const send=RTCDataChannel.prototype.send
RTCDataChannel.prototype.send=function(data) {
    if (!(data instanceof ArrayBuffer)) track.invalid++
    else {
        const p=new DataView(data)
        if (p.getUint8(0)!==1 || !p.getUint32(2)) track.invalid++
        if (p.byteLength===134 && p.getUint8(1)===0 && p.getUint32(6)) track.frames++
        else if (p.byteLength===10 && p.getUint8(1)===1 && p.getUint32(6)) track.paused++
        else if (p.byteLength===6 && p.getUint8(1)===2) track.ticks++
        else track.invalid++
    }
    if (track.drop) {
        track.delayed??=()=>send.call(this,data)
        return
    }
    track.replay=()=>send.call(this,data)
    return send.call(this,data)
}
const open=navigator.mediaDevices.getUserMedia.bind(navigator.mediaDevices)
navigator.mediaDevices.getUserMedia=(...args)=>{track.devices++;return open(...args)}
"""


def desk(browser, url, errors):
    page = browser.new_page(viewport={"width": 1366, "height": 900}, accept_downloads=True)
    page.set_default_timeout(25000)
    page.add_init_script(PROBE)
    page.on("pageerror", lambda e:errors.append(str(e)))
    page.goto(url)
    until(page, "document.querySelector('#stage').dataset.sequence>0", 60)
    page.select_option("#fps", "15")
    page.select_option("#size", "256")
    page.select_option("#source", "idle")
    page.uncheck("#blink")
    page.locator("#guestPanel").evaluate("e=>e.open=true")
    assert page.evaluate("track.pcs.length===0 && track.devices===0")
    return page


def revoke_pending_copy(host):
    host.click("#invite")
    until(host, "document.querySelector('#peerCode').value.length>0")
    host.click("#copyPeer")
    host.click("#leave")
    host.click("#invite")
    until(host, "document.querySelector('#peerCode').value.length>0")
    host.evaluate("track.failCopy()")
    assert not host.inner_text("#copyStatus") and not host.inner_text("#peerError")
    assert not host.evaluate("document.activeElement.id==='peerCode'")
    host.click("#leave")


def relay(page, port):
    if not port:
        return
    page.locator("#icePanel").evaluate("e=>e.open=true")
    page.fill("#iceServer", f"turn:127.0.0.1:{port}")
    page.fill("#iceUser", "studio-test")
    page.fill("#icePassword", os.environ["SOUL2D_TEST_TURN_PASSWORD"])
    page.check("#relay")


def connect(host, guest, old=None, reject=False, port=None):
    relay(host, port)
    host.click("#invite")
    until(host, "document.querySelector('#peerCode').value.length>0")
    invite = host.input_value("#peerCode")
    data = json.loads(invite)
    assert set(data) == {"v", "id", "expires", "type", "sdp"} and data["type"] == "offer"
    assert [s.split()[0] for s in data["sdp"].splitlines() if s.startswith("m=")] == ["m=application"]
    if reject:
        guest.locator("#icePanel").evaluate("e=>e.open=true")
        guest.fill("#iceServer", "turn:unused.invalid:3478")
        guest.fill("#iceUser", "fake")
        guest.fill("#icePassword", "test")
        guest.check("#relay")
        invalid = [
            (dict(data, expires=1), "Invitation expired"),
            (dict(data, expires=guest.evaluate("Date.now()+435000")), "Invitation not valid yet"),
            (dict(data, sdp=data["sdp"]+"m=video 9 UDP/TLS/RTP/SAVPF 96\r\n"), "Invalid invitation"),
        ]
        for code, reason in invalid:
            guest.fill("#peerInput", json.dumps(code))
            guest.click("#join")
            until(guest, "document.querySelector('#peerError').textContent.length>0")
            message = guest.inner_text("#peerError")
            assert message.startswith(reason) and code["id"] not in message
            assert not guest.input_value("#peerInput") and not guest.input_value("#peerCode")
            assert guest.evaluate("track.pcs.length===0")
            assert guest.is_checked("#relay") and guest.input_value("#iceUser") == "fake"
        guest.uncheck("#relay")
        for field in ("iceServer", "iceUser", "icePassword"):
            guest.fill("#"+field, "")
    relay(guest, port)
    guest.fill("#peerInput", invite)
    guest.click("#join")
    until(guest, "document.querySelector('#peerCode').value.length>0")
    reply = guest.input_value("#peerCode")
    parsed = json.loads(reply)
    assert parsed["id"] == data["id"] and parsed["type"] == "answer"
    if port:
        for code in (data, parsed):
            candidates = [line for line in code["sdp"].splitlines() if line.startswith("a=candidate:")]
            assert candidates and all(" typ relay" in line for line in candidates)
            assert os.environ["SOUL2D_TEST_TURN_PASSWORD"] not in code["sdp"]
    if old or reject:
        wrong = old or json.dumps(dict(parsed, id="0"*32))
        host.fill("#peerInput", wrong)
        host.click("#accept")
        until(host, "document.querySelector('#peerError').textContent.length>0")
        assert host.input_value("#peerCode") == invite
    host.fill("#peerInput", reply)
    host.click("#accept")
    until(guest, "document.querySelector('#peerBadge').textContent==='Ready'")
    until(host, "document.querySelector('#source').value==='remote'")
    for page in (host, guest):
        assert not page.input_value("#peerCode") and not page.input_value("#peerInput")
        assert page.evaluate("track.pcs.at(-1).getTransceivers().length===0 && track.invalid===0")
        if port:
            assert page.is_checked("#relay") and not page.input_value("#icePassword")
            until(page, """(async()=>{
                const stats=await track.pcs.at(-1).getStats()
                const transport=[...stats.values()].find(v=>v.type==='transport')
                const selected=stats.get(transport?.selectedCandidatePairId)
                return stats.get(selected?.localCandidateId)?.candidateType==='relay'
            })()""")
    assert host.is_disabled("#source") and host.is_disabled("#start")
    assert not guest.is_hidden("#share")
    return reply


def expect_return(host, guest):
    until(host, "document.querySelector('#source').value==='idle'")
    until(guest, "document.querySelector('#peerButtons').hidden")
    assert not host.is_disabled("#source") and not host.is_disabled("#start")
    for page in (host, guest):
        assert page.evaluate("track.pcs.every(pc=>pc.connectionState==='closed')")


def exercise(args, host, guest, presenter, visitor):
    requests = []

    def observe(req):
        if req.url.endswith("/render"):
            requests.append(json.loads(req.post_data))

    host.on("request", observe)
    info = host.evaluate("async()=> (await (await import('/stage.js')).post('info')).json()")
    mouth = str(next(p["uuid"] for p in info["actors"][1]["params"] if p["name"] == "ParamMouthOpenY"))

    def shown(speaking):
        start = len(requests)
        deadline = time.monotonic()+25
        while time.monotonic() < deadline:
            host.wait_for_timeout(70)
            if len(requests) <= start:
                continue
            command = requests[-1]
            left, right = command["actors"]
            assert left["effect"] == "away" and right["effect"] == ""
            value = right.get("values", {}).get(mouth, [0])[0]
            if (speaking and value > .75) or (not speaking and value < .05):
                until(host, f"Number(document.querySelector('#stage').dataset.sequence)>={command['seq']}")
                return command["seq"]
        raise AssertionError(("Unexpected guest mouth", speaking, len(requests), host.inner_text("#peerBadge")))

    host.click("#away")
    host.select_option("#actor", "1")
    host.uncheck("#blink")
    host.check("#mic")
    host.click("#start")
    until(host, "document.querySelector('#mixState').textContent.includes('live')")
    assert guest.is_hidden("#invite")
    guest.click("#presets button[data-action=surprise]")
    revoke_pending_copy(host)
    reply = connect(host, guest, reject=True, port=args.relay_port)
    until(host, "document.querySelector('#mixState').textContent==='No live mic'")
    assert guest.evaluate("track.devices===0 && track.frames===0")
    print("PASS opt-in signaling, expired and mismatched codes, no media tracks, local mic release", flush=True)
    shown(False)
    with host.expect_popup() as opened:
        host.click("#output")
    view = opened.value
    until(view, "Number(document.querySelector('#stage')?.dataset.sequence)>0")
    view.evaluate("""()=>{
        const canvas=document.querySelector('#stage')
        window.pixels=()=>new Uint32Array(canvas.getContext('2d')
            .getImageData(0,0,canvas.width,canvas.height).data.buffer)
        window.original=pixels()
    }""")
    guest.click("#share")
    seq = shown(True)
    until(host, "document.querySelector('#peerBadge').textContent.includes('Live')")
    until(guest, "track.frames>=3")
    assert guest.evaluate("track.invalid===0 && track.devices===0 && track.ticks===0")
    assert host.evaluate("track.frames===0 && track.paused===0 && track.invalid===0 && track.ticks>0")
    until(view, f"Number(document.querySelector('#stage').dataset.sequence)>={seq}")
    changes = view.evaluate("""()=>{
        const frame=pixels()
        const width=document.querySelector('#stage').width
        const diff=[0,0]
        for (let i=0;i<frame.length;i++) if (frame[i]!==original[i]) diff[Number(i%width>=width/2)]++
        return diff
    }""")
    assert changes[0] == 0 and changes[1] > 2000, changes
    for page, label in ((host, "host"), (guest, "guest")):
        page.screenshot(path=args.output/(label+".png"))
    status = presenter("studio_status")
    assert [(x["source"], x["away"]) for x in status["actors"]] == [("idle", True), ("remote", False)]
    other = visitor("studio_status")
    assert other["actors"][0]["source"] == "idle"
    for state in (status, other):
        assert state["record"]["state"] == state["broadcast"]["state"] == "idle"
    assert not any(s in json.dumps(status) for s in ("sdp", "candidate", "desk="))
    print("PASS guest-only pixel changes in program", changes, flush=True)
    received = status["actors"][1]
    assert received["clip"] is None and not received["playing"]
    try:
        presenter("studio_play", actor=2, action="clip", name=received["names"]["clips"][0])
    except RuntimeError as error:
        assert "guest_controls_pose" in str(error), error
    else:
        raise AssertionError("A clip took over the performer that a guest moves")
    for action, fields, expression in (("expression", {"name": "smile"}, "smile"), ("stop", {}, "neutral")):
        assert presenter("studio_play", actor=2, action=action, **fields)["state"] in ("applied", "settled", "ended")
        deadline = time.monotonic()+10
        while time.monotonic() < deadline:
            slot = presenter("studio_status")["actors"][1]
            assert slot["source"] == "remote" and slot["clip"] is None and not slot["playing"]
            if slot["expression"] == expression:
                break
            host.wait_for_timeout(100)
        else:
            raise AssertionError("Host could not reset a local expression while receiving the guest")
    shown(True)
    print("PASS host stop clears local expression and keeps receiving movement", flush=True)
    guest.evaluate("track.drop=true")
    until(host, "document.querySelector('#peerBadge').textContent.includes('Signal lost')")
    shown(False)
    guest.evaluate("track.replay()")
    guest.wait_for_timeout(550)
    guest.evaluate("track.delayed()")
    host.wait_for_timeout(180)
    assert "Signal lost" in host.inner_text("#peerBadge")
    shown(False)
    guest.evaluate("track.drop=false")
    shown(True)
    guest.click("#share")
    until(host, "document.querySelector('#peerBadge').textContent.includes('Paused')")
    shown(False)
    guest.click("#share")
    shown(True)
    guest.click("#away")
    shown(False)
    guest.click("#away")
    shown(True)
    print("PASS signal loss, replay rejection, recovery, pause and away", flush=True)
    host.click("#leave")
    expect_return(host, guest)
    shown(False)
    reply = connect(host, guest, old=reply, port=args.relay_port)
    shown(False)
    guest.click("#share")
    shown(True)
    guest.click("#leave")
    expect_return(host, guest)
    shown(False)
    connect(host, guest, old=reply, port=args.relay_port)
    if args.relay_port:
        print("PASS relay-only offers, answers and selected paths on both peers for three connections", flush=True)
    guest.click("#share")
    shown(True)
    counts = guest.evaluate("({motion:track.frames,pauses:track.paused,invalid:track.invalid,devices:track.devices})")
    assert counts["invalid"] == counts["devices"] == 0 and counts["pauses"] >= 2, counts
    if args.host_quits:
        host.click("#quit")
        until(guest, "document.querySelector('#peerButtons').hidden")
        assert guest.evaluate("track.pcs.every(pc=>pc.connectionState==='closed')")
        guest.click("#quit")
        print("PASS host shutdown and guest release", counts, flush=True)
        return
    guest.click("#quit")
    until(host, "document.querySelector('#source').value==='idle'")
    shown(False)
    view.close()
    host.route("**/render", lambda route:route.abort())
    until(host, "document.querySelector('#notice').textContent.includes('Studio disconnected')")
    host.select_option("#actor", "0")
    host.click("#presets button[data-action=smile]")
    assert host.is_disabled("#start") and host.is_disabled("#invite") and host.is_disabled("#join")
    assert host.is_disabled("#capture") and host.is_disabled("#broadcast")
    host.unroute("**/render")
    host.click("#quit")
    print("PASS revoke, guest disconnect, fresh consent and guest shutdown", counts, flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin", type=binary_directory, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--height", type=int, choices=(540, 1080), default=1080)
    parser.add_argument("--host-quits", action="store_true")
    parser.add_argument("--headed", action="store_true")
    parser.add_argument("--relay-port", type=int, help="Loopback TURN port for the studio-test user")
    parser.add_argument("host", type=Path)
    parser.add_argument("second", type=Path)
    parser.add_argument("guest", type=Path)
    args = parser.parse_args()
    if not __debug__:
        parser.error("Enable assertions")
    if args.relay_port is not None and (not 1 <= args.relay_port <= 65535
                                        or not os.getenv("SOUL2D_TEST_TURN_PASSWORD")):
        parser.error("Supply a valid port and set SOUL2D_TEST_TURN_PASSWORD")
    args.workers = 1
    args.assets = None
    args.output = args.output.resolve()
    args.output.mkdir(parents=True)
    models = [args.host, args.second, args.guest]
    before = list(map(digest, models))
    errors = []
    with tempfile.TemporaryDirectory(dir=args.output) as tmp, sync_playwright() as pw, ExitStack() as stack:
        temp = Path(tmp)
        flags = media(temp, None)
        pages = []
        for role, model, extra in (("host", args.second, [args.host]), ("guest", args.guest, [])):
            (temp/role).mkdir()
            settings = argparse.Namespace(**vars(args))
            settings.output = args.output/role
            settings.output.mkdir()
            remote, url = stack.enter_context(operator(settings, temp/role, model, *extra))
            browser = stack.enter_context(pw.chromium.launch(args=flags, headless=not args.headed))
            pages.append((desk(browser, url, errors), remote))
        (host, presenter), (guest, visitor) = pages
        exercise(args, host, guest, presenter, visitor)
    assert not errors, errors
    assert before == list(map(digest, models))
    assert not list(args.output.rglob("Studio-*"))
    print("PASS two independent Studio processes, two Chromium processes and three unchanged models")


if __name__ == "__main__":
    main()
