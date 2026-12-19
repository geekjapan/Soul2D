import json
from pathlib import Path
import subprocess
import sys
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
from control import Remote


def call(tool, **arguments):
    return dict(jsonrpc="2.0", id=1, method="tools/call", params=dict(name=tool, arguments=arguments))


class RemoteTest(unittest.TestCase):
    def setUp(self):
        self.remote = Remote(2)
        self.actor = dict(source="demo", away=False, expression="neutral", expressions=["neutral", "smile"],
                          clips=["手を振る"], mixes=["greeting"], playing=[])
        self.state = dict(height=540, record=False, broadcast=True, actors=[self.actor, dict(self.actor, clips=[])])

    def status(self):
        result = self.remote.request(call("studio_status"))["result"]
        self.assertEqual(json.loads(result["content"][0]["text"]), result["structuredContent"])
        return result["structuredContent"]

    @patch("control.time.monotonic")
    def test_commands_expire_with_the_desk_even_if_queued_late(self, clock):
        clock.return_value = 0
        command = call("studio_play", actor=1, action="heart")
        self.assertEqual(self.status(), dict(connected=False, ageMs=None, actors=[]))
        self.assertTrue(self.remote.request(command)["result"]["isError"])
        self.remote.exchange(self.state)
        clock.return_value = 1.5
        self.assertEqual(self.status(), dict(self.state, connected=True, ageMs=1500))
        self.assertFalse(self.remote.request(command)["result"]["isError"])
        clock.return_value = 2.25
        self.assertEqual(self.remote.exchange(self.state), [])
        clock.return_value = 5
        self.assertEqual(self.status(), dict(connected=False, ageMs=2750, actors=[]))
        self.assertTrue(self.remote.request(command)["result"]["isError"])

    def test_only_current_actions_arrive_once_in_order(self):
        self.remote.exchange(self.state)
        commands = [dict(actor=2, action="expression", name="smile"), dict(actor=1, action="clip", name="手を振る"),
                    dict(actor=2, action="mix", name="greeting")]
        commands.extend(dict(actor=1, action=key) for key in ("stop", "away", "return", "heart", "confetti", "cue1", "cue16"))
        for key in ("cue0", "cue17", "cue-1"):
            self.assertTrue(self.remote.request(call("studio_play",actor=1,action=key))["result"]["isError"])
        for args in commands:
            result = self.remote.request(call("studio_play", **args))["result"]
            self.assertEqual(result["structuredContent"], {"queued": True})
        self.assertEqual(self.remote.exchange(self.state), commands)
        self.assertEqual(self.remote.exchange(self.state), [])
        self.remote.request(call("studio_play", **commands[1]))
        self.actor["clips"] = []
        self.assertEqual(self.status()["actors"][0]["clips"], ["手を振る"])
        self.assertEqual(self.remote.exchange(self.state), [])

    def test_invalid_status_and_commands_do_not_change_the_desk(self):
        self.remote.exchange(self.state)
        for bad in (dict(self.state, key="secret"), dict(self.state, actors=[]), dict(self.state, record=1),
                    dict(self.state, height=540.0), dict(self.state, broadcast="secret")):
            with self.assertRaises(ValueError):
                self.remote.exchange(bad)
        for field in (dict(mic="secret"), dict(away=0), dict(source="camera"), dict(expression="/secret"),
                      dict(clips=["C:\\secret"]), dict(mixes=["x"*97]), dict(playing=["x"]*65)):
            with self.assertRaises(ValueError):
                self.remote.exchange(dict(self.state, actors=[dict(self.actor, **field), self.actor]))
        for args in (dict(actor=True), dict(actor=3), dict(action="record"), dict(action=[]), dict(name="secret"),
                     dict(actor=2, action="clip", name="手を振る"), dict(action="expression"),
                     dict(action="mix", name="secret"), dict(key="secret")):
            request = call("studio_play", **{"actor": 1, "action": "heart", **args})
            reply = self.remote.request(request)
            self.assertTrue(reply["result"]["isError"])
            self.assertNotIn("secret", json.dumps(reply))
        self.assertNotIn("secret", json.dumps(self.status()))
        self.assertEqual(self.remote.exchange(self.state), [])

    def test_one_actor_and_only_the_two_advertised_tools(self):
        remote = Remote(1)
        remote.exchange(dict(self.state, actors=[self.actor]))
        for req in (call("studio_status", key="secret"), call("studio_play", actor=2, action="heart")):
            self.assertTrue(remote.request(req)["result"]["isError"])
        command = call("studio_play", actor=1, action="heart")
        for req, code in [(call("open", path="secret"), -32602), (dict(command, method="quit"), -32601),
                          (dict(command, id=True), -32600), (dict(command, params=[]), -32602)]:
            reply = remote.request(req)
            self.assertEqual(reply["error"]["code"], code)
            self.assertNotIn("secret", json.dumps(reply))
        self.assertEqual(remote.exchange(dict(self.state, actors=[self.actor])), [])

    def test_notifications_cannot_play_and_the_queue_refuses_overflow(self):
        self.remote.exchange(self.state)
        command = call("studio_play", actor=2, action="heart")
        notification = command.copy()
        del notification["id"]
        self.assertIsNone(self.remote.request(notification))
        self.assertEqual(self.remote.exchange(self.state), [])
        for _ in range(16):
            self.assertFalse(self.remote.request(command)["result"]["isError"])
        self.assertTrue(self.remote.request(command)["result"]["isError"])
        self.assertEqual(len(self.remote.exchange(self.state)), 16)

    def test_embedded_stdio_reassembles_lines_recovers_and_shuts_down_on_eof(self):
        script = """
import sys, threading, types
module = types.ModuleType("control")
with open(sys.argv[1], "rb") as source:
    exec(compile(source.read(), "control.py", "exec"), module.__dict__)
closed = threading.Event()
reader = threading.Thread(target=module.Remote(1).serve, args=(closed.set, sys.argv[2].encode()), daemon=True)
reader.start()
assert closed.wait(5)
reader.join()
"""
        prefix = '{"jsonrpc":"2.0","id":1,"method":"initialize"}\n{"json'
        data = (b'rpc":"2.0","method":"notifications/initialized"}\n'
                b'{"jsonrpc":"2.0","id":2,"method":"tools/list"}\n'
                b'bad json\n' + b" " * 100000 + b'{"jsonrpc":"2.0","id":3,"method":"ping"}\n'
                b'{"jsonrpc":"2.0","id":"ok","method":"ping"}\n' + json.dumps(call("studio_status")).encode() + b"\n")
        proc = subprocess.run([sys.executable, "-I", "-c", script, str(Path(__file__).with_name("control.py")), prefix],
                              input=data, capture_output=True, check=True, timeout=10)
        init, listing, bad, large, ping, status = map(json.loads, proc.stdout.splitlines())
        self.assertEqual(init["result"]["capabilities"], {"tools": {}})
        self.assertEqual([t["name"] for t in listing["result"]["tools"]], ["studio_status", "studio_play"])
        for error in (bad, large):
            self.assertEqual(error["error"]["code"], -32700)
        self.assertEqual(ping, dict(jsonrpc="2.0", id="ok", result={}))
        self.assertFalse(status["result"]["structuredContent"]["connected"])


if __name__ == "__main__":
    unittest.main()
