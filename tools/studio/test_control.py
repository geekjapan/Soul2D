"""control.py keeps the rules of tools.json and the protocol of fixtures/control.json, with a fake desk and clock."""
import base64
from copy import deepcopy
import json
from pathlib import Path
import subprocess
import sys
import threading
import unittest
from unittest.mock import patch

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import control
from control import Hooks, NotOwner, Refused, Remote, check, keeps

DOC = json.loads((HERE/"tools.json").read_text(encoding="utf-8"))
FIXTURES = json.loads((HERE/"fixtures/control.json").read_text(encoding="utf-8"))
SPECS = {tool["name"]: tool for tool in DOC["tools"]}
POSE = dict(actor=1, look=dict(x=0, y=0))
HEART = dict(actor=1, action="heart")


class Desk:
    """A page at /control. step() is one turn of its loop; answer(command) gives its results for a command."""
    def __init__(self, remote, ident="a"*32, actors=2, kind="headless"):
        self.remote, self.ident, self.after, self.taken, self.agent = remote, ident, 0, [], None
        self.answer = lambda command: [dict(state="applied", frame=7)]
        status = deepcopy(FIXTURES["control"]["request"]["status"])
        status["desk"]["kind"] = kind
        actor = dict(status["actors"][0], agent={}, speaking=None)
        self.status = dict(status, actors=[dict(deepcopy(actor), actor=n+1) for n in range(actors)])

    def poll(self, *results, **more):
        """One /control. Returns the commands in its reply."""
        body = dict(desk=self.ident, after=self.after, status=deepcopy(self.status), results=list(results), **more)
        reply = self.remote.exchange(json.loads(json.dumps(body)))
        self.agent = reply["agent"]
        self.after = max([self.after, *(command["seq"] for command in reply["commands"])])
        self.taken += reply["commands"]
        return reply["commands"]

    def report(self, seq, state, **more):
        return self.poll(dict(seq=seq, state=state, **more))

    def step(self):
        for command in self.poll():
            for result in self.answer(command):
                self.report(command["seq"], **result)


class RemoteTest(unittest.TestCase):
    def setUp(self):
        self.now = 1000.0
        clock = patch("control.time.monotonic", lambda: self.now)
        clock.start()
        self.addCleanup(clock.stop)
        self.make()

    def make(self, actors=2, desk=True, **options):
        self.remote = Remote(actors, DOC, **options)
        self.remote.changed.wait = self.sleep
        self.desk = Desk(self.remote, actors=actors)
        self.turn = self.desk.step if desk else lambda: None
        if desk:
            self.desk.poll()

    def sleep(self, seconds):
        """Every wait of control.py: time passes and the desk has its turn."""
        self.now += seconds
        self.turn()

    def act(self, tool, /, **args):
        return self.remote.call(tool, args)[0]

    def refused(self, code, tool, /, **args):
        with self.assertRaises(Refused) as caught:
            self.remote.call(tool, args)
        self.assertEqual(caught.exception.code, code)
        self.assertIn(code, DOC["codes"])
        return caught.exception

    def quiet(self):
        """The desk polls and answers nothing."""
        self.turn = self.desk.poll

    def record(self, ident):
        return self.act("studio_wait", ids=[ident], timeoutMs=0)["commands"][0]

    def events(self, *kinds):
        found = self.act("studio_wait", after=0, timeoutMs=0)["events"]
        return [(event["kind"], event["code"]) for event in found if not kinds or event["kind"] in kinds]


class ArgumentsTest(RemoteTest):
    def test_the_example_calls_pass_and_fail_as_they_say(self):
        for name, calls in FIXTURES["calls"].items():
            for args in calls["good"]:
                with self.subTest(name, args=args):
                    check(SPECS[name]["inputSchema"], args, name)
                    self.assertTrue(all(keeps(rule, args) for rule in SPECS[name].get("rules", ())))
            for case in calls["bad"]:
                with self.subTest(name, bad=case["args"]):
                    if case["by"] == "schema":
                        with self.assertRaises(Refused):
                            check(SPECS[name]["inputSchema"], case["args"], name)
                    else:
                        check(SPECS[name]["inputSchema"], case["args"], name)
                        self.assertFalse(all(keeps(rule, case["args"]) for rule in SPECS[name]["rules"]))

    def test_errors_are_those_of_the_transport_examples(self):
        examples = [reply["body"]["error"] for reply in FIXTURES["transport"]["api"] if not reply["body"]["ok"]]
        unknown, too_high, grant = [error for error in examples if "command" not in error["details"]]
        for error, tool, args in ((unknown, "studio_pose", dict(actor=1, hold=1)),
                                  (too_high, "studio_pose", dict(actor=1, values=dict(yaw=1.2))),
                                  (grant, "studio_broadcast", dict(operation="start"))):
            self.assertEqual(self.refused(error["code"], tool, **args).error(), error)

    def test_a_refusal_names_the_place_and_the_rule_but_not_the_value(self):
        long = "secret"*20
        for tool, args, path, text in (
                ("studio_pose", dict(actor=1, look=dict(x=0)), "look.y", "look.y is required."),
                ("studio_pose", dict(actor=1, look=dict(x=0, y=0, hed=1)), "look", "(did you mean look.head?)"),
                ("studio_play", dict(actor=1, action=long), "action", "action must be one of expression, clip"),
                ("studio_say", dict(actor=1, cues=[dict(t=0), dict(t="x")]), "cues[1].t", "must be a whole number."),
                ("studio_motion", dict(actor=1), "", "Give exactly one of gesture and keys.")):
            error = self.refused("invalid_argument", tool, **args)
            self.assertEqual(error.details["path"], path)
            self.assertIn(text, error.message)
        error = self.refused("invalid_argument", "studio_stop", **{long: 1})
        self.assertIn(long[:48], error.message)
        self.assertNotIn(long[:49], json.dumps(error.error()))
        self.assertEqual(self.refused("invalid_argument", "studio_set", audio=[]).message, "audio must be an object.")
        with self.assertRaises(Refused):
            self.remote.call("studio_status", [])

    def test_numbers_must_be_finite_where_the_schema_has_no_range(self):
        def save(value):
            return dict(actor=1, kind="expression", operation="save", name="Blush", item=dict(values={"1:0": value}))
        self.act("studio_library", **save(1e300))
        for value in (float("nan"), float("inf"), 10**400, True, "1"):
            self.refused("invalid_argument", "studio_library", **save(value))

    def test_unknown_tools_and_performers(self):
        self.refused("unknown_tool", "studio_start")
        self.refused("unknown_tool", "x"*99)
        with self.assertRaises(Refused):
            self.remote.call(["studio_status"], {})
        self.act("studio_pose", **dict(POSE, actor=2))
        self.make(actors=1)
        self.refused("unknown_actor", "studio_pose", **dict(POSE, actor=2))
        self.refused("unknown_actor", "studio_status", actor=2)


class AuthorityTest(RemoteTest):
    def test_the_authority_examples(self):
        for case in FIXTURES["authority"]:
            with self.subTest(case["tool"], args=case["args"], state=case["state"]):
                state = {**FIXTURES["authorityDefaults"], **case["state"]}
                self.make(grants=state["grants"])
                self.desk.status["audio"] = state["audio"]
                for actor, by in zip(self.desk.status["actors"], state["awayBy"]):
                    actor["awayBy"] = by
                self.desk.poll()
                self.remote.agent(paused=state["paused"])
                self.desk.answer = lambda command: [dict(state="ended")]
                wait = {} if case["tool"] in ("studio_status", "studio_picture") else dict(timeoutMs=0)
                if case["tool"] == "studio_picture":
                    self.assertEqual(self.refused("timeout", "studio_picture", timeoutMs=0).details, {})
                elif case["expect"]:
                    self.refused(case["expect"], case["tool"], **case["args"])
                else:
                    self.act(case["tool"], **case["args"], **wait)

    def test_a_grant_refusal_leaves_no_command_and_the_same_id_works_later(self):
        start = dict(operation="start", id="live-1")
        error = self.refused("grant_required", "studio_broadcast", **start)
        self.assertEqual(error.details, dict(grant="broadcast"))
        self.refused("not_found", "studio_wait", ids=["live-1"])
        self.desk.poll()
        self.assertEqual(self.desk.agent["wanted"], ["broadcast"])
        self.assertEqual(self.desk.agent["log"], [dict(id="live-1", tool="studio_broadcast", actor=None,
                                                      state="refused", code="grant_required")])
        self.assertEqual(self.remote.agent(grants=["broadcast"])["wanted"], [])
        self.assertEqual(self.act("studio_broadcast", **start)["state"], "applied")

    def test_a_studio_without_a_window_says_how_to_open_its_desk(self):
        self.remote.opener = "njc open studio --port 40123"
        error = self.refused("grant_required", "studio_broadcast", operation="start")
        self.assertIn("njc open studio --port 40123", error.message)

    def test_pause_refuses_what_the_desk_has_not_taken_and_events_tell(self):
        self.quiet()
        self.act("studio_pose", id="p", wait="none", **POSE)
        self.act("studio_stop", id="s", wait="none")
        self.assertEqual(self.remote.agent(paused=True)["state"], "paused")
        self.assertEqual([command["id"] for command in self.desk.poll()], ["s"])
        self.assertEqual(self.record("p")["code"], "paused_by_operator")
        self.refused("paused_by_operator", "studio_pose", id="p", **POSE)
        self.refused("paused_by_operator", "studio_pose", **POSE)
        self.remote.agent(paused=True)
        self.remote.agent(paused=False, grants=["devices", "record"])
        self.assertEqual([code for _, code in self.events("operator")], ["paused", "resumed", "grants"])
        self.assertEqual(self.act("studio_status")["agent"]["grants"], ["record", "devices"])

    def test_a_revoked_grant_reaches_a_command_in_the_queue(self):
        self.remote.agent(grants=["broadcast"])
        self.quiet()
        self.act("studio_broadcast", operation="start", id="live", wait="none")
        self.remote.agent(grants=[])
        self.assertEqual(self.desk.poll(), [])
        self.assertEqual(self.record("live")["code"], "grant_required")

    def test_a_command_the_page_got_is_not_refused_before_the_page_reports(self):
        self.quiet()
        for took in (True, False):
            self.remote.agent(grants=["broadcast"])
            self.act("studio_broadcast", operation="start", id=str(took), wait="none")
            seq = self.desk.poll()[0]["seq"]
            self.remote.agent(grants=[])
            self.assertEqual(self.remote._find(str(took)).state, "queued")
            if took:
                self.desk.report(seq, "applied")
            else:
                self.desk.after = seq - 1  # The reply was lost.
                self.assertEqual(self.desk.poll(), [])
        self.assertEqual([self.record("True")["state"], self.record("False")["code"]], ["applied", "grant_required"])

    def test_bad_agent_settings_change_nothing(self):
        for bad in (dict(paused=1), dict(grants="record"), dict(grants=["all"]), dict(grants=[[]])):
            with self.assertRaises(ValueError):
                self.remote.agent(**bad)
        self.assertEqual(self.remote.agent()["grants"], ["record"])

    def test_badge(self):
        states = [self.remote.agent()["state"]]
        self.act("studio_status")
        states.append(self.remote.agent()["state"])
        self.act("studio_pose", **POSE)
        states.append(self.remote.agent()["state"])
        self.now += 3
        self.desk.poll()
        states.append(self.remote.agent()["state"])
        self.desk.status["actors"][1]["speaking"] = dict(id="x", remainingMs=9)
        self.desk.poll()
        states.append(self.remote.agent()["state"])
        self.now += 601
        states.append(self.remote.agent()["state"])
        self.assertEqual(states, ["off", "connected", "acting", "connected", "acting", "off"])


class LedgerTest(RemoteTest):
    def test_every_example_record_comes_out_as_written(self):
        for tool, cases in FIXTURES["applied"].items():
            for case in cases:
                record, args = case["record"], case["args"]
                with self.subTest(tool, args=args):
                    data = record["data"]
                    offline = any(note["code"] == "ended_by_host" for note in record["notes"])

                    class Host(Hooks):
                        def run(self, tool, args, online):
                            hosted = offline or args.get("operation", "").startswith("export")
                            return (lambda: data) if hosted else None

                        def finish(self, command, kind, header, body):
                            return data
                    self.make(desk=not offline, hooks=Host(), grants=control.GRANTS)
                    if "after" in args.get("start", {}):
                        self.act("studio_pose", id=args["start"]["after"], **POSE)
                    self.remote.seq = record["seq"] - 1

                    def answer(command):
                        self.assertEqual(command["args"].keys() & {"id", "wait", "timeoutMs"}, set())
                        self.assertEqual((command["id"], command["seq"]), (record["id"], record["seq"]))
                        if tool == "studio_profile" and args["operation"] == "save":
                            header = dict(desk=self.desk.ident, seq=command["seq"], kind="profile",
                                          frame=record["frame"])
                            self.assertEqual(self.remote.accept(header, b"{}"), dict(accepted=True))
                            return []
                        return [{key: record[key] for key in ("state", "frame", "data", "notes")}]
                    self.desk.answer = answer
                    if offline or record["frame"] is None:
                        self.desk.answer = lambda command: self.fail("The host runs this one.")
                        self.turn = lambda: self.finish_jobs() or offline or self.desk.poll()
                    self.assertEqual(self.act(tool, **args), record)

    def finish_jobs(self):
        for thread in threading.enumerate():
            if thread is not threading.main_thread() and "_run" in thread.name:
                self.remote.changed.release()
                thread.join(5)
                self.remote.changed.acquire()

    def test_a_command_lives_from_queued_to_ended_and_reports_merge(self):
        self.quiet()
        first = self.act("studio_say", actor=1, cues=[dict(t=0)], wait="none")
        self.assertEqual(first, dict(id="c1", seq=1, tool="studio_say", actor=1, state="queued", frame=None, data={},
                                     notes=[]))
        self.assertEqual(self.desk.poll(), [dict(seq=1, id="c1", tool="studio_say",
                                                 args=dict(actor=1, cues=[dict(t=0)]))])
        self.desk.report(1, "applied", frame=9, data=dict(a=1, b=1), notes=[dict(code="x", text="y")])
        self.desk.report(1, "applied", frame=9, data=dict(a=1, b=1), notes=[dict(code="x", text="y")])
        self.desk.report(1, "settled", frame=12, data=dict(b=2))
        self.desk.report(1, "applied")
        self.desk.report(1, "ended")
        self.desk.report(1, "failed", code="busy", message="late")
        self.desk.report(99, "ended")
        self.assertEqual(self.record("c1"), dict(first, state="ended", frame=9, data=dict(a=1, b=2),
                                                 notes=[dict(code="x", text="y")]))
        self.assertEqual(self.events("command"), [("command", "applied"), ("command", "settled"), ("command", "ended")])

    def test_only_changes_after_the_reply_are_events(self):
        self.act("studio_pose", **POSE)
        self.assertEqual(self.events("command"), [])
        self.desk.report(1, "replaced")
        event = self.act("studio_wait", after=0)["events"][-1]
        self.assertEqual({**event, "cursor": 0, "ms": 0}, dict(cursor=0, ms=0, kind="command", actor=1, id="c1",
                                                             code="replaced", text="studio_pose"))

    def test_a_replaced_command_names_what_replaced_it_and_whose_that_was(self):
        self.remote.call("studio_pose", POSE)
        self.remote.call("studio_motion", dict(actor=1, gesture="nod", id="mine"), "claude-code")
        self.remote.call("studio_play", HEART)
        self.desk.report(1, "replaced", data=dict(replacedBy="mine"))
        self.desk.report(3, "replaced", data=dict(replacedBy=None))
        self.assertEqual(self.record("c1")["data"]["replacedBy"],
                         dict(id="mine", tool="studio_motion", client="claude-code"))
        self.assertEqual(self.record("c3")["data"]["replacedBy"], dict(id=None, tool=None, client="operator"))

    def test_wait_and_timeout_decide_when_a_call_returns(self):
        steps = iter(("applied", "settled", "ended"))
        self.desk.answer = lambda command: []
        self.turn = lambda: (self.desk.step(), self.now % 1 or self.desk.report(1, next(steps, "ended")))
        begun = self.now
        self.assertEqual(self.act("studio_pose", id="a", wait="settled", **POSE)["state"], "settled")
        self.assertEqual(self.now - begun, 2)
        self.assertEqual(self.act("studio_pose", id="a", wait="ended", **POSE)["state"], "ended")
        self.quiet()
        for wait, seconds in ((dict(), 1), (dict(wait="settled"), 25), (dict(wait="ended", timeoutMs=500), .5)):
            begun = self.now
            self.assertEqual(self.act("studio_pose", **POSE, **wait)["state"], "queued")
            self.assertEqual(self.now - begun, seconds)
        self.assertEqual(self.act("studio_quit")["state"], "queued")
        self.assertEqual(self.now - begun, 25.5)

    def test_a_failure_carries_its_record(self):
        self.desk.answer = lambda command: [dict(state="refused", code="too_many_clips", message="Four play.")]
        error = self.refused("too_many_clips", "studio_play", id="m", actor=1, action="mix", name="Wave")
        record = dict(id="m", seq=1, tool="studio_play", actor=1, state="refused", code="too_many_clips",
                      message="Four play.", frame=None, data={}, notes=[])
        self.assertEqual((error.record, error.details), (record, dict(command=record)))
        self.desk.answer = lambda command: [dict(state="failed", code="invented")]
        self.refused("internal_error", "studio_play", **HEART)

    def test_a_repeated_id_acts_once_and_other_arguments_conflict(self):
        first = self.act("studio_pose", id="look", **POSE)
        self.assertEqual(self.act("studio_pose", id="look", timeoutMs=3, wait="none", **POSE), first)
        self.remote.agent(paused=True)
        self.assertEqual(self.act("studio_pose", id="look", **POSE), first)
        self.remote.agent(paused=False)
        self.refused("id_conflict", "studio_pose", id="look", holdMs=99, **POSE)
        self.act("studio_record", id="halt", operation="stop")
        self.refused("id_conflict", "studio_broadcast", id="halt", operation="stop")
        self.assertEqual(len(self.desk.taken), 2)
        self.desk.answer = lambda command: [dict(state="refused", code="not_ready", message="No.")]
        for _ in range(2):
            self.refused("not_ready", "studio_set", id="again", actor=1, source="device")
        self.assertEqual(len(self.desk.taken), 3)

    def test_default_ids_avoid_those_of_the_caller(self):
        self.act("studio_pose", id="c2", **POSE)
        self.assertEqual(self.act("studio_pose", **POSE)["id"], "c2_")

    def test_a_call_that_comes_in_while_files_are_read_is_seen(self):
        def meanwhile(what):
            def prepare(tool, args):
                self.remote.hooks = Hooks()
                what()
                return args, "b"
            self.remote.hooks = Hooks()
            self.remote.hooks.prepare = prepare
        meanwhile(lambda: self.act("studio_pose", id="same", **POSE))
        self.act("studio_pose", id="same", **POSE)
        self.assertEqual(len(self.desk.taken), 1)
        meanwhile(lambda: self.remote.agent(paused=True))
        self.refused("paused_by_operator", "studio_pose", **POSE)

    def test_the_ledger_forgets_finished_commands_first(self):
        self.act("studio_play", id="loop", actor=1, action="mix", name="Wave")
        self.desk.answer = lambda command: [dict(state="ended")]
        for i in range(300):
            self.act("studio_pose", id=f"p{i}", **POSE)
        self.assertEqual((len(self.remote.commands), len(self.remote.ids)), (256, 256))
        self.assertEqual(self.record("loop")["state"], "applied")
        self.refused("not_found", "studio_wait", ids=["p44"])
        self.record("p45")

    def test_limits(self):
        self.quiet()
        for _ in range(64):
            self.act("studio_pose", wait="none", **POSE)
        self.refused("busy", "studio_pose", wait="none", **POSE)
        self.desk.poll()
        self.desk.poll()
        for _ in range(56):
            self.act("studio_pose", wait="none", **POSE)
        self.refused("rate_limited", "studio_pose", wait="none", **POSE)
        self.now += 1
        self.act("studio_pose", wait="none", **POSE)

    def test_a_stop_gets_through_a_flood(self):
        self.turn = lambda: None
        for _ in range(64):
            self.act("studio_pose", wait="none", **POSE)
        self.assertEqual(self.act("studio_stop", wait="none")["state"], "queued")
        self.desk.poll()
        self.desk.poll()
        for _ in range(55):
            self.act("studio_pose", wait="none", **POSE)
        self.refused("rate_limited", "studio_pose", wait="none", **POSE)
        self.desk.answer = lambda command: [dict(state="ended")]
        self.quiet()
        self.act("studio_stop", wait="none")
        self.assertEqual(self.desk.poll()[-1]["tool"], "studio_stop")

    def test_start_after(self):
        for state, extra, outcome in (("refused", dict(code="not_ready"), "dependency_failed"),
                                      ("failed", dict(code="timeout"), "dependency_failed"),
                                      ("cancelled", {}, "cancelled"), ("replaced", {}, "queued"),
                                      ("ended", {}, "queued")):
            with self.subTest(state):
                self.make()
                self.quiet()
                self.act("studio_pose", id="a", wait="none", **POSE)
                self.desk.poll()
                self.desk.report(1, state, **extra)
                call = dict(POSE, id="b", start=dict(after="a"), wait="none")
                if outcome == "dependency_failed":
                    self.assertEqual(self.refused(outcome, "studio_pose", **call).record["state"], "refused")
                else:
                    self.assertEqual(self.act("studio_pose", **call)["state"], outcome)
                self.assertEqual([c["id"] for c in self.desk.poll()], ["b"] if outcome == "queued" else [])
        self.refused("not_found", "studio_pose", start=dict(after="unknown"), **POSE)
        self.refused("not_found", "studio_pose", id="self", start=dict(after="self"), **POSE)

    def test_a_queued_follower_ends_with_the_command_that_never_ran(self):
        self.quiet()
        self.act("studio_pose", id="a", wait="none", **POSE)
        self.now += 1
        self.act("studio_pose", id="b", wait="none", start=dict(after="a"), **POSE)
        self.act("studio_pose", id="c", wait="none", start=dict(after="b"), **POSE)
        self.now += 1.5
        self.assertEqual([self.record(name)["state"] for name in "abc"], ["expired", "refused", "refused"])


class DeskTest(RemoteTest):
    def test_commands_come_again_until_the_page_took_them(self):
        self.quiet()
        for name in "ab":
            self.act("studio_pose", id=name, wait="none", **POSE)
        self.assertEqual(self.remote.latest(), 2)
        self.assertEqual([c["id"] for c in self.desk.poll()], ["a", "b"])
        self.desk.after = 1  # The reply that held b was lost.
        self.assertEqual([c["id"] for c in self.desk.poll()], ["b"])
        self.assertEqual(self.desk.poll(), [])
        self.assertEqual(self.remote.latest(), 0)

    def test_a_command_nobody_takes_expires_and_never_runs(self):
        self.turn = lambda: None
        self.act("studio_pose", id="a", wait="none", **POSE)
        self.now += 1.5
        # The page polls but its replies are lost.
        self.desk.poll()
        self.desk.after = 0
        self.now += .75
        self.assertEqual(self.desk.poll(), [])
        self.assertEqual(self.record("a"), dict(FIXTURES["records"]["expired"], id="a", seq=1))
        self.refused("timeout", "studio_pose", id="a", **POSE)

    def test_a_command_the_page_got_late_is_not_called_expired(self):
        self.turn = lambda: None
        for name, silence, state, code in (("slow", .5, "applied", None), ("gone", 2.5, "failed", "desk_offline")):
            self.act("studio_pose", id=name, wait="none", **POSE)
            self.now += 1.9
            seq = self.desk.poll()[0]["seq"]
            self.now += silence
            self.assertEqual(self.record(name)["state"], "queued" if code is None else "failed")
            self.desk.report(seq, "applied")
            record = self.record(name)
            self.assertEqual((record["state"], record.get("code")), (state, code))
            self.assertNotIn("not executed", record.get("message", ""))

    def test_the_next_page_gets_what_the_old_one_did_not_confirm(self):
        self.turn = lambda: None
        self.act("studio_pose", id="old", wait="none", **POSE)
        self.now += 1.5
        self.act("studio_pose", id="new", wait="none", **POSE)
        self.desk.poll()
        self.now += 1
        self.assertEqual([c["id"] for c in Desk(self.remote, "b"*32).poll(claim=True)], ["new"])
        self.assertEqual(self.record("old")["code"], "desk_offline")

    def test_no_desk(self):
        self.make(desk=False)
        for tool, args in (("studio_pose", POSE), ("studio_stop", {}), ("studio_set", dict(audio=dict(muted=True))),
                           ("studio_picture", {}), ("studio_record", dict(operation="start"))):
            self.assertEqual(self.refused("desk_offline", tool, **args).details, {})
        self.remote.agent(paused=True)
        self.refused("desk_offline", "studio_set", audio=dict(muted=True))
        self.assertEqual(self.remote.seq, 0)

    def test_a_lost_desk_fails_what_it_took_and_keeps_the_rest_for_the_next(self):
        self.act("studio_pose", id="taken", **POSE)
        self.turn = lambda: None
        self.now += 1.75
        self.act("studio_pose", id="fresh", wait="none", **POSE)
        self.now += .5
        self.assertEqual(self.record("taken")["code"], "desk_offline")
        self.assertEqual(self.act("studio_status")["connected"], False)
        self.assertEqual(self.events("desk"), [("desk", "connected"), ("desk", "lost")])
        self.now += 1
        other = Desk(self.remote, "b"*32)
        self.assertEqual([c["id"] for c in other.poll()], ["fresh"])
        self.assertEqual(self.events("desk")[-1], ("desk", "connected"))
        self.act("studio_pose", id="late", wait="none", **POSE)
        self.now += 4
        self.assertEqual(self.record("late")["code"], "desk_offline")

    def test_the_page_after_a_dead_browser_performs_at_once(self):
        self.act("studio_pose", id="taken", **POSE)
        self.remote.browser_ended()
        self.assertEqual(self.record("taken")["code"], "desk_offline")
        self.refused("desk_offline", "studio_pose", **POSE)
        self.assertEqual(self.events("desk"), [("desk", "connected"), ("desk", "lost")])
        other = Desk(self.remote, "b"*32, kind="window")
        other.poll()
        # A person performs by now. The end of the browser is not theirs.
        self.remote.browser_ended()
        self.assertTrue(self.remote.owns("b"*32))
        self.assertTrue(self.act("studio_status")["connected"])

    def test_a_page_that_comes_back_goes_on_with_its_sections(self):
        self.desk.poll(sections=dict(library=dict(actors=[])))
        self.now += 2.5
        self.assertIsNone(self.act("studio_status", include=["library"])["library"])
        self.desk.poll()
        self.assertEqual(self.act("studio_status", include=["library"])["library"], dict(actors=[]))
        self.assertEqual(self.events("desk"), [("desk", "connected"), ("desk", "lost"), ("desk", "connected")])

    def test_one_page_performs(self):
        other = Desk(self.remote, "b"*32, kind="window")
        self.assertEqual([self.remote.owns(desk) for desk in ("a"*32, "b"*32, None)], [True, False, False])
        self.now += .5
        with self.assertRaises(NotOwner) as caught:
            other.poll()
        body = caught.exception.body
        self.assertEqual(body.keys(), FIXTURES["control"]["notOwner"]["body"].keys())
        self.assertEqual((body["code"], body["owner"]), ("not_owner", dict(kind="headless", ageMs=500)))
        self.assertEqual(body["status"], self.desk.status)
        self.act("studio_pose", id="taken", **POSE)
        self.quiet()
        self.desk.poll(sections=dict(library=dict(actors=[])))
        self.act("studio_pose", id="fresh", wait="none", **POSE)
        self.assertEqual([c["id"] for c in other.poll(claim=True)], ["fresh"])
        self.assertIsNone(self.act("studio_status", include=["library"])["library"])
        self.assertEqual(self.record("taken")["code"], "desk_offline")
        self.assertEqual(self.events("desk")[-1], ("desk", "replaced"))
        self.assertEqual(self.act("studio_wait", after=0)["events"][-1]["text"], "A person performs here now.")
        with self.assertRaises(NotOwner):
            self.desk.poll()
        self.assertTrue(self.remote.owns("b"*32))

    def test_a_silent_owner_loses_the_show_after_three_seconds_but_not_to_a_console(self):
        other, console = Desk(self.remote, "b"*32), dict(desk="c"*32, watch=True, kind="window")
        self.now += 3
        with self.assertRaises(NotOwner):
            other.poll()
        self.now += .1
        with self.assertRaises(NotOwner) as caught:
            self.remote.exchange(console)
        self.assertIsNone(caught.exception.body["owner"])
        other.poll()
        self.assertTrue(self.remote.owns("b"*32))

    def test_a_first_page_that_watches_does_not_start_the_show(self):
        self.make(desk=False)
        with self.assertRaises(NotOwner) as caught:
            self.remote.exchange(FIXTURES["control"]["watch"])
        self.assertEqual((caught.exception.body["owner"], caught.exception.body["status"]), (None, None))
        self.assertFalse(self.remote.owns(FIXTURES["control"]["watch"]["desk"]))

    def test_ages(self):
        self.make(desk=False)
        self.assertEqual(self.remote.ages(), dict(agent=None, person=None, desk=None))
        self.act("studio_status")
        self.now += 1
        self.desk.poll()
        self.now += 1
        with self.assertRaises(NotOwner):
            self.remote.exchange(dict(desk="c"*32, watch=True, kind="window"))
        self.now += 1
        self.assertEqual(self.remote.ages(), dict(agent=3, person=1, desk=2))

    def test_the_example_messages_of_the_protocol(self):
        example = FIXTURES["control"]
        self.make(actors=1, desk=False, secrets=["STREAM_KEY"])
        self.remote.arm("env", True)
        self.remote.exchange(dict(example["request"], after=0))
        self.assertEqual(self.remote.exchange(dict(example["request"], after=0)).keys(), example["reply"].keys())
        self.remote.seq = 40
        class Host(Hooks):
            def prepare(self, tool, args):
                return {key: value for key, value in args.items() if key != "wav"}, "b7f0c2d4e6a8091b2c3d4e5f60718293"
        self.remote.hooks = Host()
        self.act("studio_say", actor=1, wav="/home/ann/show/hello.wav", id="hello-1", wait="none")
        self.remote.hooks = Hooks()
        self.act("studio_pose", actor=1, look=dict(x=.6, y=.2), id="look-3", wait="none")
        reply = None
        def turn():
            nonlocal reply
            reply = reply or self.remote.exchange(example["request"])
        self.turn = turn
        self.refused("timeout", "studio_picture", timeoutMs=250)
        self.assertEqual(reply["commands"], example["reply"]["commands"])
        self.remote.seq = 45
        self.act("studio_play", id="c46", wait="none", **HEART)
        self.remote.exchange(example["report"])
        self.assertEqual(self.record("hello-1"), FIXTURES["records"]["settled"])
        self.assertEqual(self.record("look-3"), FIXTURES["records"]["applied"])
        self.assertEqual(self.record("c46"), FIXTURES["records"]["refused"])
        self.assertEqual(self.events("notice"), [("notice", "mix")])
        self.assertEqual(self.remote.agent()["log"][0], example["reply"]["agent"]["log"][0])

    def test_events_of_a_page_count_once(self):
        event = dict(n=0, kind="notice", actor=1, id=None, code="mix", text="Stopped.")
        for n in (0, 0, 1, 1):
            self.desk.poll(events=[dict(event, n=n)])
        self.assertEqual(len(self.events("notice")), 2)
        Desk(self.remote, "b"*32).poll(claim=True, events=[event])
        self.assertEqual(len(self.events("notice")), 3)

    def test_a_faulty_report_changes_nothing(self):
        good = dict(desk=self.desk.ident, after=0, status=self.desk.status)
        self.act("studio_pose", id="a", **POSE)
        event = dict(n=1, kind="notice", actor=1, id=None, code="", text="")
        for bad in (dict(good, desk="x"), dict(good, after=-1), dict(good, after=9), dict(good, after=None),
                    dict(good, status=None), dict(good, status=dict(self.desk.status, actors=[])),
                    dict(good, status=dict(self.desk.status, audio={})), dict(good, results=[dict(seq=1)]),
                    dict(good, results=[dict(seq=1, state="done")]), dict(good, events=[dict(event, kind="desk")]),
                    dict(good, events=[dict(n=1, kind="notice")]), []):
            with self.assertRaises(ValueError):
                self.remote.exchange(bad)
        self.assertEqual(self.record("a")["state"], "applied")


class HostTest(RemoteTest):
    """Commands that need the host: files, exports, pictures, quit."""
    def hook(self, **methods):
        self.remote.hooks = Hooks()
        for name, method in methods.items():
            setattr(self.remote.hooks, name, method)

    def jobs(self):
        LedgerTest.finish_jobs(self)

    def test_prepare_decides_what_the_desk_gets(self):
        self.hook(prepare=lambda tool, args: ({"actor": args["actor"]}, "token"))
        self.act("studio_say", id="s", actor=1, wav="/a.wav", wait="settled", timeoutMs=250)
        self.assertEqual(self.desk.taken, [dict(seq=1, id="s", tool="studio_say", args=dict(actor=1), blob="token")])
        self.act("studio_say", id="s", actor=1, wav="/a.wav")
        self.refused("id_conflict", "studio_say", id="s", actor=1, wav="/b.wav")

        def missing(tool, args):
            raise Refused("file_refused", "No such file.")
        self.hook(prepare=missing)
        self.assertEqual(self.refused("file_refused", "studio_say", id="t", actor=1, wav="/b.wav").details, {})
        self.hook()
        self.act("studio_say", id="t", actor=1, wav="/b.wav")

    def test_the_host_runs_exports_and_answers_for_an_absent_desk(self):
        seen = []

        def run(tool, args, online):
            seen.append((tool, args.get("operation"), online))
            if args.get("operation") in ("export_inx", "stop"):
                return lambda: dict(directory="/take")
        self.hook(run=run)
        self.turn = lambda: (self.jobs(), self.desk.poll())
        record = self.act("studio_record", operation="export_inx")
        self.assertEqual((record["state"], record["data"], record["notes"]), ("ended", dict(directory="/take"), []))
        self.assertEqual(self.remote.latest(), 0)
        self.turn = self.jobs
        self.now += 3
        record = self.act("studio_record", operation="stop")
        self.assertEqual((record["data"], record["notes"][0]["code"]), (dict(directory="/take"), "ended_by_host"))
        self.refused("desk_offline", "studio_quit")
        self.assertEqual(seen, [("studio_record", "export_inx", True), ("studio_record", "stop", False),
                                ("studio_quit", None, False)])

    def test_a_job_that_fails(self):
        def refuse():
            raise Refused("operation_failed", "Nothing records. key-1")

        def crash():
            raise OSError("key-1")
        self.turn = self.jobs
        self.remote.arm("desk", True, ["key-1"])
        for job, code in ((refuse, "operation_failed"), (crash, "internal_error")):
            self.hook(run=lambda *_: job)
            with patch("sys.stderr") as stderr:
                error = self.refused(code, "studio_record", operation="stop")
            self.assertEqual(error.record["state"], "failed")
            self.assertNotIn("key-1", json.dumps(error.error()) + str(stderr.mock_calls))
        self.assertIn("OSError", str(stderr.mock_calls))

    def test_nothing_starts_after_a_command_the_host_still_runs(self):
        release = threading.Event()
        self.hook(run=lambda tool, args, online: (lambda: release.wait(5) and {}) if tool == "studio_record" else None)
        self.act("studio_record", operation="export_inx", id="x", wait="none")
        self.refused("not_ready", "studio_pose", start=dict(after="x"), **POSE)
        self.desk.report(1, "ended")
        self.assertEqual(self.record("x")["state"], "queued")
        release.set()
        self.turn = lambda: (self.jobs(), self.desk.step())
        self.assertEqual(self.act("studio_wait", ids=["x"])["commands"][0]["state"], "ended")
        self.act("studio_pose", start=dict(after="x"), **POSE)

    def test_a_picture_is_one_the_host_accepts(self):
        header = dict(FIXTURES["blob"]["put"]["header"], desk=self.desk.ident)
        verdicts, seen = [None, dict(checked=True)], []
        self.hook(finish=lambda command, kind, head, data: seen.append((command, kind, data)) or verdicts.pop(0))

        def turn():
            for command in self.desk.poll():
                header["seq"] = command["seq"]
                self.desk.report(command["seq"], "applied")
                self.assertEqual(self.remote.accept(header, b"one"), dict(accepted=False))
                self.assertEqual(self.remote.accept(header, b"two"), dict(accepted=True))
                self.assertEqual(self.remote.accept(header, b"three"), dict(accepted=True))
        self.turn = turn
        result, images = self.remote.call("studio_picture", dict(values=True, afterFrame=5))
        self.assertEqual(result, dict(frame=9120, width=640, height=360, actors=header["actors"], checked=True))
        self.assertEqual(images, [dict(mimeType="image/jpeg", data=base64.b64encode(b"two").decode())])
        self.assertEqual(self.desk.taken[0], dict(seq=1, id=None, tool="studio_picture",
                                                  args=dict(width=640, format="jpeg", values=True, afterFrame=5)))
        self.assertEqual([data for _, _, data in seen], [b"one", b"two"])
        self.assertEqual(seen[0][:2], (dict(seq=1, tool="studio_picture", args=dict(values=True, afterFrame=5)),
                                       "picture"))
        self.assertEqual((self.remote.commands, self.events("command"), self.remote.agent()["log"]), ({}, [], []))

    def test_pictures_that_fail(self):
        header = dict(FIXTURES["blob"]["put"]["header"], desk=self.desk.ident)
        self.hook(finish=lambda *_: None)

        def thrice(command):
            for _ in range(3):
                self.remote.accept(dict(header, seq=command["seq"]), b"")
            return []
        self.desk.answer = thrice
        self.refused("not_ready", "studio_picture")
        self.desk.answer = lambda command: [dict(state="failed", code="operation_failed", message="No.")]
        self.assertEqual(self.refused("operation_failed", "studio_picture").details, {})
        self.desk.answer = lambda command: []
        begun = self.now
        self.refused("timeout", "studio_picture")
        self.assertEqual(self.now - begun, 10)
        self.turn = lambda: None
        self.refused("desk_offline", "studio_picture")

    def test_a_picture_after_a_command(self):
        order = []

        def answer(command):
            order.append(command["tool"])
            if command["tool"] == "studio_picture":
                header = FIXTURES["blob"]["put"]["header"]
                self.remote.accept(dict(header, desk=self.desk.ident, seq=command["seq"]), b"p")
                return []
            return [dict(state=state)]
        state = "applied"
        self.desk.answer = answer
        self.act("studio_pose", id="a", **POSE)
        self.refused("timeout", "studio_picture", after="a", timeoutMs=500)
        self.assertEqual(order, ["studio_pose"])
        self.desk.report(1, "replaced")
        self.act("studio_picture", after="a")
        state = "failed"
        self.refused("internal_error", "studio_pose", id="b", **POSE)
        self.refused("dependency_failed", "studio_picture", after="b")
        self.refused("not_found", "studio_picture", after="z")

    def test_a_profile_is_saved_when_the_host_wrote_it(self):
        save = dict(actor=1, operation="save", path="/show/hero.json")
        self.hook(prepare=lambda tool, args: (dict(actor=1, operation="save"), None),
                  finish=lambda command, kind, header, data: dict(path=command["args"]["path"], bytes=len(data)))

        def answer(command):
            header = dict(desk=self.desk.ident, seq=command["seq"], kind="profile")
            for bad in (dict(header, kind="picture"), dict(header, seq=[]), dict(header, seq=True), "x"):
                with self.assertRaises(ValueError):
                    self.remote.accept(bad, b"")
            with self.assertRaises(NotOwner):
                self.remote.accept(dict(header, desk="b"*32), b"")
            self.desk.report(command["seq"], "ended")
            self.remote.accept(header, b"{}")
            return []
        self.desk.answer = answer
        self.assertEqual(self.act("studio_profile", **save)["data"], dict(path="/show/hero.json", bytes=2))
        self.assertEqual(self.desk.taken[0]["args"], dict(actor=1, operation="save"))

        def exists(*_):
            raise Refused("file_refused", "The file exists.")
        self.remote.hooks.finish = exists
        self.assertEqual(self.refused("file_refused", "studio_profile", **save).record["state"], "failed")

    def test_a_profile_being_written_ends_as_the_host_says(self):
        self.quiet()

        def finish(command, kind, header, data):
            self.desk.report(1, "failed", code="timeout")
            self.assertEqual(self.remote.accept(header, data), dict(accepted=True))
            Desk(self.remote, "b"*32).poll(claim=True)
            written.append(data)
            return dict(bytes=2)
        written = []
        self.hook(finish=finish)
        self.act("studio_profile", actor=1, operation="save", path="/hero.json", id="p", wait="none")
        self.desk.poll()
        self.remote.accept(dict(desk=self.desk.ident, seq=1, kind="profile"), b"{}")
        self.assertEqual((written, self.record("p")["state"]), ([b"{}"], "ended"))

    def test_a_cancelled_profile_or_picture_is_not_a_success(self):
        self.desk.answer = lambda command: [dict(state="cancelled")]
        save = dict(actor=1, operation="save", path="/hero.json")
        self.assertEqual(self.act("studio_profile", **save)["state"], "cancelled")
        self.refused("cancelled", "studio_picture")

    def test_a_profile_that_the_host_wants_again_or_cannot_finish(self):
        self.quiet()
        self.act("studio_profile", actor=1, operation="save", path="/hero.json", id="p", wait="none")
        self.desk.poll()
        header = dict(desk=self.desk.ident, seq=1, kind="profile")
        self.hook(finish=lambda *_: None)
        self.assertEqual(self.remote.accept(header, b"{}"), dict(accepted=False))
        self.hook(finish=lambda *_: {}["gone"])
        with patch("sys.stderr"):
            self.assertEqual(self.remote.accept(header, b"{}"), dict(accepted=True))
        self.assertEqual(self.record("p")["code"], "internal_error")

    def test_quit_ends_the_host_after_the_reply(self):
        for finish in (True, False):
            self.make()
            ended, how = threading.Event(), []
            self.hook(quit=lambda finish: (how.append(finish), ended.set()))
            self.desk.answer = lambda command: [dict(state="applied")]
            self.act("studio_quit", id="q", finish=finish)
            self.assertFalse(ended.wait(.4))
            self.desk.report(1, "ended")
            self.refused("studio_closing", "studio_pose", **POSE)
            self.assertEqual(self.act("studio_wait", ids=["q"])["commands"][0]["state"], "ended")
            self.assertTrue(ended.wait(5))
            self.assertEqual(how, [finish])

    def test_a_closing_studio_still_lets_the_page_finish_its_recording(self):
        self.remote.closing = True
        self.refused("studio_closing", "studio_record", operation="stop")
        self.desk.answer = lambda command: [dict(state="ended")]
        self.remote.save_recording(5)
        self.assertEqual([(c["tool"], c["args"]) for c in self.desk.taken], [("studio_record", dict(operation="stop"))])
        self.turn, began = lambda: None, self.now
        self.remote.save_recording(1)
        self.assertEqual(self.now - began, 1)

    def test_status(self):
        self.make(actors=1, desk=False)
        self.remote.arm("env", True)
        self.hook(status=lambda status, include: dict(record=dict(status["record"], seconds=4)))
        offline = self.act("studio_status")
        self.assertEqual(offline.keys() | {"camera"}, FIXTURES["status"]["offline"].keys())
        for key in ("connected", "program", "actors", "audio", "guest"):
            self.assertEqual(offline[key], FIXTURES["status"]["offline"][key])
        self.assertEqual((offline["ageMs"], offline["record"]["seconds"]), (None, 4))
        request = FIXTURES["control"]["request"]
        self.remote.exchange(dict(request, after=0))
        self.now += .0125
        status = self.act("studio_status")
        for key in ("connected", "ageMs", "desk", "program", "actors", "audio", "guest", "agent"):
            self.assertEqual(status[key], FIXTURES["status"]["default"][key], key)

    def test_status_sections_and_one_actor(self):
        self.desk.poll(sections=dict(library=dict(actors=[dict(actor=1), dict(actor=2)]), other=1))
        self.desk.poll(sections=dict(settings=dict(program={}, actors=[dict(actor=1), dict(actor=2)])))
        status = self.act("studio_status", actor=2, include=["library", "settings", "channels"])
        self.assertEqual([actor["actor"] for actor in status["actors"]], [2])
        self.assertEqual((status["library"], status["settings"], status["channels"]),
                         (dict(actors=[dict(actor=2)]), dict(program={}, actors=[dict(actor=2)]), None))
        self.assertNotIn("library", self.act("studio_status"))
        self.assertEqual(len(self.act("studio_status", include=["library"])["library"]["actors"]), 2)

    def test_a_guest_code_is_only_in_its_record(self):
        self.remote.agent(grants=["guest"])
        self.desk.answer = lambda command: [dict(state="applied"), dict(state="ended", data=dict(code="INVITE", x=1))]
        self.assertEqual(self.act("studio_guest", operation="invite", id="g", wait="ended")["data"]["code"], "INVITE")
        self.assertEqual(self.record("g")["data"]["code"], "INVITE")
        status = self.act("studio_status", include=["log"])
        self.assertEqual(status["log"][0]["data"], dict(x=1))
        self.assertNotIn("INVITE", json.dumps([status, self.act("studio_wait", after=0), self.remote.agent()]))
        self.assertEqual(self.record("g")["data"]["code"], "INVITE")

    def test_the_log_has_the_newest_fifty(self):
        for i in range(60):
            self.act("studio_pose", id=f"p{i}", **POSE)
        self.now += .5
        log = self.act("studio_status", include=["log"])["log"]
        self.assertEqual((len(log), log[-1]["id"], log[-1]["ageMs"]), (50, "p59", 750))
        self.assertEqual(len(self.remote.agent()["log"]), 20)

    def test_secrets_never_come_out(self):
        self.make(secrets=["rtmp://host/app", "rtmp://host/app/key", ""])
        self.remote.arm("desk", False, ["armed", None])
        dirty = "at rtmp://host/app/key armed"
        self.desk.answer = lambda command: [dict(state="failed", code="operation_failed", message=dirty,
                                                 data=dict(a=["at rtmp://host/app/key"]),
                                                 notes=[dict(code="x", text=dirty)])]
        error = self.refused("operation_failed", "studio_pose", **POSE)
        self.assertEqual(error.message, "at [private] [private]")
        self.remote.event("record", "failed", "x"*390 + "rtmp://host/app/key")  # Cut in the middle of the secret.
        self.desk.status["record"]["error"] = dirty
        self.desk.poll(events=[dict(n=n, kind=kind, code=code, text=dirty, actor=None, id=None)
                               for n, (kind, code) in enumerate((("record", "failed"), ("notice", "mix")))])
        self.hook(status=lambda status, include: dict(output=dict(url="view=armed")))
        status = self.act("studio_status", include=["output", "log"])
        self.assertEqual(status.pop("output"), dict(url="view=armed"))
        text = json.dumps([error.error(), error.record, status, self.act("studio_wait", after=0)])
        for secret in ("rtmp:", "/key", "armed"):
            self.assertNotIn(secret, text)

    def test_a_stream_key_that_is_a_plain_word_changes_no_word_of_the_studio(self):
        plain = {}
        for keys in ([], ["live", "idle", "test", "applied", "studio", "c1", "Wave"]):
            self.make(grants=["record", "broadcast"])
            self.remote.arm("env", True, keys)
            self.desk.status["broadcast"].update(state="live", error=None)
            self.desk.answer = lambda command: [dict(state="applied", data=dict(name="Wave", channels=["yaw"]))]
            record = self.act("studio_play", actor=1, action="mix", name="Wave")
            self.desk.report(1, "failed", code="render_refused", message="The model could not draw this.")
            self.desk.poll(events=[dict(n=1, kind="broadcast", code="live", text="env", actor=None, id=None)])
            errors = [self.refused("grant_required", "studio_devices", operation="list").error(),
                      self.refused("invalid_argument", "studio_play", actor=1, action="live").error()]
            told = json.dumps([record, errors, self.act("studio_wait", after=0), self.act("studio_status", include=["log"])])
            self.assertEqual(told, plain.setdefault("told", told))
        # What a program or an exception says goes through the filter.
        self.assertEqual(self.remote.scrub("rtmp: test rejected"), "rtmp: [private] rejected")


class WaitTest(RemoteTest):
    def test_for_commands(self):
        self.act("studio_pose", id="a", **POSE)
        self.act("studio_pose", id="b", **POSE)
        self.turn = lambda: self.desk.report(1 if self.now < 1001 else 2, "settled")
        reply = self.act("studio_wait", ids=["a", "b"])
        self.assertEqual([command["state"] for command in reply["commands"]], ["settled", "settled"])
        self.assertEqual((reply["timedOut"], reply["events"], reply["missed"]), (False, [], False))
        self.quiet()
        begun = self.now
        reply = self.act("studio_wait", ids=["a"], until="ended", kinds=["desk"])
        self.assertEqual((reply["timedOut"], self.now - begun), (True, 10))
        self.desk.report(1, "cancelled")
        self.assertFalse(self.act("studio_wait", ids=["a"], until="ended")["timedOut"])
        self.refused("not_found", "studio_wait", ids=["a", "zz"])

    def test_for_events(self):
        self.turn = lambda: self.remote.event("camera" if self.now < 1001 else "record", "failed")
        reply = self.act("studio_wait", kinds=["record"])
        self.assertEqual([event["kind"] for event in reply["events"]], ["record"])
        self.assertEqual(reply["cursor"], self.remote.cursor)
        self.turn = lambda: None
        self.assertEqual(self.act("studio_wait", after=reply["cursor"], timeoutMs=0),
                         dict(cursor=reply["cursor"], missed=False, timedOut=True, commands=[], events=[]))
        self.act("studio_wait", after=reply["cursor"]-1)
        self.make()
        self.act("studio_pose", id="a", **POSE)
        self.assertEqual(self.act("studio_wait", ids=["a"], until="applied", after=0)["events"][0]["kind"], "desk")

    def test_a_cursor_that_the_ring_has_lost(self):
        for i in range(600):
            self.remote.event("camera", "failed")
        for after, missed, count in ((88, True, 512), (89, False, 512), (600, False, 1), (9999, True, 512)):
            reply = self.act("studio_wait", after=after, timeoutMs=0)
            self.assertEqual((reply["missed"], len(reply["events"])), (missed, count), after)

    def test_close_wakes_every_waiter(self):
        self.turn = self.remote.close
        self.refused("studio_closing", "studio_wait")
        self.refused("studio_closing", "studio_pose", **POSE)
        self.act("studio_status")

    def test_only_64_calls_wait_at_once_and_a_stop_is_none_of_them(self):
        waits = [self.remote._begin("studio_wait", dict(timeoutMs=0)) for _ in range(64)]
        self.refused("not_found", "studio_wait", ids=["unknown"])
        for tool in ("studio_wait", "studio_picture"):
            self.refused("busy", tool)
        self.act("studio_stop")
        self.act("studio_status")
        waits.pop()()
        self.act("studio_wait", timeoutMs=0)
        self.act("studio_wait", timeoutMs=0)

    def test_every_change_wakes_the_waiters(self):
        self.act("studio_pose", **POSE)
        for change in (lambda: self.remote._set(self.remote.commands[1], "ended"), self.remote.close,
                       lambda: self.remote.event("camera", "failed")):
            with patch.object(self.remote.changed, "notify_all") as notify, self.remote.changed:
                self.remote.commands[1].told = False  # A told command also makes an event.
                change()
            notify.assert_called_once_with()

    def test_a_real_waiter(self):
        remote, done = Remote(1, DOC), []
        wait = remote._begin("studio_wait", {})
        thread = threading.Thread(target=lambda: done.append(wait()), daemon=True)
        thread.start()
        remote.event("camera", "failed")
        thread.join(5)
        self.assertEqual(done[0][0]["events"][0]["kind"], "camera")


class McpTest(RemoteTest):
    def rpc(self, method, **params):
        reply = self.remote.request(dict(jsonrpc="2.0", id=1, method=method, params=params))
        self.assertEqual((reply["jsonrpc"], reply["id"]), ("2.0", 1))
        return reply.get("result") or reply.get("error")

    def tool(self, tool, **args):
        return self.rpc("tools/call", name=tool, arguments=args)

    def test_initialize(self):
        for asked, given in (("2024-11-05", "2024-11-05"), ("2025-03-26", "2025-03-26"), ("2025-06-18", "2025-06-18"),
                             ("2025-11-25", "2025-11-25"), ("2030-01-01", "2025-11-25"), (["x"], "2025-11-25")):
            result = self.rpc("initialize", protocolVersion=asked)
            self.assertEqual(result, dict(protocolVersion=given, capabilities=dict(tools={}),
                                          serverInfo=dict(name="soul2d-studio", version=DOC["version"]),
                                          instructions=DOC["instructions"]))

    def test_the_name_in_initialize_is_only_a_name(self):
        for info, name in ((dict(name="claude-code"), "claude-code"), (dict(name="x"*99), "x"*48), ({}, None), ("x", None)):
            message = dict(method="initialize", params=dict(clientInfo=info))
            self.assertEqual(control.client_name(message), name)
        self.assertIsNone(control.client_name(dict(method="ping", params=dict(clientInfo=dict(name="x")))))
        self.assertIsNone(control.client_name([]))
        first = self.remote.session("first")
        for n in range(63):
            self.remote.session(str(n))
        self.assertEqual(self.remote.sessions[first], "first")
        self.remote.session("one more")
        self.assertNotIn(first, self.remote.sessions)

    def test_the_list_has_what_a_client_needs(self):
        listed = self.rpc("tools/list")["tools"]
        self.assertEqual([tool["name"] for tool in listed], [name for name in SPECS if name != "studio_start"])
        for tool in listed:
            self.assertEqual(tool, {key: SPECS[tool["name"]][key]
                                    for key in ("name", "title", "description", "inputSchema", "annotations")})
        self.assertEqual(listed, self.remote.tools())

    def test_results_have_the_shapes_of_the_transport_examples(self):
        example = FIXTURES["transport"]["mcp"]
        record = example["success"]["structuredContent"]
        self.make(actors=1)
        self.remote.seq = 41
        self.desk.answer = lambda command: [{key: record[key] for key in ("state", "frame", "data")}]
        self.assertEqual(self.tool("studio_pose", id="look-3", **POSE), example["success"])
        failure = example["failure"]["structuredContent"]["error"]["details"]["command"]
        self.remote.seq = 45
        self.desk.answer = lambda command: [{key: failure[key] for key in ("state", "code", "message")}]
        self.assertEqual(self.tool("studio_play", **HEART), example["failure"])

        header = dict(FIXTURES["blob"]["put"]["header"], desk=self.desk.ident)
        picture = example["picture"]["structuredContent"]
        self.remote.hooks = Hooks()
        self.remote.hooks.finish = lambda *_: dict(actors=picture["actors"])
        image = base64.b64decode(example["picture"]["content"][0]["data"])
        self.desk.answer = lambda command: self.remote.accept(dict(header, seq=command["seq"]), image) and []
        self.assertEqual(self.tool("studio_picture"), example["picture"])

    def test_faults_of_the_call_are_results_and_faults_of_the_message_are_errors(self):
        for name in ("studio_start", None, {}):
            result = self.rpc("tools/call", name=name)
            self.assertEqual((result["isError"], result["structuredContent"]["error"]["code"]), (True, "unknown_tool"))
        self.assertEqual(self.tool("studio_pose")["structuredContent"]["error"]["code"], "invalid_argument")
        good = dict(jsonrpc="2.0", id=1, method="tools/call", params=dict(name="studio_play", arguments=HEART))
        for bad, code in ((dict(good, method="quit"), -32601), (dict(good, params=[]), -32602),
                          (dict(good, id=True), -32600), (dict(good, id=None), -32600),
                          (dict(good, jsonrpc="1.0"), -32600), ([good], -32600)):
            self.assertEqual(self.remote.request(bad)["error"]["code"], code)
        del good["id"]
        self.assertIsNone(self.remote.request(good))
        self.assertEqual(self.desk.taken, [])


# serve() with a desk thread, loaded the way the Rust launcher loads it.
SERVER = """
import json, sys, threading, time, types
module = types.ModuleType("control")
with open(sys.argv[1], "rb") as source:
    exec(compile(source.read(), "control.py", "exec"), module.__dict__)
with open(sys.argv[2], encoding="utf-8") as source:
    remote = module.Remote(1, json.load(source))
body, after, results = json.loads(sys.argv[3]), 0, []
def desk():
    global after, results
    while True:
        commands = remote.exchange(dict(body, after=after, results=results))["commands"]
        results = [dict(seq=command["seq"], state="ended") for command in commands]
        after = max([after, *(command["seq"] for command in commands)])
        time.sleep(.01)
remote.exchange(dict(body, after=0))
threading.Thread(target=desk, daemon=True).start()
closed = threading.Event()
reader = threading.Thread(target=remote.serve, args=(closed.set, sys.argv[4].encode()), daemon=True)
reader.start()
assert closed.wait(30)
reader.join()
"""


class StdioTest(unittest.TestCase):
    def start(self, initial=""):
        request = FIXTURES["control"]["request"]
        process = subprocess.Popen([sys.executable, "-I", "-c", SERVER, HERE/"control.py", HERE/"tools.json",
                                    json.dumps(dict(desk=request["desk"], status=request["status"])), initial],
                                   stdin=subprocess.PIPE, stdout=subprocess.PIPE)
        self.addCleanup(process.stdout.close)
        self.addCleanup(process.kill)
        return process

    @staticmethod
    def call(ident, tool, **args):
        params = dict(name=tool, arguments=args)
        return json.dumps(dict(jsonrpc="2.0", id=ident, method="tools/call", params=params)) + "\n"

    def test_stop_answers_while_a_wait_blocks(self):
        process = self.start()
        process.stdin.write((self.call("wait", "studio_wait", kinds=["camera"], timeoutMs=1500)
                             + self.call("pose", "studio_pose", wait="ended", **POSE)).encode())
        process.stdin.flush()
        self.assertEqual(json.loads(process.stdout.readline())["id"], "pose")
        process.stdin.write(self.call("stop", "studio_stop").encode())
        process.stdin.flush()
        stop = json.loads(process.stdout.readline())
        self.assertEqual((stop["id"], stop["result"]["structuredContent"]["state"]), ("stop", "ended"))
        # The wait still answers although stdin is closed.
        process.stdin.close()
        waited = json.loads(process.stdout.readline())
        self.assertEqual((waited["id"], waited["result"]["structuredContent"]["timedOut"]), ("wait", True))
        self.assertEqual(process.wait(10), 0)

    def test_calls_start_in_the_order_of_the_lines(self):
        process = self.start()
        lines = "".join(self.call(i, "studio_pose", **POSE) for i in range(40))
        replies = map(json.loads, process.communicate(lines.encode(), timeout=20)[0].splitlines())
        self.assertEqual({reply["id"]: reply["result"]["structuredContent"]["seq"] for reply in replies},
                         {i: i+1 for i in range(40)})

    def test_lines_are_put_together_and_bad_ones_are_answered(self):
        process = self.start('{"jsonrpc":"2.0","id":1,"method":"initialize"}\n{"json')
        data = (b'rpc":"2.0","method":"notifications/initialized"}\n'
                b'{"jsonrpc":"2.0","id":2,"method":"tools/list"}\n'
                b'bad json\n' + b"["*200000 + b"\n" + b" "*1100000 + b'{"jsonrpc":"2.0","id":3,"method":"ping"}\n'
                b'\n{"jsonrpc":"2.0","id":"ok","method":"ping"}\n')
        out, _ = process.communicate(data, timeout=20)
        init, listing, bad, deep, large, ping = map(json.loads, out.splitlines())
        self.assertEqual((init["id"], len(listing["result"]["tools"])), (1, 16))
        self.assertEqual([reply["error"]["code"] for reply in (bad, deep, large)], [-32700]*3)
        self.assertEqual(ping, dict(jsonrpc="2.0", id="ok", result={}))
        self.assertEqual(process.returncode, 0)


if __name__ == "__main__":
    unittest.main()
