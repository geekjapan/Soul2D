"""Run two copies of a generated glove rig through the embedded Studio desk and viewer."""
import argparse
from contextlib import closing, contextmanager
import json
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import threading
import time

from playwright.sync_api import sync_playwright
sys.path.insert(0, str(Path(__file__).resolve().parent))
from host import Actor
from verify import binary_directory, digest, media, until
from verify_performance import operator


@contextmanager
def external(port, values):
    stop = threading.Event()

    def send():
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as tx:
            while not stop.wait(.05):
                for actor, pose in enumerate(values):
                    tx.sendto(json.dumps(dict(actor=actor, values=pose)).encode(), ("127.0.0.1", port))
    worker = threading.Thread(target=send)
    worker.start()
    try:
        yield
    finally:
        stop.set()
        worker.join()


def panel(page, name):
    page.locator("#"+name).evaluate("e=>e.open=true")


def slider(page, name, value):
    page.locator("#"+name).evaluate("""(el,x)=>{
        el.value=x
        for (const key of ['input','change']) el.dispatchEvent(new Event(key))
    }""", value)


def bind(page, key, target):
    panel(page, "triggerPanel")
    page.select_option("#trigger", key)
    page.select_option("#destination", target)


def attachment_fade(core, path):
    with closing(Actor(core,path)) as actor:
        parts={name:key for key,name in actor.info["parts"].items()}
        params={p["name"]:str(p["uuid"]) for p in actor.info["params"]}
        image={0:("marker",1,1,bytes([255,0,0,255]))}
        prop=dict(slot=0,node=parts["Glove.L.Palm"],x=0,y=0,size=.11,angle=0,opacity=1,behind=False)
        for opacity in (1,.5,5.78e-8,0):
            values={params["ParamHandLVisible"]:[opacity,0]}
            plain=dict(values=values,zoom=1,offset=0)
            with_prop=actor.frame(dict(plain,props=[prop]),128,image)
            base=actor.frame(plain,128)
            assert (with_prop==base)==(opacity<.001), opacity
    print("PASS hidden, fading and visible hand attachment pixels",flush=True)


def exercise(page, url, remote, port, args):
    commands, errors = [], []
    page.on("pageerror", lambda e: errors.append(str(e)))

    def read(request):
        if request.url.endswith("/render"):
            commands.append(json.loads(request.post_data))

    def wait(predicate, seconds=20):
        deadline = time.monotonic()+seconds
        while time.monotonic()<deadline:
            if commands and predicate(*commands[-1]["actors"]):
                seq = commands[-1]["seq"]
                until(page, f"Number(document.querySelector('#stage').dataset.sequence)>={seq}")
                return seq
            page.wait_for_timeout(35)
        raise AssertionError((errors, page.inner_text("#notice"), page.inner_text("#limbs"),
                              commands[-1]["seq"] if commands else 0))

    page.on("request", read)
    page.goto(url)
    until(page, "Number(document.querySelector('#stage').dataset.sequence)>0")
    page.select_option("#size", str(args.size))
    page.select_option("#fps", "15")
    info = page.evaluate("async()=> (await (await import('/stage.js')).post('info')).json()")
    parts = {v:k for k,v in info["actors"][0]["parts"].items()}
    controls = {p["name"].removeprefix("Param"):str(p["uuid"]) for p in info["actors"][0]["params"]}
    assert "Glove.L.Palm" in parts and "Wave" in info["actors"][0]["clips"]
    panel(page,"triggerPanel")
    assert "All body controls" in page.text_content("#limbs"), (page.text_content("#limbs"),errors)
    for i in range(2):
        page.select_option("#actor", str(i))
        page.select_option("#source", "external")
        page.uncheck("#blink")
        slider(page, "smoothing", 0)
        slider(page, "prediction", 0)
    page.select_option("#actor", "0")

    def val(command, key):
        return command.get("values",{}).get(controls[key],[0])[0]

    def independent(a,b):
        return (val(a,"IndexL")>.95 and val(a,"HandLVisible")>.95 and val(a,"ElbowL")>.68
                and val(b,"LittleR")>.9 and val(b,"HandRVisible")>.95 and val(b,"WristR")<-.65
                and val(b,"HandLVisible")==0 and val(a,"HandRVisible")==0)

    wait(independent)
    panel(page, "outfitPanel")
    page.fill("#outfitName", "Light")
    target = parts.get("Front.Ribbon", parts["Glove.L.Cuff"])
    page.select_option(f'#parts select[name="{target}"]',"false")
    page.click("#storeOutfit")
    wait(lambda a,b:a.get("visibility")=={target:False} and "visibility" not in b)
    panel(page, "propPanel")
    page.set_input_files("#propFile", args.image)
    until(page,"document.querySelector('#propStatus').textContent==='PNG added.'")
    name = page.locator("#prop option").first.inner_text()
    slider(page,"prop-x",-.35)
    slider(page,"prop-y",-.32)
    slider(page,"prop-size",.16)
    wait(lambda a,b:bool(a.get("props")) and a["props"][0]["x"]==-.35 and "props" not in b)
    bind(page,"cue1","prop/"+name)
    bind(page,"cue2","reset")
    bind(page,"cue3","outfit/Light")
    bind(page,"openL","expression/smile")

    with page.expect_popup() as popup:
        page.click("#output")
    view = popup.value
    view.wait_for_selector("#stage")
    if args.headed:
        # Playwright forces document.hasFocus() in every tab. Verify the foreground window on X11.
        page.evaluate("document.title='Soul2D Test Desk'")
        view.evaluate("document.title='Soul2D Test Output'")
        page.bring_to_front()
        active=["xdotool","getwindowfocus","getwindowname"]
        page.wait_for_timeout(300)
        assert "Soul2D Test Desk" in subprocess.check_output(active,text=True)
    view.bring_to_front()
    until(view,"Number(document.querySelector('#stage').dataset.sequence)>0")
    if args.headed:
        view.wait_for_timeout(300)
        assert "Soul2D Test Output" in subprocess.check_output(active,text=True)
    assert view.evaluate("""async()=> (await fetch('/props',{method:'POST',
        headers:{Authorization:'Bearer '+location.hash.split('=')[1]},body:'{}'})).status===403""")

    def marker(seq, on):
        until(view, f"Number(document.querySelector('#stage').dataset.sequence)>={seq}")
        until(view, """(()=>{const c=document.querySelector('#stage'),h=c.height
            const p=c.getContext('2d').getImageData(c.width/4-.35*h,h*.18,8,8).data
            return p[3]"""+(">245" if on else "<10")+"})()")

    marker(commands[-1]["seq"],True)
    with socket.socket(socket.AF_INET,socket.SOCK_DGRAM) as tx:
        tx.sendto(b"/studio/0/cue1\0\0,i\0\0\0\0\0\1",("127.0.0.1",port))
        marker(wait(lambda a,b:"props" not in a and independent(a,b)),False)
        tx.sendto(b'{"actor":0,"action":"cue2"}',("127.0.0.1",port))
        wait(lambda a,b:"visibility" not in a)
    for action in ("cue1","cue3"):
        assert remote("studio_play",actor=1,action=action)["state"] in ("applied","settled","ended")
    marker(wait(lambda a,b:"props" in a and "visibility" in a and "props" not in b),True)
    if args.headed:
        assert "Soul2D Test Output" in subprocess.check_output(active,text=True)
    assert remote("studio_status")["actors"][1]["source"]=="external"
    print("PASS separate finger values, outfit, viewer pixels, OSC, JSON and MCP",
          "with confirmed desk focus loss" if args.headed else "in headless mode",flush=True)

    page.bring_to_front()
    panel(page,"propPanel")
    page.select_option("#anchor",parts["Glove.L.Palm"])
    slider(page,"prop-size",.08)
    slider(page,"prop-x",0)
    slider(page,"prop-y",0)
    slider(page,"prop-angle",25)
    slider(page,"prop-opacity",.85)
    page.check("#behind")
    page.set_input_files("#propFile",args.image)
    until(page,"document.querySelector('#prop').length===2")
    page.click("#backward")
    wait(lambda a,b:[x["slot"] for x in a.get("props",[])]==[1,0])
    page.click("#deleteProp")
    until(page,"document.querySelector('#prop').length===1")
    page.uncheck("#behind")
    panel(page,"mixPanel")
    page.fill("#mixName","Hello")
    page.select_option("#mixClip","Wave")
    page.click("#selectBody")
    page.check("#mixLoop")
    page.click("#storeMix")
    wait(lambda a,b:independent(a,b) and "layers" in a and "layers" not in b)
    layer=commands[-1]["actors"][0]["layers"][0]
    assert controls["WristL"]+":0" in layer["targets"]
    assert all(controls[x]+":0" not in layer["targets"] for x in ("EyeLOpen","MouthOpenY"))
    bind(page,"cue4","mix/Hello")
    with page.expect_download() as saved:
        page.click("#save")
    profile=saved.value.path()
    contents=profile.read_bytes()
    data=json.loads(contents)
    assert data["version"]==3 and len(data["pictures"])==1 and data["pictures"][0]["url"].startswith("data:image/png;")
    assert "props" in data["wardrobe"] and b"propVersion" not in contents
    page.select_option("#actor","1")
    assert page.locator("#prop option").count()==0
    assert page.locator("#looks button").count()==0 and page.locator("#linked button").count()==0
    page.select_option("#actor","0")
    page.click("#deleteProp")
    until(page,"document.querySelector('#prop').length===0")
    page.set_input_files("#file",profile)
    until(page,"document.querySelector('#profileStatus').textContent==='Profile loaded.'")
    assert page.locator("#linked button").count()==5
    wait(lambda a,b:bool(a.get("props")) and a["props"][0]["node"]==int(parts["Glove.L.Palm"]))
    assert commands[-1]["actors"][0]["props"][0]["opacity"]==.85
    corrupted=dict(data,pictures=[dict(slot=0,url="data:image/png;base64,AAAA")])
    page.set_input_files("#file",dict(name="bad.json",mimeType="application/json",buffer=json.dumps(corrupted).encode()))
    until(page,"document.querySelector('#profileStatus').textContent.includes('Invalid')")
    assert page.input_value("#anchor")==parts["Glove.L.Palm"]
    page.locator("#tryTrigger").focus()
    page.keyboard.press("q")
    wait(lambda a,b:"props" not in a)
    page.keyboard.press("q")
    wait(lambda a,b:"props" in a)
    page.select_option("#source","clip")
    wait(lambda a,b:"clip" in a and bool(a.get("props")) and bool(a.get("visibility")) and "clip" not in b)
    page.select_option("#source","external")
    page.locator("#looks button").first.click()
    wait(lambda a,b:"visibility" not in a and independent(a,b))
    print("PASS prop order, attachment, masked Wave, exclusive playback, profile roundtrip and invalid image rollback",flush=True)
    if args.assets:
        page.check("#webcam")
        page.check("#body")
        page.click("#away")
        page.click("#start")
        until(page,"document.querySelector('#triggerStatus').textContent.includes('smile')",45)
        wait(lambda a,b:a.get("effect")=="away" and b.get("effect")!="away")
        assert remote("studio_status")["actors"][1]["expression"]=="neutral"
        reloaded=json.loads(profile.read_bytes())
        reloaded["wardrobe"]["links"]["openL"]="away"
        page.set_input_files("#file",dict(name="held.json",mimeType="application/json",buffer=json.dumps(reloaded).encode()))
        until(page,"document.querySelector('#profileStatus').textContent==='Profile loaded.'")
        page.wait_for_timeout(1100)
        wait(lambda a,b:a.get("effect")=="away" and b.get("effect")!="away")
        bind(page,"openL","expression/smile")
        page.click("#away")
        wait(lambda a,b:a.get("effect")!="away")
        print("PASS open palm to expression, no unrequested return from Away or change on second performer",flush=True)
    page.screenshot(path=str(args.output/"wardrobe.png"))
    view.locator("#stage").screenshot(path=str(args.output/"view.png"))
    bind(page,"cue5","stop")
    page.select_option("#outfit","Light")
    page.click("#deleteOutfit")
    page.select_option("#mix","Hello")
    page.click("#deleteMix")
    assert "undefined" not in page.inner_text("#linked")
    with page.expect_download() as edited:
        page.click("#save")
    changed=edited.value.path()
    links=json.loads(changed.read_bytes())["wardrobe"]["links"]
    assert links=={"cue1":"prop/"+name,"openL":"expression/smile"}
    page.set_input_files("#file",changed)
    until(page,"document.querySelector('#profileStatus').textContent==='Profile loaded.'")
    print("PASS last outfit and clip removed, surviving links reload",flush=True)
    page.click("#quit")
    assert not errors, errors


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("model",type=Path,help="Generated portrait.inx with both gloves")
    parser.add_argument("--bin",type=binary_directory,required=True)
    parser.add_argument("--output",type=Path,required=True)
    parser.add_argument("--image",type=Path,default=Path(__file__).resolve().parents[2]/"res/logo_256.png")
    parser.add_argument("--assets",type=Path)
    parser.add_argument("--inputs",type=Path)
    parser.add_argument("--size",type=int,default=384)
    parser.add_argument("--height",type=int,default=1080)
    parser.add_argument("--headed",action="store_true",help="Check foreground window with xdotool on X11")
    args=parser.parse_args()
    args.workers=1
    if not __debug__ or bool(args.assets)!=bool(args.inputs):
        parser.error("Use assertions. Supply both --assets and --inputs to exercise the camera.")
    args.output=args.output.resolve()
    args.output.mkdir(parents=True)
    with socket.socket(socket.AF_INET,socket.SOCK_DGRAM) as sock:
        sock.bind(("127.0.0.1",0))
        port=sock.getsockname()[1]
    before=digest(args.model)
    attachment_fade(args.bin/"soul2d-core",args.model)
    values=[dict(handLVisible=1,indexL=1,elbowL=.72,armL=.5,smile=.3),dict(handRVisible=1,littleR=1,wristR=-.7)]
    with tempfile.TemporaryDirectory(dir=args.output) as folder, sync_playwright() as p:
        temp=Path(folder)
        flags=media(temp,args.inputs)
        with operator(args,temp,args.model,"--osc-port",str(port),args.model) as (remote,url), \
             p.chromium.launch(args=flags,headless=not args.headed) as browser, external(port,values):
            page=browser.new_page(viewport={"width":1366,"height":860},accept_downloads=True)
            page.set_default_timeout(25000)
            exercise(page,url,remote,port,args)
    assert digest(args.model)==before


if __name__=="__main__":
    main()
