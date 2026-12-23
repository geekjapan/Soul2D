"""tools.json and fixtures/control.json agree with each other, with motion.js and with doc/agent-control.md."""
import json
from pathlib import Path
import re
import unittest

HERE = Path(__file__).resolve().parent
DOC = json.loads((HERE/"tools.json").read_text(encoding="utf-8"))
FIXTURES = json.loads((HERE/"fixtures/control.json").read_text(encoding="utf-8"))
TOOLS = {tool["name"]: tool for tool in DOC["tools"]}
CLASSES = {"always", "perform", "record", "devices", "guest", "broadcast"}
STATES = {"queued", "applied", "settled", "ended", "refused", "expired", "replaced", "cancelled", "failed"}
KEYWORDS = {"type", "enum", "minimum", "maximum", "minLength", "maxLength", "pattern", "properties", "required",
            "additionalProperties", "items", "minItems", "maxItems", "minProperties", "maxProperties", "description"}
RULES = {"when", "within", "text", "require", "forbid", "only", "exactlyOne", "atLeastOne", "atMostOne", "anyTrue",
         "among", "ascending", "first", "maxTotalMs", "of", "times", "maxItemsOf"}
TYPES = {"object": dict, "array": list, "string": str, "boolean": bool, "null": type(None)}
ENVELOPE = {"id", "wait", "timeoutMs"}


def is_type(value, name):
    if name in ("integer", "number"):
        return type(value) is int or name == "number" and type(value) is float
    return type(value) is TYPES[name]


def valid(schema, value):
    """The keywords tools.json may use. The production validator is in control.py."""
    kinds = schema.get("type", [])
    if not any(is_type(value, kind) for kind in ([kinds] if isinstance(kinds, str) else kinds)):
        return False
    if "enum" in schema and value not in schema["enum"]:
        return False
    if type(value) in (int, float):
        return schema.get("minimum", value) <= value <= schema.get("maximum", value)
    if isinstance(value, str):
        pattern = re.sub(r"\$$", r"\\Z", schema.get("pattern", ""))
        size, unit = len(value), "Length"
        if not re.search(pattern, value):
            return False
    elif isinstance(value, list):
        size, unit = len(value), "Items"
        if not all(valid(schema["items"], item) for item in value):
            return False
    elif isinstance(value, dict):
        size, unit = len(value), "Properties"
        known, other = schema.get("properties", {}), schema["additionalProperties"]
        if not set(schema.get("required", ())) <= value.keys():
            return False
        if not all(valid(known[k], v) if k in known else other and valid(other, v) for k, v in value.items()):
            return False
    else:
        return True
    return schema.get("min"+unit, 0) <= size <= schema.get("max"+unit, size)


def broken_rule(tool, args):
    """The first of the tool's rules that args break, as rules.arguments describes them."""
    for rule in tool.get("rules", ()):
        when = dict(rule.get("when", {}))
        present = when.pop("present", None)
        if present and not any(name in args for name in present):
            continue
        if any(name not in args or args[name] not in values for name, values in when.items()):
            continue
        scope = args.get(rule["within"]) if "within" in rule else args
        if scope is None:
            continue
        given = lambda key: sum(name in scope for name in rule[key])
        ok = (("require" not in rule or given("require") == len(rule["require"]))
              and ("forbid" not in rule or not given("forbid"))
              and ("only" not in rule or scope.keys() <= set(rule["only"]))
              and ("exactlyOne" not in rule or given("exactlyOne") == 1)
              and ("atLeastOne" not in rule or given("atLeastOne") > 0)
              and ("atMostOne" not in rule or given("atMostOne") < 2)
              and ("anyTrue" not in rule or any(scope.get(name) is True for name in rule["anyTrue"]))
              and all(scope.get(name, values[0]) in values for name, values in rule.get("among", {}).items())
              and all(len(scope.get(name, ())) <= most for name, most in rule.get("maxItemsOf", {}).items()))
        if ok and "ascending" in rule and rule["ascending"][0] in scope:
            name, field = rule["ascending"]
            times = [row[field] for row in scope[name]]
            ok = all(a < b for a, b in zip(times, times[1:])) and times[0] == rule.get("first", times[0])
        if ok and "of" in rule and rule["of"][0] in scope:
            name, field = rule["of"]
            ok = scope[name][-1][field] * scope.get(rule["times"], 1) <= rule["maxTotalMs"]
        if not ok:
            return rule
    return None


def authority(tool, args, state):
    """None or an error code, as rules.authority describes it."""
    rule = tool["authority"]
    kind = rule.get("cases", {}).get(args.get(rule.get("by")), rule["default"])
    held = args.get("action") == "return" and state["awayBy"][args["actor"]-1] == "operator"
    if rule.get("condition") == "audio" and "audio" in args:
        now, patch = state["audio"], args["audio"]
        after = {**now, **patch}
        loudness = [0 if a["muted"] else a["volume"] for a in (now, after)]
        lowers = (after["volume"] <= now["volume"] and after["muted"] >= now["muted"]
                  and after["monitor"] <= now["monitor"])
        if lowers and args.keys() - ENVELOPE - {"actor"} == {"audio"}:
            kind = "always"
        else:
            restores = loudness[0] == 0 < loudness[1]
            held = now["mutedBy"] == "operator" and (after["volume"] > now["volume"] or now["muted"] > after["muted"])
            kind = "devices" if restores and now["microphones"] else kind
    if kind == "always":
        return None
    if state["paused"]:
        return "paused_by_operator"
    if held:
        return "held_by_operator"
    return None if kind == "perform" or kind in state["grants"] else "grant_required"


def walk(schema):
    yield schema
    for child in schema.get("properties", {}).values():
        yield from walk(child)
    for key in ("items", "additionalProperties"):
        if isinstance(schema.get(key), dict):
            yield from walk(schema[key])


def find(key, value):
    if isinstance(value, dict):
        if key in value:
            yield value[key]
        for child in value.values():
            yield from find(key, child)
    elif isinstance(value, list):
        for child in value:
            yield from find(key, child)


def motion_channels():
    """Name to signedness from motion.js and the limb channels of hands.js."""
    motion, hands = ((HERE/name).read_text(encoding="utf-8") for name in ("motion.js", "hands.js"))

    def names(text, pattern):
        return re.findall(r"'(\w+)'", re.search(pattern, text, re.S).group(1))

    fingers = names(hands, r"const fingers=\[(.*?)\]")
    limbs = names(hands, r"for \(const name of \[(.*?)\]\)") + fingers
    all_names = re.findall(r"(\w+)\s*:\s*'", re.search(r"export const channels = \{(.*?)\n\}", motion, re.S).group(1))
    all_names += re.findall(r"(\w+):'", re.search(r"export const limbChannels=\{(.*?)\}", hands).group(1))
    positive = names(motion, r"export const absolute = new Set\(\[(.*?)\]\)")
    pushed = re.search(r"limbAbsolute\.push\((.*)\)", hands).group(1)
    for side in "LR":
        all_names += [name+side for name in limbs] + ["hand"+side+"Visible"]
        positive += [a+side+b for a, b in re.findall(r"(?<!\+)'(\w+)'\+side(?:\+'(\w+)')?", pushed)]
        positive += [name+side for name in fingers]
    return {name: name in positive for name in all_names}


class ToolsTest(unittest.TestCase):
    def test_every_tool_is_complete_and_listed_once(self):
        names = [tool["name"] for tool in DOC["tools"]]
        self.assertEqual(len(names), 17)
        self.assertEqual(len(set(names)), 17)
        self.assertEqual([name for name, tool in TOOLS.items() if "hosts" in tool], ["studio_start"])
        for name, tool in TOOLS.items():
            with self.subTest(name):
                self.assertTrue(tool["title"] and tool["description"] and tool["effect"])
                hints = ("readOnlyHint", "destructiveHint", "idempotentHint", "openWorldHint")
                kinds = {key: type(value) for key, value in tool["annotations"].items()}
                self.assertEqual(kinds, dict.fromkeys(hints, bool))
                acts = name not in ("studio_status", "studio_picture", "studio_wait", "studio_start")
                self.assertEqual(ENVELOPE <= tool["inputSchema"]["properties"].keys(), acts)

    def test_schemas_use_the_agreed_keywords_and_are_closed_and_described(self):
        for name, tool in TOOLS.items():
            self.assertEqual(tool["inputSchema"]["type"], "object")
            for schema in walk(tool["inputSchema"]):
                with self.subTest(name, schema=str(schema)[:120]):
                    self.assertLessEqual(schema.keys(), KEYWORDS)
                    if "object" in schema["type"]:
                        self.assertIn("additionalProperties", schema)
                        self.assertNotEqual(schema["additionalProperties"], True)
                        self.assertLessEqual(set(schema.get("required", ())), schema.get("properties", {}).keys())
                    for key, child in schema.get("properties", {}).items():
                        self.assertTrue(child.get("description"), key)

    def test_channels_and_their_signs_are_those_of_motion_js(self):
        channels = motion_channels()
        self.assertEqual(len(channels), 62)
        pose = TOOLS["studio_pose"]["inputSchema"]["properties"]["values"]
        keys = TOOLS["studio_motion"]["inputSchema"]["properties"]["keys"]["items"]["properties"]["values"]
        mapping = TOOLS["studio_set"]["inputSchema"]["properties"]["mapping"]["items"]["properties"]["channel"]
        for values in (pose, keys):
            self.assertEqual({name: value["minimum"] == 0 for name, value in values["properties"].items()}, channels)
            limits = {(value["type"], value["maximum"]) for value in values["properties"].values()}
            self.assertEqual(limits, {("number", 1)})
        self.assertEqual(sorted(mapping["enum"]), sorted(channels))
        listed = FIXTURES["status"]["channels"]["actors"][0]["channels"]
        self.assertEqual({name: value["min"] == 0 for name, value in listed.items()}, channels)

    def test_rules_and_authority_name_real_arguments(self):
        for name, tool in TOOLS.items():
            properties = tool["inputSchema"]["properties"]
            with self.subTest(name):
                rule = tool["authority"]
                self.assertLessEqual({rule["default"], *rule.get("cases", {}).values()}, CLASSES)
                if "by" in rule:
                    self.assertLessEqual(set(rule["cases"]), set(properties[rule["by"]]["enum"]))
                for rule in tool.get("rules", ()):
                    self.assertLessEqual(rule.keys(), RULES)
                    self.assertTrue(rule["text"])
                    known = properties[rule["within"]]["properties"] if "within" in rule else properties
                    when = dict(rule.get("when", {}))
                    self.assertLessEqual({*when.pop("present", ()), *when}, properties.keys())
                    for key in ("require", "forbid", "only", "exactlyOne", "atLeastOne", "atMostOne", "anyTrue",
                                "among"):
                        self.assertLessEqual(set(rule.get(key, ())), known.keys())
                    for key, values in [*when.items(), *rule.get("among", {}).items()]:
                        self.assertLessEqual(set(values), set(properties[key].get("enum", values)))
        self.assertEqual(RULES - {"text", "first", "of", "times"}, DOC["rules"]["arguments"].keys() - {"purpose"})

    def test_codes_have_the_status_of_the_contract(self):
        text = (HERE.parents[1]/"doc/agent-control.md").read_text(encoding="utf-8")
        rows = re.findall(r"^\| ([\d, ]+) \| (.*) \|$", text, re.M)
        rows += [("409", re.search(r"^Studio refusals with status 409: (.*)$", text, re.M).group(1))]
        allowed = {code: status.split(", ") for status, row in rows for code in re.findall(r"`(\w+)`", row)}
        for code, status in DOC["codes"].items():
            self.assertIn(str(status), allowed[code], code)


class FixturesTest(unittest.TestCase):
    def test_good_calls_pass_and_bad_calls_fail_where_they_say(self):
        self.assertEqual(FIXTURES["calls"].keys(), TOOLS.keys())
        for name, calls in FIXTURES["calls"].items():
            tool = TOOLS[name]
            for call in calls["good"]:
                with self.subTest(name, args=call):
                    self.assertTrue(valid(tool["inputSchema"], call))
                    self.assertIsNone(broken_rule(tool, call))
            self.assertTrue(calls["bad"])
            for call in calls["bad"]:
                with self.subTest(name, bad=call["args"]):
                    fits = valid(tool["inputSchema"], call["args"])
                    self.assertEqual(fits, call["by"] == "rule")
                    self.assertTrue(not fits or broken_rule(tool, call["args"]))

    def test_every_rule_has_a_bad_call(self):
        for name, tool in TOOLS.items():
            bad = FIXTURES["calls"][name]["bad"]
            broken = [broken_rule(tool, call["args"]) for call in bad if call["by"] == "rule"]
            for rule in tool.get("rules", ()):
                self.assertIn(rule, broken, name)

    def test_authority_cases(self):
        seen = set()
        for case in FIXTURES["authority"]:
            tool = TOOLS[case["tool"]]
            seen.add(case["tool"])
            with self.subTest(case["tool"], args=case["args"], state=case["state"]):
                self.assertTrue(valid(tool["inputSchema"], case["args"]))
                self.assertIsNone(broken_rule(tool, case["args"]))
                self.assertEqual(authority(tool, case["args"], {**FIXTURES["authorityDefaults"], **case["state"]}),
                                 case["expect"])
        for name, tool in TOOLS.items():
            if tool["authority"].keys() != {"default"}:
                self.assertIn(name, seen)

    def test_records_have_one_shape(self):
        self.assertEqual(FIXTURES["records"].keys(), STATES)
        applied = [case for cases in FIXTURES["applied"].values() for case in cases]
        for record in [*FIXTURES["records"].values(), *(case["record"] for case in applied)]:
            with self.subTest(record["id"]):
                extra = {"code", "message"} if record["state"] in ("refused", "expired", "failed") else set()
                extra |= {"id", "seq", "tool", "actor", "state", "frame", "data", "notes"}
                self.assertEqual(record.keys(), extra)
        for state, record in FIXTURES["records"].items():
            self.assertEqual(record["state"], state)

    def test_every_acting_tool_has_applied_data(self):
        acting = {name for name, tool in TOOLS.items() if ENVELOPE <= tool["inputSchema"]["properties"].keys()}
        self.assertEqual(FIXTURES["applied"].keys(), acting)
        for name, cases in FIXTURES["applied"].items():
            for case in cases:
                with self.subTest(name, args=case["args"]):
                    self.assertTrue(valid(TOOLS[name]["inputSchema"], case["args"]))
                    self.assertIsNone(broken_rule(TOOLS[name], case["args"]))
                    self.assertEqual(case["record"]["tool"], name)
                    self.assertEqual(case["record"]["actor"], case["args"].get("actor"))

    def test_status_sections_can_be_sent_back(self):
        status, sections = FIXTURES["status"], TOOLS["studio_status"]["inputSchema"]["properties"]["include"]
        self.assertEqual(status.keys() - {"default", "offline"}, set(sections["items"]["enum"]))
        self.assertEqual(status["default"].keys(), status["offline"].keys())
        settings = status["settings"]
        patches = [{key: settings[key] for key in ("program", "audio")}, *settings["actors"]]
        for args in patches:
            self.assertTrue(valid(TOOLS["studio_set"]["inputSchema"], args), args)
            self.assertIsNone(broken_rule(TOOLS["studio_set"], args))
        library = status["library"]["actors"][0]
        for kind, field in dict(expression="expressions", mix="mixes", outfit="outfits", prop="props").items():
            for item in library[field]:
                args = dict(actor=1, kind=kind, operation="save", name=item["name"],
                            item={key: value for key, value in item.items() if key != "name"})
                self.assertTrue(valid(TOOLS["studio_library"]["inputSchema"], args), args)
                self.assertIsNone(broken_rule(TOOLS["studio_library"], args))

    def test_states_are_those_listed_in_enums(self):
        reports = [*(FIXTURES["status"][name] for name in ("default", "offline")),
                   *(FIXTURES["control"][name]["status"] for name in ("request", "report", "claim"))]
        enums = dict(FIXTURES["enums"])
        states, codes = enums.pop("agent.state"), enums.pop("notes")
        for path, values in enums.items():
            part, _, field = path.partition(".")
            for status in reports:
                scopes = [status[part]] if part in status else [actor[part] for actor in status["actors"]]
                found = [scope[field] for scope in scopes if scope] if field else scopes
                self.assertLessEqual(set(found), set(values), path)
        for agent in find("agent", FIXTURES["control"]):
            self.assertIn(agent.get("state", "off"), states)
        for notes in find("notes", [FIXTURES["records"], FIXTURES["applied"]]):
            self.assertLessEqual({note["code"] for note in notes}, set(codes))
        self.assertLessEqual({device["state"] for device in FIXTURES["status"]["devices"]["actors"]},
                             set(FIXTURES["enums"]["capture.state"]))

    def test_events_cover_every_kind_in_order(self):
        kinds = TOOLS["studio_wait"]["inputSchema"]["properties"]["kinds"]["items"]["enum"]
        events = FIXTURES["events"]
        self.assertEqual({event["kind"] for event in events}, set(kinds))
        self.assertEqual({tuple(event) for event in events}, {("cursor", "ms", "kind", "actor", "id", "code", "text")})
        self.assertTrue(all(b["cursor"] == a["cursor"]+1 for a, b in zip(events, events[1:])))

    def test_errors_use_known_codes_and_statuses(self):
        for error in find("error", FIXTURES["transport"]):
            self.assertEqual(error.keys(), {"code", "message", "details"})
            self.assertIn(error["code"], DOC["codes"])
        for reply in FIXTURES["transport"]["api"]:
            error = reply["body"].get("error")
            self.assertEqual(reply["status"], DOC["codes"][error["code"]] if error else 200)
        for record in FIXTURES["records"].values():
            self.assertIn(record.get("code", "timeout"), DOC["codes"])

    def test_desk_never_receives_a_path(self):
        for command in FIXTURES["control"]["reply"]["commands"]:
            for name in ("wav", "path", "png", *ENVELOPE):
                self.assertEqual(list(find(name, command["args"])), [], name)
        self.assertEqual(json.loads(FIXTURES["announce"]).keys(), {"port", "pid"})
        self.assertEqual(FIXTURES["records"]["replaced"]["data"]["replacedBy"].keys(), {"id", "tool", "client"})


if __name__ == "__main__":
    unittest.main()
