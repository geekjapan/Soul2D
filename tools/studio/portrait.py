#!/usr/bin/env python3
"""Build a front-facing portrait from reviewed landmarks using the Soul2D stdio MCP server."""
import argparse
import base64
import io
import json
import math
from pathlib import Path
import struct
import subprocess


class Client:
    def __init__(self, proc):
        self.proc = proc
        self.serial = 0
        self.rpc("initialize", dict(protocolVersion="2024-11-05", capabilities={},
                                    clientInfo=dict(name="Portrait", version="1")))

    def rpc(self, method, params):
        self.serial += 1
        request = dict(jsonrpc="2.0", id=self.serial, method=method, params=params)
        self.proc.stdin.write(json.dumps(request) + "\n")
        self.proc.stdin.flush()
        reply = json.loads(self.proc.stdout.readline())
        if "error" in reply:
            raise RuntimeError(reply["error"])
        return reply["result"]

    def __call__(self, tool, **kwargs):
        result = self.rpc("tools/call", dict(name=tool, arguments=kwargs))
        if result.get("isError"):
            raise RuntimeError(f"{tool} failed: {str(result['content'])[:400]}")
        if tool in ("render", "split_overlay"):
            png = next(x["data"] for x in result["content"] if x["type"] == "image")
            return base64.b64decode(png)
        if "structuredContent" in result:
            return result["structuredContent"]
        return json.loads(result["content"][0]["text"])


def split(call, path, size, eye, brow, mouth, out):
    rev = call("new")["revision"]
    call("split_open", path=str(path))
    mid = size // 2
    x, y = eye
    d = mid - x
    height = round(.06 * size)
    cut = max(1, x - round(.1 * size))
    top = brow + round(.023*size)
    hair = brow - height // 2
    chest = mouth + 2 * height
    if not (0 < cut < x < mid - height and 0 < hair < brow < top < y < y+height < mouth-height
            and chest < size):
        raise ValueError("Check eye, brow and mouth coordinates and leave room for the shoulders")
    boxes = {
        "Eye.L": (cut, top, mid - cut - 1, y + height - top),
        "Eye.R": (mid+1, top, mid - cut - 1, y + height - top),
        "Brow.L": (cut, hair, mid - cut - 1, top - hair),
        "Brow.R": (mid+1, hair, mid - cut - 1, top - hair),
        "Mouth": (mid-d, mouth-height, 2*d, 2*height),
        "SideHair.L": (0, 0, cut, chest),
        "SideHair.R": (size-cut, 0, cut, chest),
        "HairFront": (cut, 0, size-2*cut, hair),
        "Chest": (0, chest, size, size-chest),
        "Neck": (mid-d, mouth+height, 2*d, height),
    }
    subtract = []
    for name, rect in boxes.items():
        call("split_part_set", name=name, steps=[dict(op="box", rect=rect)], padding=2)
        subtract.append(dict(op="part", name=name, mode="subtract"))
    call("split_part_set", name="Head", steps=[dict(op="alpha"), *subtract], padding=2)
    plan = call("split_plan")
    if plan["unclaimedPixels"] or plan["multiplyClaimedPixels"]:
        raise ValueError("Masks must partition the visible portrait")
    (out / "masks.png").write_bytes(call("split_overlay"))
    return rev, plan["plan"]


def runtime_plan(plan):
    # Filtering two disjoint textures independently can expose the background, even
    # when their grids meet exactly. Extend only the solid side of each cut in INX.
    size = plan["source"]["width"]
    margin = math.ceil(size / 512)
    parts, cuts = [], []
    for part in plan["parts"]:
        if part["name"] == "Head":
            # Keep the original remainder. Referring to the expanded masks would
            # move the seams to the outside of the overlap.
            steps = [dict(op="alpha"), *cuts]
        else:
            box, = part["steps"]
            x, y, w, h = box["rect"]
            left, top = max(0, x-margin), max(0, y-margin)
            right, bottom = min(size, x+w+margin), min(size, y+h+margin)
            steps = [dict(op="box", rect=[left, top, right-left, bottom-top]),
                     dict(op="alpha", threshold=249, mode="intersect"), box]
            cuts.append(dict(box, mode="subtract"))
        parts.append(dict(part, steps=steps))
    return dict(plan, parts=parts)


def ease(value):
    t = min(1, max(0, value))
    return t*t*(3-2*t)


def rig(call, parts, size, eye, brow, mouth):
    # Work in canvas coordinates, with the width as the unit of motion.
    mid = size // 2
    ex, ey = eye
    scale = size / 1254
    names = {"AngleX", "AngleY", "AngleZ", "EyeLOpen", "EyeROpen", "EyeBallX", "EyeBallY",
             "BrowLForm", "BrowRForm", "MouthOpenY", "MouthForm", "BodyAngleX", "BodyAngleY",
             "BodyAngleZ", "Breath", "HairFront"}
    call("parameter_create_standard")
    for param in call("snapshot")["model"]["param"]:
        if param["name"].removeprefix("Param") not in names:
            call("parameter_delete", id=param["uuid"])
    call("parameter_create", dimensions=1, name="Hair2")
    params = {p["name"].removeprefix("Param"): p for p in call("snapshot")["model"]["param"]}
    root = call("node_create", name="Portrait", className="Node")["created"][0]["uuid"]
    call("node_move", nodes=[p["id"] for p in parts], parent=root)

    def keys(param):
        for index, point in enumerate(param["axis_points"][0]):
            low, high = param["min"][0], param["max"][0]
            value = low + point * (high-low)
            default = param["defaults"][0]
            if value != default:
                yield index, (value-default) / max(1, high)

    def transform(node, key, dx=0, dy=0, angle=0):
        param = params[key]
        for index, t in keys(param):
            options = {}
            if dx or dy:
                options["translation"] = [dx*t, dy*t]
            if angle:
                options["rotation_degrees"] = angle*t
            call("binding_set_trs", parameter=param["uuid"], nodes=[node], key=[index, 0], **options)

    transform(root, "BodyAngleZ", angle=2.8)
    transform(root, "BodyAngleX", 21*scale)
    transform(root, "BodyAngleY", dy=12*scale)
    transform(root, "Breath", dy=-8*scale)
    pivot = mouth + 40*scale
    for part in parts:
        node, name = part["id"], part["name"]
        cx, cy = (mid + v for v in part["trans"])
        feature = name.startswith(("Eye.", "Brow.", "Mouth"))
        step = max(2, round(8*scale)) * (1 if feature else 6)

        def axis(center, length):
            start = math.floor((center-length/2)/step)
            end = math.ceil((center+length/2)/step)
            return [i*step-center for i in range(start, end+1)]

        w, h = part["size"]
        call("mesh_edit", id=node, edits=[dict(op="grid_axes", xs=axis(cx, w), ys=axis(cy, h))])
        verts = call("node_get", id=node)["mesh"]["verts"]
        points = [(x+cx, y+cy) for x, y in zip(verts[::2], verts[1::2])]

        def bind(key, field):
            param = params[key]
            offsets = [round(z, 4) for x, y in points for z in field(x, y)]
            if not any(offsets):
                return
            # A sparse single key otherwise extends to the neutral pose.
            neutral = 1 if param["defaults"][0] or param["min"][0] < 0 else 0
            for idx, t in [(neutral, 0), *keys(param)]:
                call("binding_set_deform", parameter=param["uuid"], nodes=[node],
                     key=[idx, 0], values=[z*t for z in offsets])

        def head(y):
            return ease((pivot+230*scale-y)/(210*scale))

        def roll(x, y):
            a = .122 * ease((pivot+320*scale-y)/(280*scale))
            return (pivot-y)*a, (x-mid)*a

        bind("AngleX", lambda x, y: (46*scale*head(y)*(.3+.7*ease((mid-abs(x-mid))/(300*scale))), 0))
        bind("AngleY", lambda x, y: (0, -30*scale*head(y)))
        bind("AngleZ", roll)
        side = name[-1]
        if name.startswith("Eye."):
            center = ex if side == "L" else size-ex

            def margin(y):
                # Keep the two grid rows bracketing each mask edge stationary.
                distance = min(y-brow-round(.023*size), ey+round(.06*size)-y)
                return ease((distance-step)/(13*scale))

            def iris(x, y):
                return ease((72-abs(x-center)/scale)/32)*ease((48-abs(y-ey)/scale)/24)*margin(y)

            def blink(x, y):
                u = (x-center)/scale
                v = (y-ey)/scale
                weight = ease((110-abs(u))/32)*margin(y)
                return 0, scale*(v-10+9*(u/80)**2)*.93*weight

            bind("EyeBallX", lambda x, y: (11*scale*iris(x, y), 0))
            bind("EyeBallY", lambda x, y: (0, -5*scale*iris(x, y)))
            bind("Eye"+side+"Open", blink)
        if name.startswith("Brow."):
            bind("Brow"+side+"Form", lambda x, y: (0, -8*scale*ease((26-abs(y-brow)/scale)/16)
                                                    *ease((90-abs(x-cx)/scale)/40)))
        if name == "Mouth":
            def lip(x, y):
                return ease((92-abs(x-mid)/scale)/38)*ease((42-abs(y-mouth)/scale)/28)

            bind("MouthForm", lambda x, y: ((x-mid)*.12*lip(x, y),
                                            -9*scale*((x-mid)/(50*scale))**2*lip(x, y)))
            bind("MouthOpenY", lambda x, y: (0, 5*scale*lip(x, y)))
        if name.startswith(("SideHair.", "HairFront", "Head")):
            bind("HairFront", lambda x, y: (18*scale*ease((brow-y-80*scale)/(180*scale)), 0))
            bind("Hair2", lambda x, y: (28*scale*ease((abs(x-mid)/scale-320)/140)
                                        *ease((y/scale-290)/360), 0))

    def stroke(name, key, center, width, curve, thickness, color, eye_line=False):
        def points(active):
            result = []
            for i in range(-14, 15):
                u = i/14
                height = 1-u*u
                y = curve(u, height, active)
                result.append(dict(position=[center-mid+scale*width*u, y-mid],
                                   width=max(.2, scale*thickness*height*active),
                                   color=[c/255 for c in color], opacity=active))
            return result

        created = call("stroke_create", name=name, parent=root, expectedRevision=call("snapshot")["revision"],
                       points=points(0))
        node = created["node"]
        call("stroke_edit", node=node, expectedRevision=created["revision"], parameter=params[key]["uuid"],
             keys=[dict(value=0 if eye_line else 1, points=points(1))])
        call("node_transform", id=node, zsort=-node)
        transform(node, "AngleX", dx=46*scale)
        transform(node, "AngleY", dy=-30*scale)
        transform(node, "AngleZ", dx=.122*(pivot-mid), angle=7)

    stroke("Mouth interior", "MouthOpenY", mid, 55,
           lambda u, h, t: mouth+scale*(2-6*u*u+9*t*h), 40, (89, 28, 48))
    stroke("Tongue", "MouthOpenY", mid, 33, lambda u, h, t: mouth+scale*(21-3*u*u), 12, (213, 95, 118))
    stroke("Teeth", "MouthOpenY", mid, 37, lambda u, h, t: mouth-scale*(2+2*u*u), 5, (255, 241, 228))
    for side, center in [("L", ex), ("R", size-ex)]:
        stroke("Lashes."+side, "Eye"+side+"Open", center, 79,
               lambda u, h, t: ey+scale*(1+9*h), 11, (55, 21, 36), True)
    return params


def layered_psd(path, composite, layers):
    """Write a PSD v1 with RGB and transparency planes for disjoint normal layers."""
    def pack(fmt, *values):
        return struct.pack(">"+fmt, *values)

    def block(value):
        return pack("I", len(value)) + value

    def planes(image):
        return [channel.tobytes() for channel in image.split()]

    def encode_plane(data, width, height):
        if len(data) % 2 == 0:
            return bytes(2) + data
        # Match the native writer. Odd rows use an odd number of PackBits
        # literal packets so both Cubism and Pillow see even, unpadded planes.
        packets = ((width + 127) // 128) | 1
        base, extra = divmod(width, packets)
        encoded = bytearray(pack("H", 1) + pack("H", width + packets) * height)
        offset = 0
        for _ in range(height):
            for index in range(packets):
                size = base + (index < extra)
                encoded.append(size - 1)
                encoded.extend(data[offset:offset + size])
                offset += size
        return encoded

    records = bytearray(pack("h", -len(layers)))
    pixels = bytearray()
    for name, layer in layers:
        left, top, right, bottom = layer.getbbox()
        records.extend(pack("4iH", top, left, bottom, right, 4))
        for channel, data in zip((0, 1, 2, -1), planes(layer.crop((left, top, right, bottom)))):
            encoded = encode_plane(data, right-left, bottom-top)
            records.extend(pack("hI", channel, len(encoded)))
            pixels.extend(encoded)
        label = pack("B", len(name)) + name.encode("ascii")
        label += bytes(-len(label) % 4)
        records.extend(b"8BIMnorm" + bytes([255, 0, 0, 0]) + block(bytes(8) + label))
    info = records + pixels
    info += bytes(len(info) % 2)
    # Cubism Editor 5.3 requires a resource signature. Match the native writer's
    # ResolutionInfo resource (1005), with both axes at 72 ppi in 16.16 format.
    resolution = pack("IHH", 72 << 16, 1, 1)
    resources = b"8BIM" + pack("H2x", 1005) + block(resolution * 2)
    with path.open("xb") as f:
        f.write(b"8BPS" + pack("H6xHIIHH", 1, 4, composite.height, composite.width, 8, 3))
        f.write(bytes(4) + block(resources) + block(block(info) + bytes(4)))
        f.write(bytes(2))
        for plane in planes(composite):
            f.write(plane)


def build(args, call):
    from PIL import Image, ImageChops, ImageFilter

    out = args.output.resolve()
    with Image.open(args.source) as image:
        size = image.width
        if image.format != "PNG" or size != image.height or size % 2 or not 512 <= size <= 2048:
            raise ValueError("Use an even square PNG between 512 and 2048 pixels")
        source = image.convert("RGBA")
    out.mkdir()
    landmarks = size, args.eye, args.brow, args.mouth
    rev, plan = split(call, args.source.resolve(), *landmarks, out)
    view = dict(width=size, height=size, bounds=[-size//2, -size//2, size//2, size//2])

    def render(**options):
        return call("render", **view, **options)

    def rgba(data):
        return Image.open(io.BytesIO(data)).convert("RGBA")

    if args.psd:
        parts = call("split_apply", expectedRevision=rev, automesh=dict(algorithm="grid"))["created"]
        layers = [(part["name"], rgba(render(solo=[part["id"]]))) for part in parts]
        composite = Image.new("RGBA", source.size)
        for _, layer in layers:
            composite.alpha_composite(layer)
        if composite.convert("RGBa").tobytes() != source.convert("RGBa").tobytes():
            raise ValueError("The split layers do not reproduce the input")
        layered_psd(out / "layers.psd", composite, layers)
        del layers
        rev = call("new")["revision"]
    parts = call("split_apply", expectedRevision=rev, plan=runtime_plan(plan),
                 automesh=dict(algorithm="grid"))["created"]
    params = rig(call, parts, *landmarks)
    path = str(out / "portrait.inx")
    neutral = render()
    call("save", path=path)
    call("open", path=path)
    if render() != neutral:
        raise ValueError("Neutral frame changed after reopening")
    (out / "neutral.png").write_bytes(neutral)
    for name, settings in [("wink", dict(EyeLOpen=0, MouthForm=1)),
                           ("talk", dict(MouthOpenY=1, EyeBallX=-.7, AngleX=20, HairFront=.6))]:
        values = {str(params[key]["uuid"]): [value, 0] for key, value in settings.items()}
        (out / (name+".png")).write_bytes(render(values=values))
    if args.verify:
        # Studio fits the whole model, so a layer typically samples across many source
        # texels. Inspect the solid interior separately from the transparent outline.
        preview = rgba(call("render", **dict(view, width=384, height=384)))
        solid = source.getchannel("A").resize(preview.size, Image.BOX).filter(ImageFilter.MinFilter(5))
        if any(a < 235 and b >= 250 for a, b in zip(preview.getchannel("A").tobytes(), solid.tobytes())):
            raise ValueError("Studio layer exposes the background inside the portrait")
        for key, param in params.items():
            extreme = param["min" if param["defaults"][0] else "max"][0]
            frame = render(values={str(param["uuid"]): [extreme, 0]})
            if rgba(frame).convert("RGBa").tobytes() == rgba(neutral).convert("RGBa").tobytes():
                raise ValueError(f"No visible response from {key}")
            if key in ("EyeLOpen", "EyeROpen"):
                x, y = args.eye
                if key == "EyeROpen":
                    x = size-x
                radius = round(size*.075)
                rect = (x-radius, args.brow, x+radius, y+radius)
                alpha = rgba(frame).getchannel("A").crop(rect)
                before = source.getchannel("A").crop(rect)
                if any(a < 100 and b >= 200 for a, b in zip(alpha.tobytes(), before.tobytes())):
                    raise ValueError(f"Blink exposed the background on {key}")
        if args.psd:
            result = call("import_psd", path=str(out / "layers.psd"))
            if result["imported"]["nodes"] != len(parts):
                raise ValueError("PSD layer count changed")
            # PSD import rounds premultiplied RGB to eight bits. Alpha must remain exact.
            actual = rgba(render()).convert("RGBa")
            diff = ImageChops.difference(actual, source.convert("RGBa")).getextrema()
            if diff[3][1] or any(high > 1 for _, high in diff[:3]):
                raise ValueError("PSD reconstruction changed")
    print(f"{path} ({len(parts)} layers, {len(params)} parameters)")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    parser.add_argument("output", type=Path, help="New directory for the rig and previews")
    parser.add_argument("--core", type=Path, required=True)
    parser.add_argument("--eye", type=int, nargs=2, required=True, metavar=("X", "Y"),
                        help="Center of the eye on the viewer's left, in pixels")
    parser.add_argument("--brow", type=int, required=True, help="Brow center Y")
    parser.add_argument("--mouth", type=int, required=True, help="Mouth center Y")
    parser.add_argument("--verify", action="store_true")
    parser.add_argument("--psd", action="store_true")
    args = parser.parse_args()
    with subprocess.Popen([args.core.resolve(), "--mcp"], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          text=True, encoding="utf-8") as proc:
        build(args, Client(proc))


if __name__ == "__main__":
    main()
