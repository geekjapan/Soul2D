"""Check the split plans the MCP helper sends to the core."""
import copy
from pathlib import Path
import sys
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
from portrait import layered_psd, runtime_plan


class PortraitPlanTest(unittest.TestCase):
    def test_psd_contains_resolution_and_contiguous_odd_sized_planes_for_cubism(self):
        # Exercise the writer without requiring Pillow in the unit test environment.
        planes = [memoryview(bytes([sample] * 3)) for sample in (15, 90, 195, 255)]
        layer = SimpleNamespace(width=3, height=1, getbbox=lambda: (0, 0, 3, 1), split=lambda: planes)
        layer.crop = lambda box: layer
        with TemporaryDirectory() as directory:
            path = Path(directory) / "layers.psd"
            layered_psd(path, layer, [("Face", layer)])
            data = path.read_bytes()
        self.assertEqual(data[26:34], bytes.fromhex("00000000 0000001c"))
        self.assertEqual(data[34:46], b"8BIM" + bytes.fromhex("03ed 0000 00000010"))
        self.assertEqual(data[46:62], bytes.fromhex("00480000 0001 0001") * 2)
        self.assertEqual(data[70:72], b"\xff\xff")
        end = 70 + int.from_bytes(data[66:70], "big")
        self.assertEqual(data[end-32:end], b"".join(bytes.fromhex("0001 0004 02") + plane for plane in planes))

    def test_runtime_overlap_keeps_the_psd_partition_and_original_head_cut(self):
        eye = dict(op="box", rect=[10, 20, 31, 17])
        brow = dict(op="box", rect=[10, 0, 31, 20])
        draft = dict(source=dict(width=1026, height=1026), parts=[
            dict(name="Eye.L", steps=[eye]), dict(name="Brow.L", steps=[brow]),
            dict(name="Head", steps=[dict(op="alpha"), dict(op="part", name="Eye.L", mode="subtract"),
                                     dict(op="part", name="Brow.L", mode="subtract")]),
        ])
        original = copy.deepcopy(draft)
        first, second, head, skin = runtime_plan(draft)["parts"]
        self.assertEqual(skin, dict(first, name="Skin.L"))
        self.assertEqual(draft, original)
        self.assertEqual(first["steps"][0]["rect"], [7, 17, 37, 23])
        self.assertEqual(second["steps"][0]["rect"], [7, 0, 37, 23])
        for part, box in ((first, eye), (second, brow)):
            # Restrict only the extra pixels. The original translucent art must survive.
            self.assertEqual(part["steps"][1:], [dict(op="alpha", threshold=249, mode="intersect"), box])
        self.assertEqual(head["steps"], [dict(op="alpha"), dict(eye, mode="subtract"),
                                         dict(brow, mode="subtract")])

    def test_expansion_stays_inside_the_canvas_at_the_minimum_and_maximum_sizes(self):
        for size in (512, 2048):
            box = dict(op="box", rect=[0, size-1, size, 1])
            plan = dict(source=dict(width=size, height=size), parts=[dict(name="Chest", steps=[box])])
            left, top, w, h = runtime_plan(plan)["parts"][0]["steps"][0]["rect"]
            self.assertEqual((left, w, top+h), (0, size, size))
            self.assertGreater(h, 1)

    def test_each_eye_gets_a_matching_backing_without_an_extra_head_cut(self):
        boxes = [dict(op="box", rect=[x, 320, 190, 140]) for x in (230, 604)]
        eyes = [dict(name="Eye."+side, padding=2, steps=[box]) for side, box in zip("LR", boxes)]
        draft = dict(source=dict(width=1024, height=1024), parts=eyes+[dict(name="Head")])
        plan = runtime_plan(draft)["parts"]
        self.assertEqual([p["name"] for p in plan], ["Eye.L", "Eye.R", "Head", "Skin.L", "Skin.R"])
        self.assertEqual(plan[2]["steps"], [dict(op="alpha"), *(dict(b, mode="subtract") for b in boxes)])
        for original, backing in zip(plan[:2], plan[3:]):
            self.assertEqual(original["steps"], backing["steps"])
            self.assertEqual(original["padding"], backing["padding"])
