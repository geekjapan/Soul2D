"""Check the split plans the MCP helper sends to the core."""
import copy
from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
from portrait import runtime_plan


class PortraitPlanTest(unittest.TestCase):
    def test_runtime_overlap_keeps_the_psd_partition_and_original_head_cut(self):
        eye = dict(op="box", rect=[10, 20, 31, 17])
        brow = dict(op="box", rect=[10, 0, 31, 20])
        draft = dict(source=dict(width=1026, height=1026), parts=[
            dict(name="Eye.L", steps=[eye]), dict(name="Brow.L", steps=[brow]),
            dict(name="Head", steps=[dict(op="alpha"), dict(op="part", name="Eye.L", mode="subtract"),
                                     dict(op="part", name="Brow.L", mode="subtract")]),
        ])
        original = copy.deepcopy(draft)
        first, second, head = runtime_plan(draft)["parts"]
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
