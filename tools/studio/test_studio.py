"""Offline protocol, lifecycle and optional virtual camera tests."""
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing, suppress
import json
import importlib.util
import http.client
import io
import math
import os
from pathlib import Path
import signal
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from unittest.mock import Mock, patch

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import crew
import host
from recording import Recording
from control import Refused
import phone
import signals


def osc(value):
    data = value.encode() + b"\0"
    return data + bytes(-len(data) % 4)


class TestStudio(unittest.TestCase):
    def test_iki_playback_counts_intervals_without_an_extra_frame_at_the_end(self):
        clip = dict(length=61, timestep=1 / 60)
        model = dict(animations=dict(native=clip, once=dict(clip, ikiMotion={"loop": False}),
                                     loop=dict(clip, ikiMotion={"loop": True})))
        info = dict(host.clips(model))
        self.assertEqual(info["native"]["length"], 61)
        for name in ("once", "loop"):
            self.assertEqual(info[name]["length"] * info[name]["dt"], 1.0)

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

    @patch.object(host, "time")
    def test_iki_dynamics_follow_published_frames_across_workers_and_reset_on_cuts(self, clock):
        entered, release = threading.Event(), threading.Event()
        clock.monotonic.return_value = 10
        received = {}

        class Actor:
            iki_physics = True

            def frame(self, command, size, *, dynamics=None):
                value = command["value"]
                if dynamics is not None:
                    received[value] = dict(dynamics)
                    dynamics["state"] = value
                if value == 2:
                    entered.set()
                    if not release.wait(3):
                        raise TimeoutError()
                return b"frame"

        app = host.Studio([Actor()], replicas=[[Actor()]])
        self.addCleanup(app.close)
        def render(value, epoch=0, **options):
            command = dict(value=value, effect="", ikiPhysics=True)
            command.update(options)
            return app.render(dict(size=256, background="alpha", actors=[command], seq=value, epoch=epoch))

        render(1)
        self.assertEqual(received[1], {"dt": 0})
        with ThreadPoolExecutor(max_workers=1) as pool:
            clock.monotonic.return_value = 10.01
            slow = pool.submit(render, 2)
            try:
                self.assertTrue(entered.wait(2))
                clock.monotonic.return_value = 10.05
                render(3)
            finally:
                release.set()
            self.assertIsNone(slow.result())
        self.assertEqual(received[3]["state"], 1)
        self.assertAlmostEqual(received[3]["dt"], .05)
        clock.monotonic.return_value = 11
        render(4)
        self.assertEqual(received[4], {"dt": .1, "state": 3})
        self.assertNotIn("dynamics", app.poses[4][0])
        render(5, ikiPhysics=False)
        render(6)
        render(7, effect="away")
        render(8)
        render(9, clip="Studio Take")
        render(10)
        render(11, epoch=10)
        clock.monotonic.return_value += host.FRAME_LIFETIME + 1
        render(12, epoch=10)
        for n in (5, 7, 9):
            self.assertNotIn(n, received)
        for n in (6, 8, 10, 11, 12):
            self.assertEqual(received[n], {"dt": 0})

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

    def test_the_server_starts_without_a_name_lookup(self):
        with patch.object(host.socket, "getfqdn", side_effect=AssertionError("asked for the name of the host")):
            server = host.Server(("127.0.0.1", 0), host.Handler)
        self.addCleanup(server.server_close)
        self.assertEqual((server.server_name, server.server_port), server.server_address)

    def test_work_that_fails_ends_and_leaves_its_thread_usable(self):
        seen = []
        with patch.object(threading, "excepthook", lambda failure: seen.append(failure.exc_type)):
            for _ in range(3*crew.SPARE):
                self.assertTrue(crew.run(int, "no number").wait(5))
        self.assertEqual(seen, [ValueError]*3*crew.SPARE)
        self.assertTrue(crew.run(int).wait(5))

    def test_replies_do_not_wait_for_new_threads(self):
        """On Windows under load a new thread took up to three seconds to begin."""
        post = self.serve(host.Studio([Mock()]))
        start, late = threading.Thread.start, threading.Event()
        self.addCleanup(late.set)

        def slow(thread):
            late.wait(20)
            start(thread)

        self.assertEqual(post("nothing", b"")[0], 404)
        with patch.object(threading.Thread, "start", slow):
            for _ in range(4):
                self.assertEqual(post("nothing", b"")[0], 404)
            late.set()

    def test_many_waiting_requests_do_not_keep_others_out(self):
        post = self.serve(host.Studio([Mock()]))
        port = int(self.address.rsplit(":", 1)[1])
        silent = [socket.create_connection(("127.0.0.1", port), timeout=5) for _ in range(40)]
        self.addCleanup(lambda: [conn.close() for conn in silent])
        self.assertEqual(post("nothing", b"")[0], 404)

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
            self.assertEqual(list(signals.parse(packet+struct.pack(">i",1))), [(1,{},expected,"")])
            self.assertEqual(list(signals.parse(packet+bytes(4))), [(1,{},None,"")])
            message = dict(actor=0,action=cue,values=dict(wristL=-.2, handRVisible=1, littleR=.4, other=3))
            self.assertEqual(list(signals.parse(json.dumps(message).encode())),
                             [(0,dict(wristL=-.2, handRVisible=1, littleR=.4),expected,"")])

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

    def test_vmc_directions(self):
        # Unity's axes, avatar facing +Z: +X nods down, +Y turns to its own right, +Z leans to its own left.
        half = math.radians(7.5)  # 15 of the 30 degrees of travel
        for bone, (yaw, pitch, roll) in (("Head", ("yaw", "pitch", "roll")), ("Chest", ("bodyX", "bodyY", "bodyZ"))):
            for axis, (key, expected) in enumerate(((pitch, -.5), (yaw, -.5), (roll, .5))):
                quaternion = [0, 0, 0, math.cos(half)]
                quaternion[axis] = math.sin(half)
                result = signals.rotation(bone, quaternion)
                self.assertAlmostEqual(result.pop(key), expected)
                for value in result.values():
                    self.assertAlmostEqual(value, 0)

    def test_nested_vmc_bundle(self):
        blend = osc("/VMC/Ext/Blend/Val") + osc(",sf") + osc("Blink_L") + struct.pack(">f", .75)
        head = osc("/VMC/Ext/Bone/Pos") + osc(",sfffffff") + osc("Head")
        head += struct.pack(">7f", 0, 0, 0, 0, math.sin(math.pi/24), 0, math.cos(math.pi/24))
        bundle = b"#bundle\0" + bytes(8) + b"".join(struct.pack(">I", len(m))+m for m in [blend,head])
        events = list(signals.parse(bundle))
        self.assertEqual(events[0][1], {"eyeL": .25})
        self.assertAlmostEqual(events[1][1]["yaw"], -.5)
        with self.assertRaises(ValueError):
            list(signals.parse(bundle[:-1]))

    def test_unused_vmc_expressions_do_not_undo_a_blink_or_the_mouth(self):
        def expressions(**values):
            return [osc("/VMC/Ext/Blend/Val")+osc(",sf")+osc(k)+struct.pack(">f",v) for k,v in values.items()]
        def bundle(messages):
            return b"#bundle\0"+bytes(8)+b"".join(struct.pack(">I",len(m))+m for m in messages)
        unused = dict.fromkeys(["Blink_L","Blink_R","EyeBlinkLeft","EyeBlinkRight","JawOpen","MouthSmileRight"], 0)
        # VSeeFace sends every expression of the model in one packet: over 10 KB with 121 of them.
        others = {f"Expression{n}": 0 for n in range(230)}
        closed = expressions(A=.75, Blink=1, Joy=.5, **unused, **others)
        left = expressions(A=0, O=.5, Blink=0, Joy=0, **{**unused, "Blink_L": 1}, **others)
        self.assertGreater(len(bundle(closed)), 10_000)
        for name, packets in (("one packet", lambda m: [bundle(m)]), ("a packet for each", lambda m: m)):
            with self.subTest(name):
                rx = signals.Receiver(0)
                self.addCleanup(rx.close)
                with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as tx:
                    tx.setsockopt(socket.SOL_SOCKET, socket.SO_SNDBUF, 65535)
                    for sent, expected in ((closed, dict(eyeL=0, eyeR=0, mouth=.75, smile=.5)),
                                           (left, dict(eyeL=0, eyeR=1, mouth=.37, smile=0))):
                        for packet in packets(sent):
                            tx.sendto(packet, rx.socket.getsockname())
                        for _ in range(100):
                            result = rx.read()[0]["values"]
                            if result == expected:
                                break
                            time.sleep(.01)
                        self.assertEqual(result, expected)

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
            self.assertEqual(result, [dict(values=dict(yaw=3),action=None),dict(values=dict(mouth=.7),action="heart")])
            self.assertIsNone(rx.read()[1]["action"])
            time.sleep(.48)
            self.assertEqual(rx.read()[0]["values"], {})

    def test_phone_sample(self):
        sample = b"eyeBlink_L&100|mouthSmile_L&90|mouthSmile_R&80|jawOpen&38|=head#12,-15,60,0,0,0|"
        result = phone.parse(sample)
        self.assertAlmostEqual(result["pitch"], -.4)  # +X nods down.
        self.assertEqual((result["eyeL"],result["eyeR"],result["yaw"],result["roll"]), (0,1,-.5,2))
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


DEFINITION = json.loads((HERE/"tools.json").read_text(encoding="utf-8"))
FIXTURE = json.loads((HERE/"fixtures"/"control.json").read_text(encoding="utf-8"))
DESK, OTHER = "a"*32, "b"*32
WEBM = b"\x1aE\xdf\xa3webm"
ORIGIN = {"Origin": "http://evil.example"}


def wav(rate=8000, channels=1, bits=16, tag=1, seconds=.01, declared=None):
    block = channels*bits//8
    data = bytes(int(seconds*rate)*block)
    form = struct.pack("<HHIIHH", tag, channels, rate, rate*block, block, bits)
    return (b"RIFF\0\0\0\0WAVEfmt " + struct.pack("<I", 16) + form + b"data"
            + struct.pack("<I", len(data) if declared is None else declared) + data)


def png(width=8, height=8):
    return b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR" + struct.pack(">II", width, height) + b"\x08\x06\0\0\0"


class AgentCase(unittest.TestCase):
    """A served Studio with the real ledger, and a scripted page."""
    actors = 1

    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        (self.root/"hero.inx").write_bytes(b"model")
        params = [dict(uuid=100, min=[-30,0], max=[30,1], defaults=[0,0], is_vec2=False),
                  dict(uuid=120, min=[-1,0], max=[3,1], defaults=[1,0], is_vec2=False)]
        actors = [Mock(info=dict(params=params), frame=lambda command, size: b"pixels") for _ in range(self.actors)]
        recording = Recording(self.root/"shows", [self.root/"hero.inx"], None)
        self.app = app = host.Studio(actors, recording=recording, rtmp_core="core")
        app.ice = dict(url="turn:host", user="u", password="turn-pass", relay=False)
        app.connect(DEFINITION, agent=True)
        app.abandon = Mock()  # Every stop() arms it. It would end the test run.
        server = host.Server(("127.0.0.1",0), host.Handler)
        self.server = server
        server.studio, server.web, server.assets = app, {name: b"page" for name in host.WEB}, {}
        self.address = app.address = server.address = "127.0.0.1:"+str(server.server_port)
        app.shutdown = server.shutdown
        worker = threading.Thread(target=server.serve_forever, args=(.01,))
        worker.start()
        self.addCleanup(app.close)
        self.addCleanup(server.server_close)
        self.addCleanup(worker.join, 3)
        self.addCleanup(server.shutdown)
        self.addCleanup(app.remote.close)
        self.seq = self.after = 0

    def http(self, method, path, body=b"", token=None, **headers):
        with closing(http.client.HTTPConnection(self.address, timeout=30)) as client:
            headers = {key.replace("_", "-"): value for key, value in headers.items()}
            if token:
                headers["Authorization"] = "Bearer "+token
            client.request(method, path, body if isinstance(body, bytes) else json.dumps(body), headers)
            response = client.getresponse()
            data = response.read()
            self.headers = response.headers
            if data and response.headers["Content-Type"] == "application/json":
                data = json.loads(data)
            return response.status, data

    def desk(self, path, body=b"", **headers):
        return self.http("POST", path, body, self.app.control, **headers)

    def tool(self, name, /, **args):
        status, reply = self.http("POST", "/api/"+name, args, self.app.agent)
        self.assertEqual(reply["ok"], status == 200)
        return reply["result"] if reply["ok"] else reply["error"]

    def status(self, kind="headless"):
        status = json.loads(json.dumps(FIXTURE["control"]["request"]["status"]))
        status["desk"]["kind"] = kind
        status["actors"] = [dict(status["actors"][0], actor=i+1) for i in range(self.actors)]
        return status

    def poll(self, desk=DESK, kind="headless", **fields):
        code, reply = self.desk("/control", dict(dict(desk=desk, after=self.after, status=self.status(kind)), **fields))
        if code == 200 and reply["commands"]:
            self.after = max(command["seq"] for command in reply["commands"])
        return code, reply

    def render(self, *effects):
        self.seq += 1
        actors = [dict(effect=effect, zoom=1, offset=0, values={"100": [15,0]}) for effect in effects or [""]*self.actors]
        code, _ = self.desk("/render", dict(desk=DESK, size=256, background="alpha", seq=self.seq, epoch=0, actors=actors))
        self.assertEqual(code, 200)
        return self.seq

    def perform(self, answer, name, /, **args):
        """Call a tool while a page polls, hands each command to answer and reports what that returns."""
        self.poll()
        with ThreadPoolExecutor(max_workers=1) as worker:
            call = worker.submit(self.tool, name, **args)
            results = []
            while not call.done():
                _, reply = self.poll(results=results)
                results = [dict(dict(seq=c["seq"], state="ended"), **result) for c in reply["commands"]
                           if (result := answer(c)) is not None]
                time.sleep(.01)
            return call.result()

    def lose_page(self):
        self.app.remote.seen -= 10

    def record(self, frames=1):
        self.render()
        code, session = self.desk("/record/start", dict(height=540, audio=False))
        self.assertEqual(code, 200)
        rows = [[i*40, self.render()] for i in range(frames)]
        header = dict(id=session["id"], index=0, frames=rows)
        self.assertEqual(self.desk("/record/chunk", json.dumps(header).encode()+b"\n"+WEBM)[0], 200)
        return session

    def picture(self, *frames, **args):
        """Ask for a picture; the page sends one from each of frames until the host takes one."""
        frames = list(frames)
        def answer(command):
            while True:
                frame = frames.pop(0)
                rows = [dict(actor=i+1, away=False, expression="smile", playing=["Wave"]) for i in range(self.actors)]
                header = dict(desk=DESK, seq=command["seq"], kind="picture", width=640, height=360, mimeType="image/jpeg",
                              frame=frame() if callable(frame) else frame, actors=rows)
                _, reply = self.desk("/control/blob", json.dumps(header).encode()+b"\njpeg")
                if reply["accepted"]:
                    return None
        self.poll()
        with ThreadPoolExecutor(max_workers=1) as worker:
            call = worker.submit(self.http, "POST", "/api/studio_picture", dict(timeoutMs=5000, **args), self.app.agent)
            while not call.done():
                for command in self.poll()[1]["commands"]:
                    answer(command)
                time.sleep(.01)
            return call.result()


class TestAgent(AgentCase):
    # Routes

    def test_each_token_opens_only_its_own_routes(self):
        app = self.app
        self.poll()
        self.render()
        self.assertEqual(len({app.agent, app.control, app.program}), 3)
        desk = {path: 403 for path in ("/info", "/control", "/control/blob", "/control/blob/get", "/checkpoint",
                                       "/checkpoint/get", "/agent", "/live/destination", "/render", "/quit")}
        agent = {"/mcp": 401, "/api/studio_status": 401}
        for owner, refusals in ((app.control, {**agent, "/view": 403}), (app.agent, {**desk, "/view": 403}),
                                (app.program, {**agent, **desk}), (None, {**agent, **desk, "/view": 403})):
            for path, expected in refusals.items():
                with self.subTest(path=path, owner=owner):
                    self.assertEqual(self.http("POST", path, token=owner)[0], expected)
        for path in ("/api", "/api/studio_status", "/openapi.json"):
            self.assertEqual(self.http("GET", path, token=app.agent)[0], 200)
            for token in (None, app.control, app.program):
                status, reply = self.http("GET", path, token=token)
                self.assertEqual((status, reply["ok"], reply["error"]["code"]), (401, False, "unauthorized"))
        self.assertEqual(self.http("GET", "/health"),
                         (200, dict(service="soul2d", kind="studio", version="dev", pid=os.getpid())))

    def test_every_route_keeps_the_host_and_origin_checks(self):
        for headers in (ORIGIN, {"Host": "localhost"}, {"Host": "evil.example"}):
            for method, path, token in (("GET", "/", None), ("GET", "/health", None),
                                        ("POST", "/control", self.app.control), ("POST", "/quit", self.app.control), ("DELETE", "/", None)):
                with self.subTest(path=path, headers=headers):
                    self.assertEqual(self.http(method, path, token=token, **headers), (403, b""))
            for method, path in (("GET", "/api"), ("POST", "/api/studio_stop"), ("POST", "/mcp"), ("GET", "/openapi.json")):
                with self.subTest(path=path, headers=headers):
                    status, reply = self.http(method, path, token=self.app.agent, **headers)
                    self.assertEqual((status, reply["error"]["code"]), (403, "forbidden_origin"))
        self.assertFalse(self.app.ending)
        self.assertEqual(self.http("GET", "/health", Origin="http://"+self.address)[0], 200)
        self.assertIn("frame-ancestors 'none'", self.headers["Content-Security-Policy"])

    def test_a_studio_without_an_agent_has_no_agent_routes(self):
        self.app.agent = None
        for method, path in (("GET", "/api"), ("POST", "/api/studio_status"), ("POST", "/mcp"), ("GET", "/openapi.json")):
            self.assertIn(self.http(method, path)[0], (403, 404))
            self.assertIn(self.http(method, path, token="None")[0], (403, 404))
        self.assertEqual(self.poll()[0], 200)
        self.assertEqual(self.http("GET", "/health")[0], 200)

    def test_plain_http_replies(self):
        agent = self.app.agent
        status, reply = self.http("POST", "/api/studio_status", token=agent)
        self.assertEqual((status, reply["ok"], reply["result"]["connected"]), (200, True, False))
        for path, body, expected in (
                ("/api/studio_pose", dict(actor=1), (400, "invalid_argument")),
                ("/api/studio_fly", {}, (404, "unknown_tool")),
                ("/api/studio_start", {}, (404, "unknown_tool")),
                ("/api/studio_broadcast", dict(operation="start"), (403, "grant_required")),
                ("/api/studio_play", dict(actor=1, action="heart"), (503, "desk_offline")),
                ("/api/studio_play", b"[]", (400, "bad_request")),
                ("/api/studio_play", b"{", (400, "bad_request")),
                ("/api", {}, (405, "method_not_allowed"))):
            with self.subTest(path=path, body=body):
                status, reply = self.http("POST", path, body, agent)
                self.assertEqual((status, reply["error"]["code"]), expected)
                self.assertEqual(reply.keys(), {"ok", "error"})
                self.assertEqual(reply["error"].keys(), {"code", "message", "details"})
        for method, path in (("GET", "/mcp"), ("DELETE", "/mcp"), ("PUT", "/api/studio_status")):
            self.assertEqual(self.http(method, path, token=agent)[1]["error"]["code"], "method_not_allowed")
        self.assertEqual(self.http("POST", "/api/studio_stop", token=agent, MCP_Protocol_Version="1999-01-01")[1]["error"]
                         ["code"], "unsupported_protocol")
        self.assertEqual(self.http("GET", "/api/studio_fly", token=agent)[0], 404)
        for headers, expected in (({"Content-Length": str(host.MIB+1)}, (413, "too_large")),
                                  ({"Transfer-Encoding": "chunked"}, (411, "length_required"))):
            status, reply = self.http("POST", "/api/studio_status", token=agent, **headers)
            self.assertEqual((status, reply["error"]["code"]), expected)

    def test_a_refused_body_does_not_cost_the_reply(self):
        for body, headers, code in ((b" "*3*host.MIB, {}, "too_large"), (b"2\r\n{}\r\n0\r\n\r\n"*10000,
                                    {"Transfer-Encoding": "chunked"}, "length_required")):
            for _ in range(5):
                self.assertEqual(self.http("POST", "/api/studio_status", body, self.app.agent, **headers)[1]["error"]
                                 ["code"], code)

    def test_a_body_that_does_not_arrive_has_a_reply(self):
        head = (f"POST /api/studio_stop HTTP/1.1\r\nHost: {self.address}\r\nAuthorization: Bearer {self.app.agent}\r\n"
                "Content-Length: 9\r\n\r\n{")
        with patch.object(host.Handler, "parse_request", autospec=True) as parse:
            def hasty(handler):
                handler.connection.settimeout(.1)
                return host.http.server.BaseHTTPRequestHandler.parse_request(handler)
            parse.side_effect = hasty
            with socket.create_connection(self.address.split(":"), timeout=3) as client:
                client.sendall(head.encode())
                reply = client.makefile("rb").read()
        self.assertTrue(reply.startswith(b"HTTP/1.0 408 "), reply)
        self.assertEqual(json.loads(reply.partition(b"\r\n\r\n")[2])["error"]["code"], "request_timeout")

    def test_who_has_no_token_is_refused_before_the_body(self):
        head = f"POST /api/studio_stop HTTP/1.1\r\nHost: {self.address}\r\nContent-Length: 9\r\n\r\n"
        with socket.create_connection(self.address.split(":"), timeout=.8) as client:
            client.sendall(head.encode())
            self.assertTrue(client.recv(99).startswith(b"HTTP/1.0 401 "))

    def test_mcp_over_http(self):
        agent = self.app.agent
        def rpc(method, params=None, **fields):
            body = dict(dict(jsonrpc="2.0", id=1, method=method, params=params or {}), **fields)
            return self.http("POST", "/mcp", body, agent)
        self.assertEqual(rpc("initialize")[1]["result"]["serverInfo"]["name"], "soul2d-studio")
        listed = rpc("tools/list")[1]["result"]["tools"]
        self.assertEqual(listed, self.http("GET", "/api", token=agent)[1]["result"]["tools"])
        note = dict(jsonrpc="2.0", method="notifications/initialized")
        self.assertEqual(self.http("POST", "/mcp", note, agent), (204, b""))
        status, reply = self.http("POST", "/mcp", b"{", agent)
        self.assertEqual((status, reply["error"]["code"]), (200, -32700))
        failed = rpc("tools/call", dict(name="studio_play", arguments=dict(actor=1, action="heart")))
        self.assertEqual(failed[0], 200)
        self.assertEqual(failed[1]["result"]["structuredContent"]["error"]["code"], "desk_offline")

    def test_a_client_is_known_by_what_it_calls_itself(self):
        self.poll()
        def call(path="/mcp", **headers):
            pose = dict(actor=1, values=dict(yaw=1), wait="none")
            body = pose if path != "/mcp" else dict(jsonrpc="2.0", id=1, method="tools/call",
                                                    params=dict(name="studio_pose", arguments=pose))
            self.http("POST", path, body, self.app.agent, **headers)
            return self.app.remote.recent[-1].client
        hello = dict(jsonrpc="2.0", id=0, method="initialize", params=dict(clientInfo=dict(name="show-runner")))
        self.http("POST", "/mcp", hello, self.app.agent)
        session = self.headers["Mcp-Session-Id"]
        self.assertEqual(call(Mcp_Session_Id=session, User_Agent="node"), "show-runner")
        self.assertEqual(call(Mcp_Session_Id="unknown", User_Agent="curl/8.5.0"), "curl")
        self.assertEqual(call(Mcp_Session_Id=session, X_Soul2D_Client="claude-code"), "claude-code")
        self.assertEqual(call("/api/studio_pose", User_Agent="Python-urllib/3.12"), "Python-urllib")
        self.assertIsNone(call("/api/studio_pose"))

    def test_openapi_describes_every_tool(self):
        document = self.http("GET", "/openapi.json", token=self.app.agent)[1]
        tools = {tool["name"]: tool for tool in self.app.remote.tools()}
        self.assertEqual(document["openapi"], "3.1.0")
        self.assertEqual(document["paths"].keys(), {"/api/"+name for name in tools})
        self.assertNotIn("/api/studio_start", document["paths"])
        for name, tool in tools.items():
            body = document["paths"]["/api/"+name]["post"]["requestBody"]["content"]["application/json"]
            self.assertEqual(body["schema"], tool["inputSchema"])

    # The page

    def test_only_the_page_that_performs_may_render_and_keep_a_checkpoint(self):
        self.assertEqual(self.poll()[0], 200)
        frame = dict(size=256, background="alpha", actors=[dict(effect="", values={})])
        checkpoint = dict(actors=[dict(profile="{}", away=False)], program={}, audio={})
        for path, body, expected in (("/render", frame, 200), ("/checkpoint", checkpoint, 204)):
            self.assertEqual(self.desk(path, dict(body, desk=DESK))[0], expected)
            status, reply = self.desk(path, dict(body, desk=OTHER))
            self.assertEqual((status, reply["code"]), (409, "not_owner"))
        blob = json.dumps(dict(desk=OTHER, seq=1, kind="picture")).encode()+b"\n"
        self.assertEqual(self.desk("/control/blob", blob)[0], 409)
        self.assertEqual(self.desk("/control/blob/get", dict(desk=OTHER, blob="x"))[0], 409)
        self.assertEqual(self.desk("/checkpoint/get", dict(desk=OTHER))[0], 200)
        status, reply = self.poll(OTHER)
        self.assertEqual((status, reply["code"], reply["owner"]["kind"]), (409, "not_owner", "headless"))

    def test_a_large_page_report_and_checkpoint_fit(self):
        library = dict(actors=[], parts={"1": "x"*70000})
        self.assertEqual(self.poll(sections=dict(library=library))[0], 200)
        self.assertEqual(self.desk("/control", Content_Length=str(host.MIB+1))[0], 413)
        saved = dict(desk=DESK, actors=[dict(profile="x"*2*host.MIB, away=False)])
        self.assertEqual(self.desk("/checkpoint", saved)[0], 204)

    def test_render_replies_name_the_newest_waiting_command(self):
        self.poll()
        self.render()
        self.assertEqual(self.headers["X-Studio-Commands"], "0")
        command = self.tool("studio_play", actor=1, action="heart", wait="none")
        self.render()
        self.assertEqual(self.headers["X-Studio-Commands"], str(command["seq"]))
        old = dict(desk=DESK, size=256, background="alpha", seq=1, actors=[dict(effect="", values={})])
        self.assertEqual(self.desk("/render", old)[0], 204)
        self.assertEqual(self.headers["X-Studio-Commands"], str(command["seq"]))

    def test_a_restored_page_cannot_undo_away(self):
        self.poll()
        self.assertEqual(self.desk("/checkpoint/get", dict(desk=DESK)), (204, b""))
        self.render("away")
        for kind, by in (("headless", "agent"), ("window", "operator")):
            self.app.remote.kind = kind
            restored = self.desk("/checkpoint/get", dict(desk=OTHER))[1]
            self.assertEqual([(a["away"], a["awayBy"]) for a in restored["actors"]], [(True, by)])
        saved = dict(actors=[dict(profile="{}", away=False, awayBy=None)], program=dict(height=540), audio=dict(volume=1))
        self.desk("/checkpoint", dict(saved, desk=DESK))
        restored = self.desk("/checkpoint/get", dict(desk=OTHER))[1]
        self.assertTrue(restored["actors"][0]["away"])
        self.render()
        self.assertEqual(self.desk("/checkpoint/get", dict(desk=OTHER))[1], saved)
        for bad in (dict(actors=[]), dict(actors=[1]), {}):
            self.assertEqual(self.desk("/checkpoint", dict(bad, desk=DESK))[0], 400)

    def test_the_person_grants_and_arms_with_the_desk_token(self):
        key = "live-secret-key"
        reply = self.desk("/agent", dict(grants=["broadcast"], paused=False))[1]
        self.assertEqual(reply["grants"], ["broadcast"])
        self.assertEqual(self.desk("/agent", dict(grants=["everything"]))[0], 400)
        self.poll()
        self.assertEqual(self.tool("studio_broadcast", operation="start")["code"], "not_ready")
        self.assertEqual(self.desk("/live/destination", dict(server="rtmp://host/app/", key="a b"))[0], 400)
        reply = self.desk("/live/destination", dict(server="rtmps://host/app/", key=key))[1]
        self.assertEqual(reply, dict(name="desk", secure=True))
        self.assertEqual(self.tool("studio_broadcast", operation="start", destination="env")["code"], "not_ready")
        seen = []
        self.perform(lambda command: seen.append(command["args"]) or {}, "studio_broadcast", operation="start")
        self.assertEqual(seen, [dict(operation="start", destination="desk")])
        self.app.arm("env", "rtmp://other/app", "k2")
        self.assertEqual(self.tool("studio_broadcast", operation="start")["code"], "invalid_argument")
        for secret in (key, "turn-pass", self.app.agent, self.app.control, self.app.program):
            self.assertEqual(self.app.remote.scrub("a "+secret), "a [private]")
        text = json.dumps(self.tool("studio_status", include=["log", "output"]))
        self.assertNotIn(key, text)
        self.assertNotIn("host/app", text)

    # Files

    def test_sound_reaches_the_page_as_a_blob_that_is_fetched_once(self):
        path = self.root/"hello.wav"
        path.write_bytes(wav())
        seen = []
        self.perform(lambda command: seen.append(command) or {}, "studio_say", actor=1, wav=str(path))
        self.assertEqual(seen[0]["args"], dict(actor=1))
        get = dict(desk=DESK, blob=seen[0]["blob"])
        self.assertEqual(self.desk("/control/blob/get", get), (200, wav()))
        self.assertEqual(self.headers["Content-Type"], "application/octet-stream")
        self.assertEqual(self.desk("/control/blob/get", get)[0], 404)

    def test_named_files_are_checked_before_the_page_sees_them(self):
        self.poll()
        good = [wav(), wav(44100, 2, 24), wav(48000, 1, 32, 3), wav(declared=0xffffffff)]
        bad = [b"", b"RIFF", wav(tag=2), wav(7999), wav(channels=3), wav(bits=12), wav(tag=3), wav(seconds=0),
               wav(seconds=300.1), wav()[:36], b"RIFX"+wav()[4:]]
        for data, valid in [(d, True) for d in good]+[(d, False) for d in bad]:
            self.assertEqual(host.is_wav(data), valid, data[:48])
        for data, valid in ((png(), True), (png(1024,1024), True), (png(1025,8), False), (png(0,8), False),
                            (b"GIF89a", False)):
            self.assertEqual(host.is_png(data), valid)
        note = self.root/"private.txt"
        note.write_text("private words")
        item = dict(actor=1, kind="prop", operation="save", name="hat")
        for tool, args in (("studio_say", dict(actor=1, wav=str(note))),
                           ("studio_library", dict(item, item=dict(png=str(note)))),
                           ("studio_say", dict(actor=1, wav=str(self.root))),
                           ("studio_say", dict(actor=1, wav=str(self.root/"missing.wav"))),
                           ("studio_say", dict(actor=1, wav=str(self.root/"\udc80.wav")))):
            error = self.tool(tool, **args)
            self.assertEqual(error["code"], "file_refused")
            self.assertNotIn("private", error["message"])
        for tool, args, path in (("studio_say", dict(actor=1, wav="hello.wav"), "wav"),
                                 ("studio_library", dict(item, item=dict(png="hat.png")), "item.png"),
                                 ("studio_profile", dict(actor=1, operation="load", path="hero.json"), "path")):
            error = self.tool(tool, **args)
            self.assertEqual((error["code"], error["details"]["path"]), ("invalid_argument", path))
        path = self.root/"long.wav"
        path.write_bytes(wav())
        with patch.object(host, "MIB", 3):
            self.assertEqual(self.tool("studio_say", actor=1, wav=str(path))["code"], "file_refused")
        self.assertFalse(self.app.blobs.items)

    @unittest.skipUnless(hasattr(os, "mkfifo"), "Needs named pipes")
    def test_a_pipe_or_a_way_out_of_the_allowed_folder_is_refused(self):
        self.poll()
        os.mkfifo(self.root/"pipe.wav")
        self.assertEqual(self.tool("studio_say", actor=1, wav=str(self.root/"pipe.wav"))["code"], "file_refused")
        show = self.root/"show"
        show.mkdir()
        for path in (self.root/"out.wav", show/"in.wav"):
            path.write_bytes(wav())
        (show/"link.wav").symlink_to(self.root/"out.wav")
        self.app.remote.hooks.folders = [show]
        for name in ("link.wav", "../out.wav"):
            self.assertEqual(self.tool("studio_say", actor=1, wav=f"{show}/{name}")["code"], "file_refused")
        self.assertEqual(self.tool("studio_say", actor=1, wav=str(show/"in.wav"), wait="none")["state"], "queued")
        (self.root/"far").symlink_to(self.root.parent)
        for path in (self.root.parent/"new.json", self.root/"far"/"new.json", show/".."/".."/"new.json"):
            error = self.tool("studio_profile", actor=1, operation="save", path=str(path))
            self.assertEqual(error["code"], "file_refused")
            self.assertFalse((self.root.parent/"new.json").exists())

    def test_a_new_file_goes_only_to_the_folders_of_the_show(self):
        with tempfile.TemporaryDirectory() as given:
            for folders in ([], [given]):
                hooks = host.Hooks(self.app, folders)
                self.app.recording.root.mkdir(exist_ok=True)
                for folder, allowed in ((self.root, True), (self.app.recording.root, True), (given, bool(folders)),
                                        (Path.home(), False)):
                    with self.subTest(folder=folder, folders=folders):
                        path = Path(folder)/"new.json"
                        if allowed:
                            self.assertEqual(hooks.place("path", str(path), new=True), path.resolve())
                        else:
                            with self.assertRaises(Refused) as error:
                                hooks.place("path", str(path), new=True)
                            self.assertEqual(error.exception.code, "file_refused")
                            self.assertIn(str(self.root), error.exception.message)

    def test_the_folder_rule_comes_before_any_look_at_the_disk(self):
        show = self.root/"show"
        show.mkdir()
        hooks = host.Hooks(self.app, [show])
        touched, real = [], host.Path.resolve
        def resolve(path, strict=False):
            touched.append(str(path))
            return real(path, strict)
        messages = set()
        with patch.object(host.Path, "resolve", resolve):
            for name in ("hero.inx", "missing.wav"):
                for new in (False, True):
                    path = (self.root.parent if new else self.root)/name
                    with self.assertRaises(Refused) as error:
                        hooks.place("wav", str(path), new)
                    messages.add((new, error.exception.message))
                    self.assertFalse({str(path), str(path.parent)} & set(touched))
                    touched.clear()
        self.assertEqual(len(messages), 2, "The reply tells whether the file exists")

    def test_blobs_have_one_common_limit_and_expire(self):
        blobs = host.Blobs()
        with patch.object(host, "MAX_BLOBS", 10), patch.object(host, "time") as clock:
            clock.monotonic.return_value = 0
            first = blobs.put(b"123456")
            with self.assertRaises(Refused) as error:
                blobs.put(b"12345")
            self.assertEqual(error.exception.code, "busy")
            clock.monotonic.return_value = 61
            self.assertIsNone(blobs.take(first))
            blobs.put(b"1234567890")

    def test_a_profile_is_a_new_private_file(self):
        path = self.root/"hero.json"
        def answer(command, data=b'{"version":3}'):
            self.assertNotIn("path", command["args"])
            header = dict(desk=DESK, seq=command["seq"], kind="profile")
            self.assertEqual(self.desk("/control/blob", json.dumps(header).encode()+b"\n"+data), (200, dict(accepted=True)))
        save = dict(actor=1, operation="save", path=str(path), wait="settled")
        self.assertEqual(self.perform(answer, "studio_profile", **save)["data"], dict(path=str(path), bytes=13))
        self.assertEqual(path.read_bytes(), b'{"version":3}')
        if os.name == "posix":
            self.assertEqual(path.stat().st_mode & 0o777, 0o600)
        self.assertEqual(self.tool("studio_profile", **save)["code"], "file_refused")
        # Somebody else can make the file while the page writes its profile.
        path.unlink()
        def late(command):
            path.write_text("mine")
            answer(command)
        self.assertEqual(self.perform(late, "studio_profile", **save)["code"], "file_refused")
        self.assertEqual(path.read_text(), "mine")
        load = self.perform(lambda command: {}, "studio_profile", actor=1, operation="load", path=str(path))
        self.assertEqual(load["code"], "file_refused")

    # Pictures and values

    def test_a_picture_is_one_published_frame_with_its_values(self):
        library = dict(actors=[dict(actor=1, axes=[dict(key="100:0", channel="yaw"), dict(key="120:0", channel="mouth")])])
        self.poll(sections=dict(library=library))
        frame = self.render()
        status, reply = self.picture(999, frame, values=True)
        self.assertEqual((status, reply["images"]), (200, [dict(mimeType="image/jpeg", data="anBlZw==")]))
        self.assertEqual(reply["result"], dict(frame=frame, width=640, height=360, actors=[
            dict(actor=1, away=False, expression="smile", playing=["Wave"], values=dict(yaw=.5, mouth=.5))]))
        values = self.tool("studio_status", include=["values"])["values"]
        self.assertEqual(values, dict(frame=frame, actors=[
            dict(actor=1, parameters={"100:0": 15, "120:0": 1}, channels=dict(yaw=.5, mouth=.5))]))
        self.assertNotIn("values", self.picture(frame)[1]["result"]["actors"][0])
        with patch.object(host, "FRAME_LIFETIME", 0):
            self.assertEqual(self.picture(frame, frame, frame)[1]["error"]["code"], "not_ready", "An old frame")

    def test_a_picture_from_before_away_never_leaves_the_host(self):
        self.poll()
        frame = self.render()
        def away():
            self.render("away")
            return frame
        status, reply = self.picture(away, self.render, values=True)
        self.assertEqual(status, 200)
        self.assertGreater(reply["result"]["frame"], frame+1)
        self.render("away")
        status, reply = self.picture(frame, frame, frame)
        self.assertEqual((status, reply["error"]["code"]), (409, "not_ready"))
        hidden = self.render("away")
        actor = self.picture(hidden, values=True)[1]["result"]["actors"][0]
        self.assertEqual(actor, dict(actor=1, away=True, expression=None, playing=None, values=None))
        values = self.tool("studio_status", include=["values"])["values"]["actors"]
        self.assertEqual(values, [dict(actor=1, parameters=None, channels=None)])

    # Outputs

    def test_the_host_saves_a_recording_whose_page_is_gone(self):
        self.poll()
        session = self.record(frames=3)
        self.lose_page()
        self.assertEqual(self.tool("studio_status")["record"]["state"], "recording")
        record = self.tool("studio_record", operation="stop", wait="ended")
        self.assertEqual(record["data"], dict(directory=session["directory"], bytes=len(WEBM), frames=3, seconds=.08))
        self.assertEqual(record["notes"][0]["code"], "ended_by_host")
        self.assertTrue((Path(session["directory"])/"session.json").is_file())
        news = self.tool("studio_wait", after=0, kinds=["record"])["events"]
        self.assertEqual([(event["code"], event["text"]) for event in news], [("saved", session["directory"])])
        self.assertEqual(self.tool("studio_record", operation="stop")["code"], "not_active")
        self.assertEqual(self.tool("studio_broadcast", operation="stop")["code"], "not_active")
        self.app.broadcast.config, self.app.broadcast.done, self.app.broadcast.started = dict(live=True), Mock(), 0
        self.assertEqual(self.tool("studio_status")["broadcast"]["state"], "stalled")
        self.assertEqual(self.tool("studio_broadcast", operation="stop", wait="ended")["state"], "ended")
        self.assertIsNone(self.app.broadcast.config)

    def test_another_page_ends_the_outputs_of_the_former_one(self):
        self.poll()
        session = self.record()
        self.assertEqual(self.poll(OTHER, "window", claim=True)[0], 200)
        news = self.tool("studio_wait", after=0, kinds=["record"])["events"]
        self.assertEqual([event["code"] for event in news], ["failed"])
        self.assertIn(session["directory"], news[0]["text"])
        self.assertFalse(self.app.recording.active)
        # The same page polling again ends nothing.
        self.app.recording.start(540, False)
        self.poll(OTHER, "window")
        time.sleep(.05)
        self.assertTrue(self.app.recording.active)

    def test_a_new_broadcast_does_not_end_with_what_the_former_page_left(self):
        broadcast = self.app.broadcast
        # The disk is slow, and the page that took over goes live meanwhile.
        for before, after, ends in (("old", "old", True), ("old", "new", False), (None, "new", False)):
            broadcast.config, broadcast.token, broadcast.done = before and {"live": True}, before, Mock()
            def save():
                broadcast.config, broadcast.token = {"live": True}, after
            with self.subTest(before=before, after=after), patch.object(self.app, "drop_recording", side_effect=save):
                self.app.drop_outputs()
                self.assertEqual(broadcast.config is None, ends)
        broadcast.end()

    def test_the_host_notices_what_stops_by_itself(self):
        app = self.app
        self.poll()
        session = self.record()
        app.recording.updated -= 21
        app.camera = Mock(error="unplugged", frame=(0, None))
        with patch.object(app.ended, "wait", side_effect=[False, False, True]):
            app.watch()
        app.camera = None
        app.broadcast.silent()
        news = self.tool("studio_wait", after=0, kinds=["record", "broadcast", "camera"])["events"]
        self.assertEqual([(event["kind"], event["code"]) for event in news],
                         [("record", "failed"), ("camera", "failed"), ("broadcast", "failed")])
        self.assertTrue((Path(session["directory"])/"session.json").is_file())

    def test_exports_run_in_the_host_and_name_their_take(self):
        self.poll()
        self.assertEqual(self.tool("studio_record", operation="export_inx")["code"], "not_ready")
        self.assertEqual(self.tool("studio_record", operation="export_iki")["code"], "not_ready")
        session = self.record()
        self.assertEqual(self.tool("studio_record", operation="export_clips")["code"], "not_ready")
        self.app.recording.stop_any()
        name = Path(session["directory"]).name
        self.assertEqual(self.tool("studio_record", operation="export_inx", take="Studio-other")["code"], "unknown_name")
        with patch("recording.split_media", return_value=dict(directory="clips", count=2)) as split:
            record = self.tool("studio_record", operation="export_clips", take=name, wait="ended")
            self.tool("studio_record", operation="export_clips", minutes=15, wait="ended")
        self.assertEqual(record["data"], dict(directory="clips", count=2))
        self.assertEqual([call.args for call in split.call_args_list], [(Path(session["directory"]), 5),
                                                                        (Path(session["directory"]), 15)])
        with patch("recording.export_take", return_value=dict(directory="takes", files=["take.iki"])) as copy:
            args = dict(operation="export_iki", take=name, id="recorded", wait="ended")
            result = self.tool("studio_record", **args)
            self.assertEqual(self.tool("studio_record", **args), result)
            self.assertEqual((result["state"], result["data"]["files"]), ("ended", ["take.iki"]))
            copy.assert_called_once_with(self.app.recording.core, self.app.recording.models,
                                         Path(session["directory"]), iki=True)
        def busy(*_, iki):
            self.assertFalse(iki)
            self.assertEqual(self.tool("studio_status")["record"]["state"], "exporting")
            self.assertEqual(self.tool("studio_record", operation="export_clips")["code"], "not_ready")
            self.assertEqual(self.tool("studio_record", operation="export_iki")["code"], "not_ready")
            return dict(directory="takes", files=[])
        with patch("recording.export_take", side_effect=busy):
            record = self.tool("studio_record", operation="export_inx", wait="ended")
            self.assertEqual((record["state"], record["data"]), ("ended", dict(directory="takes", files=[])))
        with patch("recording.export_take", side_effect=ValueError("No space")):
            self.assertEqual(self.tool("studio_record", operation="export_inx", wait="ended")["code"], "operation_failed")
        takes = self.tool("studio_status", include=["takes"])["takes"]
        self.assertEqual(takes, [dict(name=name, seconds=.001, frames=1, exports=[])])

    def test_desk_iki_export_uses_the_last_finished_recording(self):
        self.poll()
        session = self.record()
        self.assertEqual(self.desk("/record/iki")[0], 400)
        self.app.recording.stop_any()
        expected = dict(directory="takes", files=["take.iki"])
        with patch("recording.export_take", return_value=expected) as copy:
            self.assertEqual(self.desk("/record/iki"), (200, expected))
            copy.assert_called_once_with(self.app.recording.core, self.app.recording.models,
                                         Path(session["directory"]), iki=True)

    def test_status_names_what_only_the_host_knows(self):
        self.poll()
        self.app.supervisor = Mock(restarts=2)
        self.app.camera = Mock(error="unplugged", frame=(time.monotonic(), None))
        status = self.tool("studio_status", include=["output"])
        self.app.camera = None
        self.assertEqual(status["desk"]["restarts"], 2)
        self.assertEqual((status["camera"]["enabled"], status["camera"]["error"]), (True, "unplugged"))
        url = f"http://{self.address}/#view={self.app.program}"
        self.assertEqual(status["output"], dict(url=url, width=960, height=540))
        self.assertEqual(status["record"], dict(state="idle", error=None, seconds=0, bytes=0, directory=None))
        self.assertEqual(status["broadcast"], dict(FIXTURE["status"]["default"]["broadcast"]))

    def test_status_says_when_the_program_is_slow_and_what_to_change(self):
        def slow(hidden=False, workers=1, limit=None, **program):
            self.app.workers = workers
            status = self.status()
            status["program"].update(program)
            status["desk"]["hidden"] = hidden
            status["broadcast"]["renderLimit"] = limit
            self.poll(status=status)
            return self.tool("studio_status")["program"].get("slow", "")
        self.assertEqual(slow(actualFps=23), "")
        self.assertEqual(slow(actualFps=12, ready=False), "")
        self.assertEqual(slow(actualFps=12, limit=15), "")
        text = slow(actualFps=12, size=384, fps=30)
        for part in ("12 of 30 frames per second", "a size below 384", "fps below 30", "more workers (1 of 4 now)"):
            self.assertIn(part, text)
        self.assertNotIn("workers", slow(actualFps=12, workers=4))
        self.assertIn("more workers", slow(actualFps=8, size=256, fps=15))
        self.assertIn("hidden tab", slow(actualFps=1, hidden=True))

    # The end

    def test_quit_lets_the_page_finish_the_recording(self):
        self.poll()
        session = self.record()
        self.assertEqual(self.desk("/quit"), (204, b""))
        deadline = time.monotonic()+5
        while not self.app.ended.is_set() and time.monotonic() < deadline:
            for command in self.poll()[1].get("commands", ()):
                self.assertEqual((command["tool"], command["args"]), ("studio_record", dict(operation="stop")))
                saved = self.desk("/record/finish", dict(id=session["id"], durationMs=70, chunks=1))[1]
                self.assertEqual(self.poll(results=[dict(seq=command["seq"], state="ended", data=saved)])[0], 200)
                break
            time.sleep(.01)
        self.assertTrue(self.app.ended.is_set())
        info = json.loads((Path(session["directory"])/"session.json").read_text())
        self.assertEqual(info["durationMs"], 70)

    def test_a_silent_page_cannot_hold_up_the_end(self):
        self.poll()
        session = self.record()
        with patch.object(host, "SAVE_WAIT", .2):
            self.app.stop()
            self.assertTrue(self.app.ended.wait(3))
        self.assertTrue((Path(session["directory"])/"session.json").is_file())

    def test_a_quit_that_abandons_the_recording_does_not_finish_it(self):
        self.poll()
        session = self.record()
        self.app.remote.hooks.quit(False)
        self.assertTrue(self.app.ended.wait(1))
        self.assertFalse(self.app.recording.active)
        self.assertFalse((Path(session["directory"])/"session.json").exists())

    def test_an_offline_quit_saves_or_abandons_the_recording(self):
        self.poll()
        session = self.record()
        self.lose_page()
        reply = self.tool("studio_quit", finish=False, wait="ended")
        self.assertEqual(reply["data"], dict(recording=None, broadcast=False))
        self.assertTrue((Path(session["directory"])/"program.part.webm").is_file())
        self.assertTrue(self.app.ended.wait(3))

    def test_the_end_waits_for_an_export(self):
        self.app.recording.exporting = True
        self.app.stop()
        self.assertFalse(self.app.ended.wait(.3))
        self.app.recording.exporting = False
        self.assertTrue(self.app.ended.wait(3))

    def test_an_export_that_does_not_end_is_stopped_and_leaves_nothing(self):
        self.poll()
        session = self.record()
        self.app.recording.stop_any()
        folder = Path(session["directory"])
        ffmpeg = self.root/"bin"/"ffmpeg"
        ffmpeg.parent.mkdir()
        ffmpeg.write_text(f"#!/bin/sh\ntouch {self.root}/began\nexec sleep 60\n")
        ffmpeg.chmod(0o700)
        with (patch.dict(os.environ, PATH=f"{ffmpeg.parent}:{os.environ['PATH']}"), patch.object(host, "EXPORT_WAIT", .2),
              patch.object(host, "SAVE_WAIT", .1)):
            # From the desk: its request must not hold up the end either.
            export = threading.Thread(target=self.desk, args=("/record/clips", dict(minutes=5)))
            export.start()
            while not (self.root/"began").exists():
                time.sleep(.01)
            self.assertTrue(list(folder.glob("clips-*")))
            self.app.stop()
            self.assertEqual(self.desk("/record/clips", dict(minutes=5))[1], dict(error="The Studio is closing."))
            self.assertEqual(self.desk("/record/iki")[1], dict(error="The Studio is closing."))
            self.assertTrue(self.app.ended.wait(3))
        export.join(3)
        self.assertFalse(export.is_alive())
        self.assertFalse(list(folder.glob("clips-*")))

    def test_every_end_has_a_limit(self):
        for exporting, finish, limit in ((False, True, 17), (True, True, 47), (True, False, 17)):
            self.app.ending, self.app.recording.exporting = True, exporting
            with patch.object(host.threading, "Timer") as timer:
                self.app.stop(finish)
            timer.assert_called_once_with(limit, self.app.abandon)
        self.app.recording.exporting = False

    def test_a_slow_client_cannot_hold_up_the_end(self):
        head = f"POST /control HTTP/1.1\r\nHost: {self.address}\r\nAuthorization: Bearer {self.app.control}\r\n"
        with socket.create_connection(self.address.split(":")) as body, socket.create_connection(self.address.split(":")) as header:
            body.sendall(f"{head}Content-Length: 99\r\n\r\n".encode())
            header.sendall(head.encode())
            stop = threading.Event()
            def drip():
                while not stop.wait(.2):
                    with suppress(OSError):
                        body.sendall(b" ")
                        header.sendall(b"a: b\r\n")
            slow = threading.Thread(target=drip)
            slow.start()
            time.sleep(.3)
            self.app.shutdown()
            began = time.monotonic()
            self.server.server_close()
            self.assertLess(time.monotonic()-began, 1.5)
            stop.set()
            slow.join()

    def test_a_signal_limits_how_long_the_end_may_take(self):
        self.app.recording.exporting = True
        with patch.object(host.threading, "Timer") as timer:
            self.app.stop(limit=.2)
        self.assertTrue(self.app.ended.wait(3))
        timer.assert_called_once_with(5.2, self.app.abandon)
        del self.app.abandon
        self.app.unregister = Mock()
        with patch.object(host.os, "_exit") as leave:
            self.app.abandon()
        self.app.unregister.assert_called_once_with()
        leave.assert_called_once_with(1)

    def test_only_a_studio_that_nobody_can_reach_ends_by_itself(self):
        app = self.app
        app.began = app.viewed = time.monotonic()-601
        ages = dict(agent=None, person=None, desk=.1)
        with patch.object(app.remote, "ages", side_effect=lambda: ages):
            self.assertFalse(app.unattended())
            app.unreachable = True
            self.assertTrue(app.unattended())
            for name in ("agent", "person"):
                ages[name] = 599
                self.assertFalse(app.unattended())
                ages[name] = 601
            self.assertTrue(app.unattended())
            self.poll()
            session = self.record()
            self.assertFalse(app.unattended())
            app.recording.stop_any()
            app.broadcast.config = dict(live=True)
            self.assertFalse(app.unattended())
            app.broadcast.config = None
            app.camera = Mock(error=None)
            self.assertFalse(app.unattended())
            app.camera.error = "unplugged"
            self.assertTrue(app.unattended())
            app.camera = None
            self.http("POST", "/view", b"0", app.program)
            self.assertFalse(app.unattended(), "OBS shows the program")
        self.assertTrue(Path(session["directory"]).is_dir())


class TestTwoPerformers(AgentCase):
    actors = 2

    def test_a_picture_hides_only_the_one_who_is_away(self):
        self.poll()
        frame = self.render("", "away")
        actors = self.picture(frame, values=True)[1]["result"]["actors"]
        self.assertEqual([(a["actor"], a["away"], a["values"] is None) for a in actors],
                         [(1, False, False), (2, True, True)])

    def test_values_hide_a_performer_whose_away_frame_failed(self):
        self.poll()
        self.render()
        self.app.actors[1].frame = Mock(side_effect=ValueError)
        away = [dict(effect=effect, zoom=1, offset=0, values={}) for effect in ("away", "")]
        frame = dict(desk=DESK, size=256, background="alpha", seq=self.seq+1, actors=away)
        self.assertEqual(self.desk("/render", frame)[0], 400)
        actors = self.tool("studio_status", include=["values"])["values"]["actors"]
        self.assertEqual([actor["parameters"] is None for actor in actors], [True, False])


CORE = r"""
import json, os, sys
open(sys.argv[0]+".env", "a").write(json.dumps(dict(os.environ))+"\n")
for line in sys.stdin.buffer:
    request = json.loads(line)
    result = dict(open=dict(model={}), bounds=dict(bounds=[0,0,1,1])).get(request["op"], {})
    size = 4*request["width"]*request["height"] if request["op"] == "render" else 0
    if size:
        result = dict(bytes=size, values={})
    sys.stdout.buffer.write(json.dumps(dict(succeeded=True, result=result)).encode()+b"\n"+bytes(size))
    sys.stdout.buffer.flush()
"""
# A page without a browser: it draws, takes commands and records.
PAGE = r"""
import json, os, re, sys, threading, time, urllib.error, urllib.parse, urllib.request
page = open(urllib.parse.urlsplit(sys.argv[-1]).path).read()
url = json.loads(re.search(r"replace\((.*)\)<", page)[1])
with open(sys.argv[0]+".log", "a") as log:
    log.write(json.dumps(dict(pid=os.getpid(), argv=sys.argv[1:], env=dict(os.environ), url=url))+"\n")
if os.path.exists(sys.argv[0]+".broken"):
    sys.exit("No usable sandbox!")
threading.Thread(target=lambda: (os.read(3, 1), os._exit(0)), daemon=True).start()
base, _, fragment = url.partition("/#")
token, desk = dict(urllib.parse.parse_qsl(fragment))["desk"], os.urandom(16).hex()
def post(path, body, raw=b""):
    data = json.dumps(body).encode()+raw
    request = urllib.request.Request(base+path, data, {"Authorization": "Bearer "+token})
    with urllib.request.urlopen(request, timeout=5) as reply:
        data = reply.read()
        return json.loads(data) if data and reply.headers["Content-Type"] == "application/json" else data
status = json.loads(open(os.environ["FIXTURE"]).read())["control"]["request"]["status"]
status["actors"] = status["actors"][:1]
after, results, take, rows, chunks = 0, [], None, [], 0
seq = post("/info", {})["seq"]
def draw():
    global seq
    seq += 1
    post("/render", dict(desk=desk, size=256, background="alpha", seq=seq, epoch=0,
                         actors=[dict(effect="", zoom=1, offset=0, values={})]))
while True:
    try:
        reply = post("/control", dict(desk=desk, after=after, status=status, results=results))
        results = []
        draw()
        for command in reply["commands"]:
            after, data = command["seq"], {}
            operation = command["args"].get("operation")
            if operation == "start":
                take, chunks, began = post("/record/start", dict(height=540, audio=False)), 0, time.monotonic()
                draw()
                post("/record/chunk", dict(id=take["id"], index=0, frames=[[0, seq]]), b"\n\x1aE\xdf\xa3webm")
            elif operation == "stop":
                data = post("/record/finish", dict(id=take["id"], durationMs=1234, chunks=1))
            results.append(dict(seq=command["seq"], state="ended", data=data))
    except urllib.error.HTTPError as error:
        if error.code != 409:
            raise
    time.sleep(.02)
"""


@unittest.skipUnless(os.name == "posix", "The stand-in programs are scripts")
class TestProcess(unittest.TestCase):
    """The whole host as a process, with stand-ins for the core and the browser."""
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        for name, text in (("core", CORE), ("chromium", PAGE)):
            (self.root/name).write_text(f"#!{sys.executable} -I\n{text}")
            (self.root/name).chmod(0o700)
        (self.root/"hero.inx").write_bytes(b"model")
        self.config = self.root/"config"

    def start(self, *args, **env):
        program = ("import sys; sys.path.insert(0, sys.argv.pop(1)); import host, json, os, signal; from pathlib import Path; "
                   # A shell starts background jobs with SIGINT ignored, and the host respects that.
                   "signal.signal(signal.SIGINT, signal.default_int_handler); "
                   "host.UNATTENDED = float(os.environ.get('UNATTENDED', host.UNATTENDED)); "
                   "host.SAVE_WAIT = json.loads(os.environ.get('SAVE_WAIT', '12')); "
                   "host.main(dict.fromkeys(host.WEB, b'') | {'tools.json': Path(host.__file__).with_name('tools.json')"
                   ".read_bytes(), 'version': b'9.9'}, managed=True)")
        env = dict(os.environ, FIXTURE=str(HERE/"fixtures"/"control.json"), SOUL2D_STUDIO_BROWSER=str(self.root/"chromium"),
                   TMPDIR=str(self.root), **env)
        for name in ("SOUL2D_STUDIO_ALLOW", "SOUL2D_STUDIO_NO_SANDBOX"):
            env.pop(name, None)
        process = subprocess.Popen(
            [sys.executable, "-I", "-c", program, HERE, "--core", self.root/"core", "--config-dir", self.config,
             "--recordings", self.root/"shows", *args, self.root/"hero.inx"],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, env=env, text=True)
        def end():
            process.kill()
            process.wait()
            for pipe in (process.stdin, process.stdout, process.stderr):
                pipe.close()
        self.addCleanup(end)
        return process

    def announced(self, process):
        line = json.loads(process.stdout.readline())
        self.assertEqual(line.keys(), {"port", "pid"})
        self.assertEqual(line["pid"], process.pid)
        return self.connect(line["port"])

    def connect(self, port):
        self.port = port
        address, self.token = (self.config/f"mcp-{port}.token").read_text().splitlines()
        self.assertEqual(address, f"127.0.0.1:{port}")
        for _ in range(200):
            if self.tool("studio_status")["connected"]:
                return
            time.sleep(.02)
        self.fail("The page did not connect")

    def tool(self, name, **args):
        with closing(http.client.HTTPConnection("127.0.0.1", self.port, timeout=30)) as client:
            client.request("POST", "/api/"+name, json.dumps(args), {"Authorization": "Bearer "+self.token})
            reply = json.loads(client.getresponse().read())
        return reply["result"] if reply["ok"] else reply["error"]

    def record(self):
        record = self.tool("studio_record", operation="start", wait="ended", timeoutMs=5000)
        self.assertEqual(record["state"], "ended", record)
        return self.tool("studio_status")["record"]["directory"]

    def pages(self):
        return [json.loads(line) for line in (self.root/"chromium.log").read_text().splitlines()]

    def assert_ended(self, process, directory, duration=1234):
        self.assertEqual(process.wait(10), 0, "See the error output")
        self.assertEqual(json.loads((Path(directory)/"session.json").read_text())["durationMs"], duration)
        self.assertEqual(list(self.config.iterdir()), [])
        self.assertFalse(list(self.root.glob("soul2d-desk-*")), "The browser's profile is left")
        for page in self.pages():
            with self.assertRaises(ProcessLookupError):
                os.kill(page["pid"], 0)

    def test_sigterm_finishes_the_recording_and_cleans_up(self):
        secret = dict(SOUL2D_STREAM_SERVER="rtmps://host/app", SOUL2D_STREAM_KEY="live-key",
                      SOUL2D_STUDIO_ICE='{"url":"turn:host","user":"u","password":"turn-pass"}')
        process = self.start("--headless", "--mcp-http", "--announce", **secret)
        self.announced(process)
        for path in self.config.iterdir():
            self.assertEqual(path.stat().st_mode & 0o777, 0o600)
        about = json.loads((self.config/f"mcp-{self.port}.json").read_text())
        self.assertEqual(about.keys(), FIXTURE["hostFiles"]["mcp-40123.json"].keys())
        self.assertEqual((about["kind"], about["pid"], about["title"], about["version"], about["auth"]),
                         ("studio", process.pid, "hero.inx", "9.9", "token-file"))
        status = self.tool("studio_status")
        self.assertEqual(status["agent"], dict(paused=False, grants=["record"],
                                               destinations=[dict(name="env", secure=True)]))
        directory = self.record()
        page = self.pages()[0]
        token = page["url"].split("desk=")[1].split("&")[0]
        with closing(http.client.HTTPConnection("127.0.0.1", self.port, timeout=30)) as client:
            client.request("POST", "/info", headers={"Authorization": "Bearer "+token})
            self.assertEqual(json.loads(client.getresponse().read())["ice"],
                             dict(url="turn:host", user="u", password="turn-pass", relay=False))
        process.send_signal(signal.SIGTERM)
        self.assert_ended(process, directory)
        self.assertTrue(page["url"].endswith("&headless=1"))
        self.assertNotIn(token, json.dumps(page["argv"]))
        self.assertNotIn("--no-sandbox", page["argv"])
        self.assertNotIn("--use-fake-ui-for-media-stream", page["argv"])
        output = process.stderr.read()+process.stdout.read()
        for text in (json.dumps(page["env"]), (self.root/"core.env").read_text(), output):
            for name in ("live-key", "turn-pass", "SOUL2D_STREAM_SERVER"):
                self.assertNotIn(name, text)
        self.assertNotIn(self.token, output)
        self.assertNotIn(token, output)

    def test_the_show_outlives_its_client_unless_told_otherwise(self):
        for stdio in (True, False):
            for flags, outlives in ((["--exit-with-client"], False), ([], True)):
                with self.subTest(stdio=stdio, outlives=outlives):
                    process = self.start("--headless", *(["--mcp"] if stdio else ["--mcp-http", "--announce"]), *flags)
                    if stdio:
                        process.stdin.write('{"jsonrpc":"2.0","id":1,"method":"ping"}\n')
                        process.stdin.flush()
                        self.assertEqual(json.loads(process.stdout.readline())["result"], {})
                        self.connect(int(process.stderr.readline().rpartition(":")[2].split("/")[0]))
                    else:
                        self.announced(process)
                    directory = self.record()
                    process.stdin.close()
                    if outlives:
                        time.sleep(.5)
                        self.assertEqual(self.tool("studio_status")["record"]["state"], "idle")
                        self.assertFalse((Path(directory)/"session.json").exists())
                        process.send_signal(signal.SIGINT if stdio else signal.SIGHUP)
                    self.assert_ended(process, directory)

    def test_the_desk_of_a_studio_without_a_window_is_in_a_private_file(self):
        process = self.start("--headless", "--mcp-http", "--announce")
        self.announced(process)
        path = self.config/f"mcp-{self.port}.desk"
        url = path.read_text()
        self.assertRegex(url, rf"\Ahttp://127\.0\.0\.1:{self.port}/#desk=[\w-]+\n\Z")
        self.assertEqual(self.pages()[0]["url"], url.strip()+"&headless=1")
        self.assertEqual(path.stat().st_mode & 0o777, 0o600)
        error = self.tool("studio_guest", operation="join", code="x"*50)
        self.assertEqual(error["code"], "grant_required", error)
        self.assertIn(f"njc open studio --port {self.port}", error["message"])
        self.assertNotIn(url.split("desk=")[1].strip(), json.dumps(error))
        process.send_signal(signal.SIGTERM)
        self.assertEqual(process.wait(10), 0)
        self.assertFalse(path.exists())

    def test_the_desk_file_of_a_killed_studio_is_replaced_and_any_other_kept(self):
        path = self.root/"desk.url"
        urls = set()
        for how in (signal.SIGKILL, signal.SIGTERM):
            process = self.start("--headless", "--mcp-http", "--announce", "--desk-file", path)
            self.announced(process)
            urls.add(path.read_text())
            process.send_signal(how)
            process.wait(10)
        self.assertEqual(len(urls), 2)
        self.assertFalse(path.exists())
        (self.root/"letter").write_text("Dear")
        for kind in ("text", "link", "folder"):
            if kind == "text":
                path.write_text("mine")
            elif kind == "link":
                path.symlink_to(self.root/"letter")
            else:
                path.mkdir()
            process = self.start("--headless", "--mcp-http", "--announce", "--desk-file", path)
            out, err = process.communicate(timeout=10)
            self.assertEqual((process.returncode, out, err), (1, "", "file_refused: --desk-file exists already. "
                                                              "Choose a new file.\n"))
            if kind != "folder":
                path.unlink()
        self.assertEqual((self.root/"letter").read_text(), "Dear")

    def test_the_next_start_removes_what_a_killed_host_left(self):
        first = self.start("--headless", "--mcp-http", "--announce")
        self.announced(first)
        left = next(self.root.glob("soul2d-desk-*"))
        second = self.start("--headless", "--mcp-http", "--announce")
        self.announced(second)
        self.assertTrue(left.exists(), "The profile of a Studio that runs is gone")
        first.kill()
        first.wait()
        self.assertTrue(left.exists())
        second.send_signal(signal.SIGTERM)
        self.assertEqual(second.wait(10), 0)
        third = self.start("--headless", "--mcp-http", "--announce")
        self.announced(third)
        self.assertFalse(left.exists())
        third.send_signal(signal.SIGTERM)
        self.assertEqual(third.wait(10), 0)

    def test_a_headless_studio_picks_its_workers(self):
        cpus = len(os.sched_getaffinity(0)) if hasattr(os, "sched_getaffinity") else os.cpu_count()
        for flags, workers in ((["--headless"], max(1, min(4, cpus//2))), (["--headless", "--workers", "2"], 2),
                               (["--no-browser", "--desk-file", self.root/"desk.url"], 1),
                               (["--headless", self.root/"hero.inx"], 2)):  # One for each of two performers.
            with self.subTest(flags=flags):
                (self.root/"core.env").unlink(missing_ok=True)
                process = self.start("--mcp-http", "--announce", *flags)
                process.stderr.readline()  # The address comes after the models are open.
                self.assertEqual(len((self.root/"core.env").read_text().splitlines()), workers)
                process.send_signal(signal.SIGTERM)
                self.assertEqual(process.wait(10), 0)

    def test_quit_answers_and_then_ends(self):
        process = self.start("--headless", "--mcp-http", "--announce")
        self.announced(process)
        directory = self.record()
        self.assertEqual(self.tool("studio_quit", wait="ended")["state"], "ended")
        self.assert_ended(process, directory)

    def test_a_dead_browser_comes_back_and_its_recording_is_kept(self):
        process = self.start("--headless", "--mcp-http", "--announce")
        self.announced(process)
        directory = self.record()
        os.kill(self.pages()[0]["pid"], signal.SIGKILL)
        for _ in range(100):
            news = self.tool("studio_wait", after=0, kinds=["desk", "record"])["events"]
            codes = [(event["kind"], event["code"]) for event in news]
            if ("desk", "replaced") in codes or codes.count(("desk", "connected")) == 2:
                break
            time.sleep(.05)
        self.assertEqual([code for code in codes if code != ("desk", "lost")][:3],
                         [("desk", "connected"), ("record", "failed"), ("desk", "restarted")])
        # The ledger learns it at once, not from the silence.
        self.assertEqual([event["text"] for event in news if event["code"] == "lost"], ["The browser ended."])
        self.assertEqual(len(self.pages()), 2)
        self.assertTrue(self.tool("studio_status")["connected"])
        self.assertEqual(self.tool("studio_status")["desk"]["restarts"], 1)
        self.assertTrue((Path(directory)/"session.json").is_file())
        # A killed host takes its browser with it.
        process.kill()
        process.wait()
        for _ in range(100):
            try:
                os.kill(self.pages()[1]["pid"], 0)
            except ProcessLookupError:
                return
            time.sleep(.02)
        self.fail("The browser outlived the host")

    def test_a_launcher_that_stopped_reading_does_not_end_the_supervision(self):
        process = self.start("--headless", "--mcp-http", "--announce")
        process.stdout.close()
        self.connect(int(process.stderr.readline().rpartition(":")[2].split("/")[0]))
        time.sleep(.5)  # The supervisor announces it now.
        os.kill(self.pages()[0]["pid"], signal.SIGKILL)
        for _ in range(200):
            if len(self.pages()) == 2:
                break
            time.sleep(.02)
        self.assertEqual(len(self.pages()), 2)
        process.send_signal(signal.SIGTERM)
        self.assertEqual(process.wait(10), 0)

    def test_a_signal_while_the_persons_browser_opens_cleans_up(self):
        opener = self.root/"opener"
        opener.write_text(f"#!/bin/sh\ntouch {self.root}/opening\nsleep 1\n")
        opener.chmod(0o700)
        # The second one is forced to end while the opener still holds it up.
        for wait, status in (("12", 0), ("-4.9", 1)):
            process = self.start("--mcp-http", BROWSER=f"{opener} %s", SAVE_WAIT=wait)
            while not (self.root/"opening").exists():
                time.sleep(.01)
            (self.root/"opening").unlink()
            self.assertEqual(len(list(self.config.iterdir())), 2)
            process.send_signal(signal.SIGTERM)
            self.assertEqual(process.wait(10), status)
            self.assertEqual(list(self.config.iterdir()), [])

    def test_a_headless_studio_without_a_client_ends_when_nobody_uses_it(self):
        self.assertEqual(self.start("--headless", "--mcp-http", UNATTENDED=".5").wait(10), 0)
        self.assertEqual(list(self.config.iterdir()), [])
        # The client on stdio is there, however quiet it is.
        process = self.start("--headless", "--mcp", UNATTENDED=".5")
        with self.assertRaises(subprocess.TimeoutExpired):
            process.wait(3)
        process.stdin.close()
        self.assertEqual(process.wait(10), 0)

    def test_what_a_person_allowed_at_launch_reaches_the_ledger_and_the_browser(self):
        sound, show = self.root/"hello.wav", self.root/"show"
        sound.write_bytes(wav())
        show.mkdir()
        process = self.start("--headless", "--mcp-http", "--announce", "--agent-allow", "none,devices", "--agent-files", show)
        self.announced(process)
        self.assertEqual(self.tool("studio_status")["agent"]["grants"], ["devices"])
        self.assertEqual(self.tool("studio_say", actor=1, wav=str(sound))["code"], "file_refused")
        self.assertIn("--use-fake-ui-for-media-stream", self.pages()[0]["argv"])

    def test_a_browser_that_cannot_start_is_named_on_the_last_line(self):
        (self.root/"chromium.broken").touch()
        for args, code in (([], "browser_sandbox"), (["--browser", self.root/"missing"], "browser_missing"),
                           (["--browser-no-sandbox"], "operation_failed")):
            process = self.start("--headless", "--mcp-http", "--announce", *args)
            out, err = process.communicate(timeout=10)
            self.assertEqual((process.returncode, out), (1, ""))
            self.assertEqual(err.splitlines()[-1].split(": ")[0], code)
            self.assertFalse(self.config.exists() and list(self.config.iterdir()))
        self.assertIn("--no-sandbox", self.pages()[-1]["argv"])

    def test_wrong_options_name_no_secret(self):
        for args, env in ((["--mcp", "--no-browser"], {}), (["--mcp", "--announce"], {}), (["--desk-file", "x"], {}),
                          (["--agent-allow", "everything"], {}),
                          (["--no-browser"], dict(SOUL2D_STREAM_SERVER="http://host", SOUL2D_STREAM_KEY="live-key")),
                          (["--no-browser"], dict(SOUL2D_STUDIO_ICE='{"password":"live-key"'))):
            with self.subTest(args=args):
                process = self.start(*args, **env)
                out, err = process.communicate(timeout=10)
                self.assertEqual((process.returncode, out), (2, ""))
                self.assertNotIn("live-key", err)


    def test_help_names_the_core(self):
        out = self.start("--help").communicate(timeout=10)[0]
        self.assertIn("soul2d-core --studio gives it by itself", " ".join(out.split()))


class TestOptions(unittest.TestCase):
    def test_grants_start_from_record(self):
        for text, expected in (("", {"record"}), ("devices, guest", {"record", "devices", "guest"}), ("none", set()),
                               ("none,devices", {"devices"}), ("broadcast,none", set())):
            self.assertEqual(host.allowed_grants(text), expected)
        for text in ("all", "record;devices", "Devices"):
            with self.assertRaises(ValueError):
                host.allowed_grants(text)

    def test_secrets_leave_the_environment(self):
        ice = dict(url="turn:host", user="u", password="p", relay=True)
        env = dict(SOUL2D_STREAM_SERVER="rtmp://host/app", SOUL2D_STREAM_KEY="key", SOUL2D_STUDIO_ICE=json.dumps(ice),
                   KEPT="1")
        with patch.dict(os.environ, env, clear=True):
            self.assertEqual(host.stream_secrets(), ("rtmp://host/app", "key", ice))
            self.assertEqual(dict(os.environ), dict(KEPT="1"))
            self.assertEqual(host.stream_secrets(), ("", "", None))
            for bad in ("[]", "{", '{"url":1}', '{"server":"x"}'):
                os.environ["SOUL2D_STUDIO_ICE"] = bad
                with self.assertRaises(ValueError):
                    host.stream_secrets()

    @unittest.skipUnless(sys.platform == "linux", "The rule of Linux")
    def test_config_dir_follows_the_core(self):
        with tempfile.TemporaryDirectory() as home:
            with patch.dict(os.environ, dict(HOME=home), clear=True):
                self.assertEqual(host.config_dir(), Path(home)/".config/soul2d")
                os.environ["XDG_CONFIG_HOME"] = home
                self.assertEqual(host.config_dir(), Path(home)/"soul2d")
                (Path(home)/".soul2d").mkdir()
                self.assertEqual(host.config_dir(), Path(home)/".soul2d")
                os.environ["INOCHI_CONFIG_PATH"] = "/elsewhere"
                self.assertEqual(host.config_dir(), Path("/elsewhere"))


if __name__ == "__main__":
    unittest.main()
