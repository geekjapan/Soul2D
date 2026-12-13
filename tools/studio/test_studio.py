"""Offline protocol, lifecycle and optional virtual camera tests."""
import json
import importlib.util
import math
from pathlib import Path
import socket
import struct
import sys
import threading
import time
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import host
import phone
import signals


def osc(value):
    data = value.encode() + b"\0"
    return data + bytes(-len(data) % 4)


class TestStudio(unittest.TestCase):
    def test_parallel_frames_retire_in_order_even_on_failure(self):
        entered = threading.Event()
        release = threading.Event()
        overtook = threading.Event()

        class Actor:
            def frame(self, command, size):
                if command["value"] == "slow":
                    entered.set()
                    if not release.wait(3):
                        raise TimeoutError()
                else:
                    overtook.set()
                return command["value"]

        app = host.Studio([Actor()], replicas=[[Actor()]])

        def render(value, effect=""):
            return app.render(dict(size=384, background="alpha", actors=[dict(value=value, effect=effect)]))

        first = threading.Thread(target=render, args=("slow",))
        second = threading.Thread(target=render, args=("fast",))
        first.start()
        self.assertTrue(entered.wait(2))
        second.start()
        try:
            self.assertTrue(overtook.wait(2))
            self.assertEqual(app.latest[0], 0)
        finally:
            release.set()
            first.join(3)
            second.join(3)
        self.assertEqual(app.latest[0], 2)
        self.assertEqual(json.loads(app.latest[2])["layers"][0]["image"], "fast")
        with self.assertRaises(ValueError):
            render("bad", "invalid")
        render("next")
        self.assertEqual(app.latest[0], 4)

    def test_nested_vmc_bundle(self):
        blend = osc("/VMC/Ext/Blend/Val") + osc(",sf") + osc("Blink_L") + struct.pack(">f", .75)
        head = osc("/VMC/Ext/Bone/Pos") + osc(",sfffffff") + osc("Head")
        head += struct.pack(">7f", 0, 0, 0, 0, math.sin(math.pi/24), 0, math.cos(math.pi/24))
        bundle = b"#bundle\0" + bytes(8) + b"".join(struct.pack(">I", len(m))+m for m in [blend,head])
        events = list(signals.parse(bundle))
        self.assertEqual(events[0][1], {"eyeL": .25})
        self.assertAlmostEqual(events[1][1]["yaw"], .5)
        with self.assertRaises(ValueError):
            list(signals.parse(bundle[:-1]))

    def test_udp_event_and_timeout(self):
        rx = signals.Receiver(0)
        self.addCleanup(rx.close)
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as tx:
            addr = rx.socket.getsockname()
            for bad in [b"{}", b'{"actor":-1}', b'{"values":{"yaw":NaN}}', b"/bad", b"x"*9000]:
                tx.sendto(bad, addr)
            tx.sendto(osc("/studio/yaw")+osc(",f")+struct.pack(">f", 44), addr)
            tx.sendto(json.dumps(dict(actor=1,values=dict(jawOpen=.7),action="heart")).encode(), addr)
            for _ in range(100):
                result = rx.read()
                if result[1]["action"]:
                    break
                time.sleep(.01)
            self.assertEqual(result, [dict(values=dict(yaw=1),action=None),dict(values=dict(mouth=.7),action="heart")])
            self.assertIsNone(rx.read()[1]["action"])
            time.sleep(.48)
            self.assertEqual(rx.read()[0]["values"], {})

    def test_phone_sample(self):
        sample = b"eyeBlink_L&100|mouthSmile_L&90|mouthSmile_R&80|jawOpen&38|=head#12,-15,60,0,0,0|"
        result = phone.parse(sample)
        self.assertEqual((result["eyeL"],result["eyeR"],result["yaw"],result["roll"]), (0,1,-.5,1))
        self.assertAlmostEqual(result["smile"], .85)
        self.assertAlmostEqual(result["mouth"], .38)
        for invalid in [b"=head#NaN,1,1", b"wrong", b"head#0"]:
            with self.assertRaises(ValueError):
                phone.parse(invalid)

    def test_actor_guards(self):
        a = host.Actor.__new__(host.Actor)
        a.params = {"1":dict(min=[0,0],max=[1,1])}
        a.clips = {"Demo":{"length":1}}
        a.playing = False
        a.bounds = [0,0,100,200]
        ops = []
        def call(op, **args):
            ops.append((op,args))
            return dict(png="frame")
        a.call = call
        for pair in [[-1,0],[0],True,[float("nan"),0]]:
            with self.assertRaises(ValueError):
                a.frame(dict(values={"1":pair},zoom=1,offset=0), 256)
        self.assertEqual(ops, [])
        a.frame(dict(clip="Demo",frame=0,zoom=1,offset=0),256)
        self.assertNotIn("values",ops[-1][1])
        a.frame(dict(values={"1":[1,0]},zoom=1,offset=0),256)
        self.assertEqual(ops[-2][0], "animation.reset")
        self.assertEqual(ops[-1][1]["bounds"], [-55,-5,155,205])
        group = [{"groupUUID":7,"children":[{"uuid":1}]}]
        self.assertEqual(list(host.parameters(group)), [{"uuid":1}])

    @unittest.skipUnless(importlib.util.find_spec("numpy"), "Optional camera test needs numpy")
    def test_virtual_sink(self):
        sent, closed = threading.Event(), threading.Event()
        class Sink:
            def __init__(self, **opts):
                self.opts = opts
            def send(self, array):
                if list(array[0,0]) == [112,32,55] and array.shape == (540,960,3):
                    sent.set()
            def sleep_until_next_frame(self):
                time.sleep(.01)
            def close(self):
                closed.set()
        camera = host.VirtualCamera(Sink)
        try:
            camera.send(bytes([112,32,55,255])*(960*540))
            self.assertTrue(sent.wait(1))
            with self.assertRaises(ValueError):
                camera.send(b"short")
        finally:
            camera.close()
        self.assertTrue(closed.is_set())


if __name__ == "__main__":
    unittest.main()
