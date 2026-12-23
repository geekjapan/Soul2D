#!/usr/bin/env python3
"""Check Studio's 30 Hz capture when two draws are close together and the next one is late."""
import argparse
import base64
from pathlib import Path
import sys
import tempfile

from playwright.sync_api import sync_playwright

ORIGIN = "http://127.0.0.1/"
RECORD = """
async vp9=>{
    const {ProgramEncoder,probeVp9}=await import('/webm.js')
    if (vp9) await probeVp9(3200)
    const stage=document.querySelector('canvas')
    const pen=stage.getContext('2d',{alpha:false})
    const audio=new AudioContext({sampleRate:48000})
    const output=audio.createMediaStreamDestination()
    const wave=audio.createOscillator(), gate=audio.createGain()
    wave.frequency.value=880
    gate.gain.value=0
    wave.connect(gate).connect(output)
    wave.start()
    await audio.resume()
    const track=output.stream.getAudioTracks()[0]
    const rec=new ProgramEncoder(stage,track,3200), chunks=[]
    let failure,seq=0
    rec.onerror=({error})=>{failure=error}
    rec.onstop=()=>{}
    rec.ondataavailable=({data})=>chunks.push(data)
    const delay=ms=>new Promise(resolve=>setTimeout(resolve,ms))
    function draw(on) {
        gate.gain.value=on ? .3 : 0
        pen.fillStyle=on?'white':'black'
        pen.fillRect(0,0,48,48)
        rec.present(++seq)
        if (failure) throw failure
    }
    // Warm up the encoder, then submit a black frame at its next deadline.
    const next=async on=>{
        await delay(Math.max(1,Math.ceil(rec.source.nextFrame/1000-performance.now())))
        draw(on)
    }
    await delay(100)
    rec.start(300)
    draw(false)
    let early=0
    for (let i=0;i<4;i++) {
        for (let n=0;n<9;n++) await next(false)
        // Turn on the tone and flash during the same draw, before the next slot.
        await delay(12)
        if (performance.now()<rec.source.nextFrame/1000) early++
        draw(true)
        await delay(105)
        draw(true)
        for (let n=0;n<8;n++) await next(true)
    }
    for (let i=0;i<9;i++) await next(false)
    await rec.stop()
    wave.stop()
    track.stop()
    await audio.close()
    if (failure) throw failure
    const bytes=new Uint8Array(await new Blob(chunks).arrayBuffer())
    let raw=''
    for (let i=0;i<bytes.length;i+=8192) raw+=String.fromCharCode(...bytes.subarray(i,i+8192))
    return {early,media:btoa(raw)}
}
"""


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--studio", type=Path, default=Path(__file__).resolve().parent / "studio")
    studio = parser.parse_args().studio.resolve()
    sys.path.insert(0, str(studio))
    from verify_media import analyze

    def respond(route):
        url = route.request.url
        if url == ORIGIN:
            route.fulfill(body='<canvas width="1920" height="1080"></canvas>', content_type="text/html")
        elif url in (ORIGIN+"webm.js", ORIGIN+"audio.js"):
            route.fulfill(path=studio / url.removeprefix(ORIGIN), content_type="text/javascript")
        else:
            route.abort()

    with tempfile.TemporaryDirectory() as directory, sync_playwright() as pw:
        browser = pw.chromium.launch(args=["--autoplay-policy=no-user-gesture-required"])
        for codec in ("vp8", "vp9"):
            # A fresh page keeps the VP9 support probe local to the second run.
            page = browser.new_page()
            page.route("**/*", respond)
            page.goto(ORIGIN)
            capture = page.evaluate(RECORD, codec == "vp9")
            page.close()
            assert capture["early"] > 0, "No early draws. Repeat with more CPU available."
            path = Path(directory) / (codec + ".webm")
            path.write_bytes(base64.b64decode(capture["media"], validate=True))
            data = analyze(path)
            assert {stream["codec_name"] for stream in data["streams"]} == {codec, "opus"}
            assert len(data["flashes"]) == len(data["tones"]) == 4
            diffs = data["audio_minus_video_ms"]
            print(codec, capture["early"], "early draws, audio minus video in ms", diffs, flush=True)
            assert max(map(abs, diffs)) <= 80
        browser.close()
    print("PASS VP8 and VP9 intermittent redraws")


if __name__ == "__main__":
    main()
