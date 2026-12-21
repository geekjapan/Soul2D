"""Offline protocol, lifecycle and optional virtual camera tests."""
from concurrent.futures import ThreadPoolExecutor
import json
import importlib.util
import http.client
import io
import math
from pathlib import Path
import socket
import struct
import sys
import threading
import time
import unittest
from unittest.mock import Mock, patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
import host
import phone
import signals


def osc(value):
    data = value.encode() + b"\0"
    return data + bytes(-len(data) % 4)


class TestStudio(unittest.TestCase):
    def test_unused_damaged_lanes_do_not_block_other_clips(self):
        lane = dict(uuid=5, target=0, keyframes=[dict(frame=0, value=1)])
        clip = dict(length=2, timestep=.05, lanes=[lane, lane], forms=[dict(node=9, keys=[{}])])
        clips = dict(good=clip, broken=dict(clip, lanes=[{"uuid": 5, "keyframes": [{}]}]),
                     vector=dict(clip, lanes=[dict(lane, target=1)]), unknown=dict(clip, lanes=[dict(lane, uuid=6)]),
                     invalid=dict(clip, forms=[None]), string="?", wrong_time=dict(clip, timestep="fast"))
        model = dict(param=[dict(uuid=5)], nodes=dict(uuid=9, name="Bow"), animations=clips)
        self.assertEqual(dict(host.clips(model)), {"good": dict(length=2, dt=.05, targets=["5:0"], nodes={9:"Bow"})})

    def test_slow_frames_never_delay_or_replace_newer_poses(self):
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
                return command["value"].encode()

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
            second.join(2)
            self.assertEqual(app.latest[0], 2)
        finally:
            release.set()
            first.join(3)
            second.join(3)
        self.assertEqual(app.latest[0], 2)
        header, pixels = app.latest[2].split(b"\n", 1)
        self.assertEqual(json.loads(header)["seq"], 2)
        self.assertEqual(pixels, b"fast")
        with self.assertRaises(ValueError):
            render("bad", "invalid")
        render("next")
        self.assertEqual(app.latest[0], 3)

    def test_program_size_privacy_and_stale_frames(self):
        class Actor:
            def frame(self, command, size):
                return b"rgba"*(size*size)
        app = host.Studio([Actor()])
        cmd = dict(size=256, height=1080, background="green", actors=[dict(effect="", values={"1": [0, 0]})])
        data = app.render(dict(cmd, seq=8, epoch=4))
        header, raw = data.split(b"\n", 1)
        public = json.loads(header)
        self.assertEqual((public["width"], public["height"], public["size"]), (1920, 1080, 256))
        self.assertEqual(set(public), {"seq","width","height","size","background","effects","phase"})
        self.assertEqual(len(raw), 4 * 256**2)
        for args in [dict(height=1200), dict(size=1081), dict(seq=True), dict(epoch=10,seq=9)]:
            with self.assertRaises(ValueError):
                app.render(dict(cmd, **args))
        away = app.render(dict(cmd, actors=[dict(effect="away")], seq=10, epoch=9))
        self.assertEqual(away.split(b"\n", 1)[1], b"")
        self.assertIsNone(app.render(dict(cmd, seq=11, epoch=4)))
        self.assertEqual(app.latest[2], away)

    def test_two_actors_render_in_parallel_and_release_both_after_failure(self):
        shared = threading.Barrier(2, timeout=3)
        class Actor:
            def frame(self, command, size):
                shared.wait()
                if command["fail"]:
                    raise ValueError("Expected failure")
                return command["image"]
        app = host.Studio([Actor(),Actor()])
        self.addCleanup(app.close)
        cmd = dict(size=256,background="alpha",
                   actors=[dict(effect="",image=b"A",fail=True),dict(effect="",image=b"B",fail=False)])
        with self.assertRaisesRegex(ValueError, "Expected failure"):
            app.render(cmd)
        cmd["actors"][0]["fail"] = False
        self.assertEqual(app.render(cmd).split(b"\n", 1)[1], b"AB")

    def test_broken_layer_falls_back_to_live_values_without_stalling_the_other_actor(self):
        class Actor:
            def frame(self, command, size):
                if command.get("layers") or command.get("clip"):
                    raise host.RenderError("Invalid form")
                return b"A" if command["values"] else b"B"
        app = host.Studio([Actor(), Actor()])
        self.addCleanup(app.close)
        first = dict(layers=[{"clip":"Malformed"}], values={"2":[.6,0]}, effect="")
        req = dict(size=256, background="alpha", actors=[first,dict(effect="", values={})])
        header, pixels = app.render(req).split(b"\n",1)
        self.assertEqual(pixels, b"AB")
        self.assertEqual(first["values"], {"2":[.6,0]})
        self.assertTrue(first["skipped"])
        self.assertNotIn(b"skipped",header)
        self.assertNotIn(b"Malformed",header)
        first["clip"] = "Damaged"
        self.assertEqual(app.render(req).split(b"\n",1)[1], b"BB")

    def test_prop_sets_are_atomic_private_and_scoped_to_the_actor(self):
        class Actor:
            def frame(self, command, size, images=None):
                if command.get("layers") or command.get("visibility") == {"99": True}:
                    raise host.RenderError("Unknown track or part")
                return bytes(images[0][3]) if images else b"none"

        app = host.Studio([Actor(), Actor()])
        self.addCleanup(app.close)

        def upload(actor, data, previous=None, **fields):
            row = dict(slot=0, width=1, height=1)
            row.update(fields)
            header = dict(actor=actor, images=[row], previous=previous)
            return app.props(json.dumps(header).encode()+b"\n"+data)["version"]

        a, b = upload(0, b"red!"), upload(1, b"blue")
        original = app.pending_assets.copy()
        for invalid in (dict(slot=-1),dict(slot=True),dict(width=0),dict(height=1025),dict(width=1.0)):
            with self.assertRaises(ValueError):
                upload(0, b"XXXX", **invalid)
        for actor, data in ((0,b"abc"), (0,b"abcde"), (2,b"abcd"), (True,b"abcd")):
            with self.assertRaises(ValueError):
                upload(actor, data)
        row = {"slot":1,"width":1,"height":1}
        with self.assertRaises(ValueError):
            app.props(json.dumps(dict(actor=0,images=[row,row])).encode()+b"\n12345678")
        self.assertEqual(app.pending_assets, original)

        def render(version, **fields):
            cmd = dict(effect="", values={}, props=[dict(slot=0)])
            left = dict(cmd, propVersion=version, **fields)
            req = dict(size=256, background="alpha", actors=[left,dict(cmd, propVersion=b)])
            header, pixels = app.render(req).split(b"\n",1)
            for private in (b"skipped", b"props", version.encode(), b.encode()):
                self.assertNotIn(private, header)
            return left.get("skipped"), pixels

        self.assertEqual(render(a), (None,b"red!blue"))
        self.assertEqual(render(b), ("wardrobe",b"noneblue"))
        self.assertEqual(render(a, layers=[{}]), ("clip",b"red!blue"))
        self.assertEqual(render(a, visibility={"99":True}), ("wardrobe",b"noneblue"))
        self.assertEqual(render(a, layers=[{}], visibility={"99":True}), ("both",b"noneblue"))
        new = upload(0,b"gold")
        self.assertEqual(render(a, visibility={"2":True}), (None,b"red!blue"))
        latest = upload(0,b"pink",previous=new)
        self.assertEqual(render(new), (None,b"goldblue"))
        self.assertEqual(render(latest), (None,b"pinkblue"))
        self.assertEqual(render(a), ("wardrobe",b"noneblue"))
        self.assertEqual(app.pending_assets, [None,None])
        empty = app.props(b'{"actor":0,"images":[]}\n')["version"]
        app.render(dict(size=256, background="alpha",
                        actors=[dict(propVersion=empty,effect="",values={}),dict(effect="",values={})]))
        self.assertEqual(app.assets[0],(empty,{}))

    def test_reset_before_request_is_quiet_but_command_failures_propagate(self):
        def handle(stream):
            conn = Mock()
            conn.makefile.return_value = stream
            host.Handler(conn, ("127.0.0.1", 1), Mock())

        for error in (ConnectionResetError, ConnectionAbortedError):
            reader = Mock()
            reader.readline.side_effect = error
            handle(reader)
            with patch.object(host.Handler, "do_POST", side_effect=error) as command:
                with self.assertRaises(error):
                    handle(io.BytesIO(b"POST /info HTTP/1.0\r\n\r\n"))
                command.assert_called_once()

    def test_cancelled_asset_writes_close_the_connection(self):
        server = Mock(address="localhost", web={"index.html": b"hello"})

        def send(failure, after_headers):
            conn = Mock()
            conn.makefile.return_value = io.BytesIO(b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n")
            conn.sendall.side_effect = [None, failure] if after_headers else failure
            handler = host.Handler(conn, ("127.0.0.1", 1), server)
            self.assertTrue(handler.close_connection)
            self.assertEqual(conn.sendall.call_count, 2 if after_headers else 1)

        for error in (BrokenPipeError, ConnectionResetError, ConnectionAbortedError):
            for after_headers in (False, True):
                with self.subTest(error=error, after_headers=after_headers):
                    send(error, after_headers)
        with self.assertRaises(OSError):
            send(OSError("unexpected failure"), True)

    def serve(self, app):
        self.addCleanup(app.close)
        server = host.Server(("127.0.0.1",0),host.Handler)
        self.address = server.address = "127.0.0.1:"+str(server.server_port)
        self.addCleanup(server.server_close)
        server.studio = app
        worker = threading.Thread(target=server.serve_forever,args=(.01,))
        worker.start()
        self.addCleanup(worker.join,3)
        self.addCleanup(server.shutdown)

        def post(route, body, *, with_away=False, token=None, declared_length=None):
            if token is None:
                token = app.program if route == "view" else app.control
            client = http.client.HTTPConnection(server.address, timeout=5)
            try:
                headers = {"Authorization": "Bearer " + token}
                if declared_length is not None:
                    headers["Content-Length"] = str(declared_length)
                client.request("POST", "/" + route, body, headers)
                response = client.getresponse()
                result = response.status, response.read()
                return (*result, response.getheader("X-Studio-Away")) if with_away else result
            finally:
                client.close()
        return post

    def test_frame_connection_reauthorizes_every_request_and_honors_close(self):
        app = host.Studio([Mock()])
        self.serve(app)
        client = http.client.HTTPConnection(self.address, timeout=3)
        self.addCleanup(client.close)
        client.connect()
        original = client.sock
        headers = {"Authorization": "Bearer "+app.program}
        for _ in range(3):
            client.request("POST", "/view", b"", headers)
            response = client.getresponse()
            self.assertEqual((response.status, response.read()), (205, b""))
            self.assertIs(client.sock, original)
        client.request("POST", "/render", b"{}", headers)
        denied = client.getresponse()
        self.assertEqual((denied.status, denied.read()), (403, b""))
        self.assertIsNone(client.sock)
        client.request("POST", "/view", b"", dict(headers, Connection="close"))
        closing = client.getresponse()
        self.assertEqual((closing.status, closing.read()), (205, b""))
        self.assertIsNone(client.sock)

    def test_frame_connection_rejects_ambiguous_body_lengths(self):
        app = host.Studio([Mock()])
        self.serve(app)
        for extra in (("Content-Length", "0"), ("Transfer-Encoding", "chunked")):
            client = http.client.HTTPConnection(self.address, timeout=3)
            self.addCleanup(client.close)
            client.putrequest("POST", "/view")
            client.putheader("Authorization", "Bearer "+app.program)
            client.putheader("Content-Length", "0")
            client.putheader(*extra)
            client.endheaders()
            response = client.getresponse()
            self.assertEqual(response.status, 400)
            response.read()
            self.assertIsNone(client.sock)

    def viewer(self, start=None):
        class Actor:
            def frame(self, command, size):
                if command.get("during"):
                    command["during"]()
                if command.get("fail"):
                    raise host.RenderError("Failed frame")
                return b"actor"

        recording = Mock()
        recording.start.return_value = {}
        recording.start.side_effect = start
        app = host.Studio([Actor(), Actor()], recording=recording)

        def render(seq, first="", second="", epoch=None, **options):
            return app.render(dict(seq=seq, epoch=seq-1 if epoch is None else epoch, size=256, background="alpha",
                                   actors=[dict(effect=first, **options), dict(effect=second)]))
        return render, self.serve(app)

    def test_view_can_hide_an_actor_while_opening_the_recording_folder(self):
        entered, release = threading.Event(), threading.Event()

        def slow_start(height, audio):
            entered.set()
            release.wait(4)
            return {"id": "take"}

        render, post = self.viewer(start=slow_start)
        self.assertIsNotNone(render(1))
        with ThreadPoolExecutor(max_workers=2) as worker:
            starting = worker.submit(post, "record/start", b'{"height":540,"audio":false}')
            try:
                self.assertTrue(entered.wait(2))
                away = worker.submit(render, 2, "away").result(timeout=2)
                self.assertEqual(post("view", b"1"), (200, away))
            finally:
                release.set()
            status, reply = starting.result()
        self.assertEqual(status, 200)
        self.assertEqual(json.loads(reply), {"id": "take", "after": 2})

    def test_view_holds_the_picture_during_a_slow_expression_change(self):
        render, post = self.viewer()
        initial = render(1)
        self.assertEqual(post("view", b""), (200, initial))
        entered, release = threading.Event(), threading.Event()

        def slow():
            entered.set()
            if not release.wait(3):
                raise TimeoutError()

        start = b'{"height":540,"audio":false}'
        with ThreadPoolExecutor(max_workers=1) as worker:
            frame = worker.submit(render, 2, "heart", during=slow)
            try:
                self.assertTrue(entered.wait(2))
                self.assertEqual(post("view", b"1"), (204, b""))
                self.assertEqual(post("view", b""), (205, b""))
                self.assertEqual(post("record/start", start)[0], 400)
            finally:
                release.set()
            updated = frame.result()
            self.assertEqual(post("view", b"1"), (200, updated))
        self.assertEqual(post("record/start", start)[0], 200)

    @patch.object(host, "time")
    def test_view_keeps_the_original_deadline_when_one_actor_is_already_away(self, clock):
        render, post = self.viewer()
        clock.monotonic.return_value = 10
        initial = render(1, second="away")
        self.assertEqual(post("view", b""), (200, initial))
        for seq, now, expected in [(2, 12, 204), (3, 13.1, 205)]:
            clock.monotonic.return_value = now
            with self.assertRaises(host.RenderError):
                render(seq, "heart", "away", fail=True)
            self.assertEqual(post("view", b"1"), (expected, b""))

    @patch.object(host, "time")
    def test_view_holds_a_lagging_picture_until_it_expires_or_someone_goes_away(self, clock):
        render, post = self.viewer()
        clock.monotonic.return_value = 10
        initial = render(1)
        self.assertEqual(post("view", b""), (200, initial))
        clock.monotonic.return_value = 12
        render(2)
        with self.assertRaises(host.RenderError):
            render(3, first="heart", fail=True)
        self.assertEqual(post("view", b"1"), (204, b""))
        clock.monotonic.return_value = 13.1
        self.assertEqual(post("view", b"1"), (205, b""))
        self.assertEqual(post("view", b"2"), (204, b""))
        render(4, second="away")
        with self.assertRaises(host.RenderError):
            render(5, first="heart", second="away", fail=True)
        self.assertEqual(post("view", b"2"), (205, b""))
        self.assertEqual(post("view", b"4"), (204, b""))

    def test_view_masks_only_the_away_actor_immediately_even_if_render_fails(self):
        for epoch in (1, 0):
            with self.subTest(epoch=epoch):
                render, post = self.viewer()
                initial = render(1)
                self.assertEqual(post("view", b""), (200, initial))

                def check_hidden():
                    self.assertEqual(post("view", b"1", with_away=True), (205, b"", "2"))

                with self.assertRaises(host.RenderError):
                    render(2, second="away", epoch=epoch, during=check_hidden, fail=True)
                with self.assertRaises(host.RenderError):
                    render(3, first="heart", fail=True)
                check_hidden()

    @patch.object(host, "time")
    def test_view_masks_actors_who_went_away_since_each_recent_picture(self, clock):
        render, post = self.viewer()
        clock.monotonic.return_value = 10
        render(1)
        clock.monotonic.return_value = 11
        render(2, first="away")
        with self.assertRaises(host.RenderError):
            render(3, fail=True)
        self.assertEqual(post("view", b"1", with_away=True), (205, b"", "1"))
        self.assertEqual(post("view", b"2", with_away=True), (204, b"", None))

        render(4)
        with self.assertRaises(host.RenderError):
            render(5, second="away", fail=True)
        self.assertEqual(post("view", b"1", with_away=True), (205, b"", "3"))
        self.assertEqual(post("view", b"4", with_away=True), (205, b"", "2"))
        clock.monotonic.return_value = 13.1
        for cursor in (b"", b"1", b"3", b"unknown"):
            self.assertEqual(post("view", cursor, with_away=True), (205, b"", None))
        self.assertEqual(post("view", b"4", with_away=True, token="invalid"), (403, b"", None))
        self.assertEqual(post("view", b"4", with_away=True), (205, b"", "2"))
        fresh = render(6)
        self.assertEqual(post("view", b"4", with_away=True), (200, fresh, None))

    def test_two_populated_actors_fit_the_render_route_without_raising_the_other_limits(self):
        class Actor:
            def frame(self, command, size):
                return b"actor"

        post = self.serve(host.Studio([Actor(), Actor()]))
        targets = [str(1000000000+i)+":0" for i in range(256)]
        actor = dict(effect="",values={str(2000000000+i):[.23,.45] for i in range(770)},
                     visibility={str(3000000000+i):False for i in range(256)},
                     layers=[dict(clip=str(i),targets=targets) for i in range(4)])
        data = json.dumps(dict(size=256,background="alpha",actors=[actor,actor])).encode()
        self.assertGreater(len(data),65536)
        status, result = post("render", data)
        self.assertEqual(status, 200)
        self.assertTrue(result.endswith(b"actoractor"))
        # The host rejects oversized requests from the headers. Sending the body
        # can race the connection close and mask the actual 413 with a broken pipe.
        for route, limit in [("signals", 65536), ("render", host.MAX_PIPE_REQUEST * 2 + 4096)]:
            with self.subTest(route=route):
                status, _ = post(route, b"", declared_length=limit + 1)
                self.assertEqual(status, 413)

    def test_local_event_controls_accept_only_the_sixteen_cue_numbers(self):
        for n in (0,1,16,17):
            cue = f"cue{n}"
            expected = cue if n in (1,16) else None
            packet = osc("/studio/1/"+cue)+osc(",i")
            self.assertEqual(list(signals.parse(packet+struct.pack(">i",1))), [(1,{},expected)])
            self.assertEqual(list(signals.parse(packet+bytes(4))), [(1,{},None)])
            message = dict(actor=0,action=cue,values=dict(wristL=-.2, handRVisible=1, littleR=.4, other=3))
            self.assertEqual(list(signals.parse(json.dumps(message).encode())),
                             [(0,dict(wristL=-.2, handRVisible=1, littleR=.4),expected)])

    def test_bundled_shortcuts_arrive_once_in_order_and_do_not_revive_expired_actions(self):
        rx = signals.Receiver(0)
        self.addCleanup(rx.close)
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as tx:
            messages = [osc("/studio/0/"+key)+osc(",i")+struct.pack(">i",1) for key in ["cue1","cue16","cue3"]]
            packet = b"#bundle\0"+bytes(8)+b"".join(struct.pack(">I",len(m))+m for m in messages)
            tx.sendto(packet,rx.socket.getsockname())
            for _ in range(100):
                first = rx.read()[0]["action"]
                if first:
                    break
                time.sleep(.01)
            self.assertEqual([first,rx.read()[0]["action"],rx.read()[0]["action"]],["cue1","cue16","cue3"])
            self.assertIsNone(rx.read()[0]["action"])
            with rx.lock:
                rx.actions[0].append(("cue1",time.monotonic()-2))
            self.assertIsNone(rx.read()[0]["action"])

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
            if op == "animation.seek":
                return dict(values={"1":[.25,0]})
            return b"frame"
        a.call = call
        for pair in [[-1,0],[0],True,[float("nan"),0]]:
            with self.assertRaises(ValueError):
                a.frame(dict(values={"1":pair},zoom=1,offset=0), 256)
        self.assertEqual(ops, [])
        sampled = dict(clip="Demo",frame=0,zoom=1,offset=0)
        a.frame(sampled,256)
        self.assertEqual(sampled["values"], {"1":[.25,0]})
        self.assertNotIn("values",ops[-1][1])
        a.frame(dict(values={"1":[1,0]},zoom=1,offset=0),256)
        self.assertEqual(ops[-2][0], "animation.reset")
        self.assertEqual(ops[-1][1]["bounds"], [-55,-5,155,205])
        group = [{"groupUUID":7,"children":[{"uuid":1}]}]
        self.assertEqual(list(host.parameters(group)), [{"uuid":1}])

    @unittest.skipUnless(importlib.util.find_spec("numpy"), "Optional camera test needs numpy")
    def test_camera_row_pixels_and_bounds(self):
        for height, width in [(540,960), (1080,1920)]:
            camera = host.VirtualCamera(lambda **_: Mock(sleep_until_next_frame=lambda: time.sleep(.01)), height)
            self.addCleanup(camera.close)
            margin = bytes([1,4,9])
            seq = 2**53-1
            header = struct.pack("<Q3sB", seq, margin, 1)
            rows = (struct.pack("<4H", 1,3,0,width) + struct.pack("<HH",width,0)*(height-3)
                    + struct.pack("<HH",width-1,1))
            first = bytes([5,6,7,1,4,9,9,8,7])
            second = bytes([7,6,5]) + margin*(width-2) + bytes([19,18,17])
            last = bytes([3,2,1])
            packet = header + rows + first + second + last
            number, rgb = camera.decode_rows(packet)
            self.assertEqual(number, seq)
            self.assertEqual(rgb.shape, (height,width,3))
            expected = margin + first + margin*(width-4) + second + margin*(width*(height-2)-1) + last
            self.assertTrue(rgb.tobytes() == expected)
            for invalid in (b"", header, packet[:-1], packet+b"x", bytes(8)+packet[8:],
                            packet[:11]+b"\x02"+packet[12:], header+struct.pack("<HH",width,1)+packet[16:],
                            header+struct.pack("<HH",width+1,0)+packet[16:]):
                with self.assertRaises(ValueError):
                    camera.decode_rows(invalid)

    @unittest.skipUnless(importlib.util.find_spec("numpy"), "Optional camera test needs numpy")
    def test_camera_upload_rechecks_permissions_and_originating_frame(self):
        camera = host.VirtualCamera(lambda **_: Mock(sleep_until_next_frame=lambda: time.sleep(.01)))
        self.addCleanup(camera.close)
        actor = Mock()
        actor.frame.return_value = b"frame"
        app = host.Studio([actor], camera=camera)
        post = self.serve(app)

        def render(seq, epoch=0, effect=""):
            app.render(dict(seq=seq, epoch=epoch, size=256, background="blue", actors=[dict(effect=effect)]))

        def packet(seq):
            return struct.pack("<Q4B", seq, seq, 2, 3, 1) + bytes(4*540)

        render(1)
        render(2)
        client = http.client.HTTPConnection(self.address, timeout=3)
        self.addCleanup(client.close)
        client.connect()
        original = client.sock
        for seq in (2,1):
            client.request("POST", "/camera/rows", packet(seq), {"Authorization": "Bearer "+app.control})
            response = client.getresponse()
            self.assertEqual((response.status, response.read()), (204,b""))
            self.assertIs(client.sock, original)
            self.assertEqual(camera.frame[0], app.latest[1])
            self.assertEqual(list(camera.frame[1][-1,-1]), [2,2,3])
        client.request("POST", "/camera/rows", packet(2), {"Authorization": "Bearer "+app.program})
        response = client.getresponse()
        self.assertEqual((response.status, response.read()), (403,b""))
        self.assertIsNone(client.sock)
        self.assertEqual(post("camera/rows", b"", declared_length=camera.max_bytes+1)[0], 413)
        self.assertEqual(post("camera/rows", packet(2)+b"x")[0], 400)
        render(3)
        previous = camera.frame
        render(4, effect="away")
        hidden = camera.frame
        self.assertEqual(previous[0], hidden[0])
        self.assertEqual(list(previous[1][270,480]), [2,2,3])
        self.assertEqual(list(hidden[1][270,480]), [15,33,58])
        self.assertEqual(list(hidden[1][270,210]), [0,0,255])
        render(5)
        app.camera_rows(packet(3))  # Hidden even after the performer returns.
        self.assertIs(camera.frame, hidden)
        render(6, epoch=5)
        app.camera_rows(packet(5))
        app.camera_rows(packet(7))  # Unpublished.
        self.assertIs(camera.frame, hidden)
        app.view_stamps[b"6"] = (time.monotonic()-host.FRAME_LIFETIME, 0)
        app.camera_rows(packet(6))
        self.assertIs(camera.frame, hidden)
        render(7, epoch=5)
        app.camera_rows(packet(7))
        self.assertEqual(list(camera.frame[1][0,0]), [7,2,3])
        camera.hide(2, 2, "green")
        self.assertEqual(list(camera.frame[1][270,240]), [7,2,3])
        self.assertEqual(list(camera.frame[1][270,449]), [7,2,3])
        self.assertEqual(list(camera.frame[1][270,450]), [0,255,0])
        self.assertEqual(list(camera.frame[1][270,720]), [15,33,58])
        self.assertEqual(list(camera.frame[1][-1,-1]), [0,255,0])

    @unittest.skipUnless(importlib.util.find_spec("numpy"), "Optional camera test needs numpy")
    def test_virtual_sink(self):
        sent, closed = threading.Event(), threading.Event()
        class Sink:
            def __init__(self, **opts):
                self.opts = opts
            def send(self, array):
                if list(array[0,0]) == [112,32,55] and array.shape == (self.opts["height"], self.opts["width"], 3):
                    sent.set()
            def sleep_until_next_frame(self):
                time.sleep(.01)
            def close(self):
                closed.set()
        for height, width in [(540,960), (1080,1920)]:
            sent.clear()
            closed.clear()
            camera = host.VirtualCamera(Sink, height)
            try:
                camera.send(bytes([112,32,55,255])*(width*height))
                self.assertTrue(sent.wait(1))
                with self.assertRaises(ValueError):
                    camera.send(b"short")
            finally:
                camera.close()
            self.assertTrue(closed.is_set())


if __name__ == "__main__":
    unittest.main()
