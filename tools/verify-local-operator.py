#!/usr/bin/env python3
"""Exercise the local ACP transport without a model, a display or a network service."""
import contextlib
import io
import json
import runpy
import unittest
from pathlib import Path
from unittest.mock import patch

bridge = runpy.run_path(str(Path(__file__).with_name("acp-local-operator.py")))


def server(url="http://127.0.0.1:18088/mcp"):
    return {"type": "http", "url": url, "headers": [{"name": "Authorization", "value": "Bearer private-test"}]}


class LocalTurn(unittest.TestCase):
    def test_only_one_authenticated_loopback_offer(self):
        offer = bridge["offer"]
        self.assertEqual(offer({"mcpServers": [server()]})[:2], ("127.0.0.1", 18088))
        for servers in ([], [server(), server()], [dict(server(), headers=[])],
                        [server("http://example.org:18088/mcp")], [server("http://127.0.0.1:18088/other")]):
            with self.assertRaises(ValueError):
                offer({"mcpServers": servers})

    def test_cancellation_and_completion_retire_authority(self):
        events, stdout = io.StringIO(), io.StringIO()
        session = bridge["Session"](events)
        rpc = {"method": "tools/call", "params": {"name": "history_summary", "arguments": {}}}
        prompt = {"sessionId": session.id, "prompt": [{"type": "text", "text": "check history"}]}
        method = session.operator.__func__
        with contextlib.redirect_stdout(stdout), patch.dict(method.__globals__, dispatch=self.dispatch):
            session.acp({"method": "session/new", "id": 1, "params": {"mcpServers": [server()]}})
            self.assertIn("error", session.operator(rpc))
            session.acp({"method": "session/prompt", "id": 2, "params": prompt})
            old = session.operator({})["turn"]
            self.assertIn("error", session.operator({"turn": old, "method": "fs/read_text_file"}))
            session.acp({"method": "session/cancel", "params": {"sessionId": session.id}})
            session.acp({"method": "session/prompt", "id": 3, "params": prompt})
            current = session.operator({})["turn"]
            self.assertNotEqual(current, old)
            self.assertIn("error", session.operator(dict(rpc, turn=old)))
            self.assertIn("error", session.operator({"turn": old, "done": "unexpected"}))
            self.assertIn("result", session.operator(dict(rpc, turn=current)))
            self.assertTrue(session.operator({"turn": current, "done": "completed"})["ok"])
            self.assertIn("error", session.operator(dict(rpc, turn=current)))
        self.assertNotIn("private-test", events.getvalue() + stdout.getvalue())
        updates = [json.loads(line) for line in events.getvalue().splitlines()]
        self.assertEqual([e["stopReason"] for e in updates if "stopReason" in e], ["cancelled", "end_turn"])
        self.assertEqual(sum(e.get("update", {}).get("status") == "completed" for e in updates), 1)

    def dispatch(self, endpoint, method, params, number):
        self.assertEqual(endpoint[2], "Bearer private-test")
        self.assertEqual((method, params["name"], number), ("tools/call", "history_summary", 1))
        return {"id": number, "result": {"isError": False}}


if __name__ == "__main__":
    unittest.main()
