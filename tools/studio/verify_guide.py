"""Exercise the standalone portrait retouch tools with deterministic RGBA fixtures in Chromium."""
import argparse
import base64
import io
import json
from pathlib import Path
import subprocess
import tempfile
import zlib

from PIL import Image, ImageDraw
from playwright.sync_api import sync_playwright


def upload(page, selector, name, image):
    data = io.BytesIO()
    image.save(data, "PNG")
    page.set_input_files(selector, {"name": name, "mimeType": "image/png", "buffer": data.getvalue()})
    if selector=="#png":
        page.locator("#save").wait_for(state="visible")
    else:
        page.wait_for_function("()=>!document.getElementById('leavePaint').disabled")


def download(page, selector):
    with page.expect_download() as event:
        page.click(selector)
    return Path(event.value.path()).read_bytes()


def layer(page, target, image):
    page.click("#retouch")
    page.select_option("#paintTarget", target)
    upload(page, "#plateFile", "Body.png", image)
    page.click("#fit")


def pointer(page, x, y):
    canvas = page.locator("#plate")
    box = canvas.bounding_box()
    w, h = canvas.evaluate("c=>[c.width,c.height]")
    return box["x"]+(x+.5)*box["width"]/w, box["y"]+(y+.5)*box["height"]/h


def pixels(page):
    png = page.locator("#plate").evaluate("c=>c.toDataURL().split(',')[1]")
    return Image.open(io.BytesIO(base64.b64decode(png))).convert("RGBA")


def stroke(page, x, end, y, steps=12):
    page.mouse.move(*pointer(page, x, y))
    page.mouse.down()
    page.mouse.move(*pointer(page, end, y), steps=steps)
    page.mouse.up()


def retouch(page):
    image = Image.new("RGBA", (512, 512))
    draw = ImageDraw.Draw(image)
    for x in range(512):
        alpha = 128 if 20<=x<80 else 0 if 320<=x<392 else 255
        draw.line((x, 0, x, 511), (x%256, 40, 100, alpha))
    stencil = Image.new("RGBA", image.size)
    draw = ImageDraw.Draw(stencil)
    draw.rectangle((116, 50, 284, 170), (0, 0, 0, 255))
    for x in range(256):
        draw.line((x, 110, x, 140), (222, 61, 99, x))
    upload(page, "#png", "source.png", image)
    guide = json.loads(download(page, "#save"))
    guide["overlays"] = [dict(name="Ribbon", motion="front", outline=[[40, 30], [50, 80], [30, 70]], holes=[])]
    page.set_input_files("#json", dict(name="guide.json", mimeType="application/json", buffer=json.dumps(guide).encode()))
    page.wait_for_function("()=>document.getElementById('count').textContent.trim()==='1'")
    layer(page, "Body", image)
    original = pixels(page)
    page.click("[data-tool=clone]")
    assert page.is_hidden("#paintSwatch")
    page.mouse.click(*pointer(page, 100, 124))
    assert page.is_visible("#cloneCursor") and page.is_disabled("#undo")
    stroke(page, 120, 265, 124)
    copied = pixels(page)
    for x in range(120, 266):
        assert copied.getpixel((x, 124))==original.getpixel((x-20, 124)), "Source changed during drag"
    page.click("#undo")
    assert pixels(page).tobytes()==original.tobytes()
    page.click("#redo")
    assert pixels(page).tobytes()==copied.tobytes()
    page.click("#undo")

    page.keyboard.down("Alt")
    page.mouse.click(*pointer(page, 25, 124))
    page.keyboard.up("Alt")
    for count in [1, 7, 40]:
        page.mouse.move(*pointer(page, 330, 124))
        page.mouse.down()
        page.mouse.move(*pointer(page, 370, 124), steps=count)
        preview = pixels(page)
        assert preview.getpixel((350, 124))[3]==128, "Preview darkened on repeated input"
        page.mouse.up()
        assert pixels(page).tobytes()==preview.tobytes()
        page.click("#undo")
    page.check("#lockAlpha")
    stroke(page, 330, 370, 124)
    assert pixels(page).tobytes()==original.tobytes() and page.is_enabled("#redo")
    page.uncheck("#lockAlpha")
    page.click("#setSource")
    page.mouse.click(*pointer(page, 94, 124))
    upload(page, "#stencilFile", "Front.Ribbon.png", stencil)
    assert page.is_visible("#stencil")
    for invalid in (Image.new("RGBA", (512, 256)), Image.new("RGB", image.size),
                    Image.new("RGBA", image.size, (255, 100, 80, 254))):
        upload(page, "#stencilFile", "invalid.png", invalid)
        assert page.is_visible("#notice.error") and "Front.Ribbon.png" in page.inner_text("#stencilHelp")
    page.uncheck("#showStencil")
    assert page.is_hidden("#stencil")
    page.mouse.click(*pointer(page, 85, 124))
    assert page.is_disabled("#undo") and page.is_enabled("#redo")
    for tool in ["paint", "erase", "clone"]:
        page.click(f"[data-tool={tool}]")
        stroke(page, 100, 320, 124)
        edited = pixels(page)
        for x in range(512):
            actual = edited.getpixel((x, 124))
            if stencil.getpixel((x, 124))[3]<255:
                assert actual==original.getpixel((x, 124)), (tool, x)
            elif tool=="clone":
                assert actual==original.getpixel((x-6, 124)), x
            elif tool=="erase":
                assert actual[3]==0
            else:
                assert actual==(235, 168, 153, 255)
        page.click("#undo")
        assert pixels(page).tobytes()==original.tobytes()
    page.click("#redo")
    assert pixels(page).tobytes()==edited.tobytes()
    page.evaluate("""document.getElementById('plate').parentElement.addEventListener('pointerdown',
        e=>window.testPointer=e.pointerId, {once:true,capture:true})""")
    page.mouse.move(*pointer(page, 220, 90))
    page.mouse.down()
    assert pixels(page).tobytes()!=edited.tobytes()
    page.evaluate("""document.getElementById('plate').dispatchEvent(
        new PointerEvent('pointercancel',{bubbles:true,pointerId:testPointer}))""")
    page.mouse.up()
    assert pixels(page).tobytes()==edited.tobytes()
    saved = Image.open(io.BytesIO(download(page, "#savePlate"))).convert("RGBA")
    raw, before, after = image.tobytes(), original.tobytes(), edited.tobytes()
    expected = bytearray(raw)
    for i in range(0, len(raw), 4):
        if before[i:i+4]!=after[i:i+4]:
            expected[i:i+4] = after[i:i+4]
    assert saved.tobytes()==expected
    linked = json.loads(download(page, "#save"))
    assert linked=={**guide, "paints":{"Body":"Body.corrected.png"}}
    layer(page, "mask:0", stencil)
    assert page.is_hidden("[data-tool=clone]") and page.is_hidden("#openStencil")
    page.click("#leavePaint")
    print("PASS clone source, alpha, undo/redo, stencil, pointer cancellation, exported PNG and guide", flush=True)


def translucent(page):
    image = Image.frombytes("RGBA", (512, 256), bytes(
        c for y in range(256) for x in range(512) for c in (x%256, 113, 67, y)))
    upload(page, "#png", "source.png", image)
    layer(page, "Body", image)
    saved = Image.open(io.BytesIO(download(page, "#savePlate")))
    assert saved.tobytes()==image.tobytes(), "Saving changed hidden or translucent RGB"
    layer(page, "Body", image)
    stencil = Image.new("RGBA", image.size)
    draw = ImageDraw.Draw(stencil)
    for x in range(image.width):
        draw.line((x, 0, x, image.height-1), (41, 88, 165, min(253, x//2)))
    upload(page, "#stencilFile", "faded.png", stencil)
    assert "Highest alpha is 253" in page.inner_text("#notice")
    for invalid in ["0", "256", "1.5"]:
        page.fill("#stencilAlpha", invalid)
        upload(page, "#stencilFile", "faded.png", stencil)
        assert "minimum alpha" in page.inner_text("#notice")
        assert page.is_hidden("#stencil")
    page.fill("#stencilAlpha", "245")
    upload(page, "#stencilFile", "faded.png", stencil)
    assert page.is_disabled("#stencilAlpha")
    page.click("[data-tool=paint]")
    stroke(page, 440, 507, 124)
    saved = Image.open(io.BytesIO(download(page, "#savePlate")))
    original, result = image.tobytes(), saved.tobytes()
    for row in range(256):
        i = row*image.width*4
        assert result[i:i+490*4]==original[i:i+490*4], row
    assert saved.getpixel((489, 124))==image.getpixel((489, 124))
    assert saved.getpixel((490, 124))[3]==255
    print("PASS all 256 alpha levels, hidden RGB, no-op and adjustable stencil threshold", flush=True)


def failed_io(page):
    image = Image.new("RGBA", (512, 256), (10, 20, 30, 50))
    upload(page, "#png", "source.png", image)
    page.click("#retouch")
    page.select_option("#paintTarget", "Body")
    data = io.BytesIO()
    image.save(data, "PNG")
    png = data.getvalue()

    def chunk(tag, raw):
        return len(raw).to_bytes(4, "big")+tag+raw+zlib.crc32(tag+raw).to_bytes(4, "big")

    size = (image.width*4+1)*image.height
    for broken in [
        png[:-1],
        png[:-1]+bytes([png[-1]^1]),
        png[:33]+chunk(b"acTL", bytes(8))+png[33:],
        png[:33]+chunk(b"IDAT", zlib.compress(bytes(size+1)))+png[-12:],
    ]:
        page.set_input_files("#plateFile", {"name":"bad.png", "mimeType":"image/png", "buffer":broken})
        page.wait_for_function("()=>!document.getElementById('leavePaint').disabled")
        assert page.is_visible("#notice.error") and page.is_visible("#openPlate")
    upload(page, "#plateFile", "Body.png", image)
    page.click("#fit")
    stroke(page, 180, 230, 100)
    page.evaluate("()=>{window.keepEncoder=window.CompressionStream;window.CompressionStream=undefined}")
    page.click("#savePlate")
    page.locator("#notice.error").wait_for()
    assert page.is_enabled("#undo")
    page.evaluate("()=>window.CompressionStream=window.keepEncoder")
    saved = Image.open(io.BytesIO(download(page, "#savePlate")))
    assert saved.getpixel((200, 100))==(235, 168, 153, 255)
    assert saved.getpixel((10, 8))==(10, 20, 30, 50)
    print("PASS invalid PNG rejection and retry after a failed save", flush=True)


def large_layer(page):
    image = Image.new("RGBA", (4096, 4096), (0, 0, 230, 255))
    ImageDraw.Draw(image).rectangle((0, 0, 2047, 4095), (230, 0, 0, 255))
    upload(page, "#png", "large.png", image)
    layer(page, "Body", image)
    stencil = Image.new("RGBA", image.size)
    draw = ImageDraw.Draw(stencil)
    draw.rectangle((2550, 0, 4095, 4095), (0, 0, 0, 255))
    draw.rectangle((3200, 0, 3400, 4095), (0, 0, 0, 254))
    upload(page, "#stencilFile", "stencil.png", stencil)
    page.click("[data-tool=clone]")
    page.locator("#brushSize").press("End")
    page.mouse.click(*pointer(page, 128, 2030))
    for expected in [[0, 230, 0, 230], [230]*4]:
        stroke(page, 2200, 4070, 2030)
        actual = page.locator("#plate").evaluate("""c=>[2350,2700,3300,4050].map(x=>
            c.getContext('2d').getImageData(x,2030,1,1).data[0])""")
        assert actual==expected, actual
        page.click("#undo")
        if page.is_visible("#removeStencil"):
            page.click("#removeStencil")
    print("PASS 4096 px clone across tile boundaries, protection and stencil removal", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--editor", type=Path, help="Test the guide exported by this editor binary")
    args = parser.parse_args()
    if not __debug__:
        parser.error("Enable assertions")
    with tempfile.TemporaryDirectory() as temp, sync_playwright() as pw:
        guide = Path(__file__).with_name("portrait-guide.html").resolve()
        if args.editor:
            guide = Path(temp)/"guide.html"
            subprocess.run([args.editor, "--portrait-guide", guide], check=True)
        with pw.chromium.launch() as browser:
            for check in [translucent, retouch, failed_io, large_layer]:
                errors = []
                with browser.new_context(viewport={"width":1550, "height":1100}) as context:
                    page = context.new_page()
                    page.set_default_timeout(10000)
                    page.on("pageerror", lambda error: errors.append(str(error)))
                    page.goto(guide.as_uri())
                    check(page)
                    assert not errors, errors


if __name__=="__main__":
    main()
