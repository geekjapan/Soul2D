"""The agent's side of a running Studio: checks calls, keeps the command ledger and events, speaks MCP.

Only the desk page performs. It polls exchange() for commands and reports what became of them. tools.json (`rules`)
and fixtures/control.json (`protocol`) describe the behaviour in full.
"""
import base64
from collections import OrderedDict, deque
from contextlib import contextmanager
from copy import deepcopy
import difflib
import json
import os
import re
from secrets import token_hex
import sys
import threading
import time
import traceback

PROTOCOLS = ("2024-11-05", "2025-03-26", "2025-06-18", "2025-11-25")
GRANTS = ("record", "devices", "guest", "broadcast")
# How far a command has come, and how far a call waits. Level 3 is final.
LEVEL = dict(none=0, queued=0, applied=1, settled=2, ended=3, refused=3, expired=3, replaced=3, cancelled=3, failed=3)
FAILURES = ("refused", "expired", "failed")
UNPLANNED = ("operation_failed", "internal_error")  # Their messages can quote a program or an exception.
ENVELOPE = ("id", "wait", "timeoutMs")
# The calls that hooks.run can execute without a desk.
HOSTED = {("studio_record", "stop"), ("studio_record", "export_inx"), ("studio_record", "export_iki"),
          ("studio_record", "export_clips"),
          ("studio_broadcast", "stop"), ("studio_quit", None)}
DESK_EVENTS = ("notice", "device", "guest", "trigger", "record", "broadcast", "operator")
SECTIONS = ("settings", "library", "channels", "devices")
OFFLINE = dict(desk=dict(kind=None, hidden=None), program=None, actors=[], audio=None,
               record=dict(state="idle", error=None),
               broadcast=dict(state="idle", destination=None, renderLimit=None, error=None), guest=None)
DESK_SILENT, OWNER_SILENT, AGENT_SILENT = 2, 3, 600
MAX_LINE = 1024*1024
SIZES = {str: ("Length", "characters"), list: ("Items", "items"), dict: ("Properties", "entries")}
TYPES = dict(object=dict, array=list, string=str, boolean=bool, null=type(None))
WORDS = dict(object="an object", array="a list", string="text", boolean="true or false", null="null",
             integer="a whole number", number="a number")


class Refused(Exception):
    """A call that did not do what it asks. `record` is its command, if it made one."""
    def __init__(self, code, message, details=None, record=None):
        super().__init__(message)
        self.code, self.message, self.record = code, message, record
        self.details = {**(details or {}), **(dict(command=record) if record else {})}

    def error(self):
        return dict(code=self.code, message=self.message, details=self.details)


class NotOwner(Exception):
    """The page does not perform the show. `body` is the reply for HTTP 409."""
    def __init__(self, body):
        super().__init__(body["error"])
        self.body = body


class Hooks:
    """What the host does for the ledger. prepare, run, its callable and finish may raise Refused."""
    def prepare(self, tool, args):
        """Read files and resolve names. Returns the arguments for the desk and the token of a stored file."""
        return args, None

    def run(self, tool, args, online):
        """A callable if the host executes the command itself. It returns the command's data."""

    def finish(self, command, kind, header, data):
        """Check a picture or write a profile. Returns more data for the command, or None to ask the desk again."""
        return {}

    def status(self, status, include):
        """Complete the reply of studio_status."""
        return status

    def quit(self, finish):
        """End the host. The reply to studio_quit has been sent."""


# Arguments

def short(name):
    return str(name)[:48]


def is_type(value, kind):
    if kind in ("integer", "number"):
        # The comparison also refuses NaN, Infinity and integers that the desk would read as Infinity.
        return (type(value) is int or kind == "number" and type(value) is float) and abs(value) <= sys.float_info.max
    return type(value) is TYPES[kind]


def check(schema, value, tool, path=""):
    """Raise invalid_argument for the first fault of value. Supports the JSON Schema keywords tools.json uses."""
    def bad(text, at=path):
        raise Refused("invalid_argument", f"{at or 'The arguments'} {text}.", dict(path=at))

    kinds = schema["type"] if isinstance(schema["type"], list) else [schema["type"]]
    if not any(is_type(value, kind) for kind in kinds):
        bad("must be " + " or ".join(WORDS[kind] for kind in kinds))
    if "enum" in schema and value not in schema["enum"]:
        bad("must be one of " + ", ".join(map(str, schema["enum"])))
    if type(value) in (int, float):
        if value < schema.get("minimum", value):
            bad(f"is at least {schema['minimum']}")
        if value > schema.get("maximum", value):
            bad(f"is at most {schema['maximum']}")
    elif type(value) in SIZES:
        noun, unit = SIZES[type(value)]
        if isinstance(value, dict):
            check_names(schema, value, tool, path)
        if len(value) < schema.get("min"+noun, 0):
            bad(f"needs at least {schema['min'+noun]} {unit}")
        if len(value) > schema.get("max"+noun, len(value)):
            bad(f"takes at most {schema['max'+noun]} {unit}")
        # In Python a final $ also matches before a trailing newline.
        if isinstance(value, str) and not re.search(re.sub(r"\$$", r"\\Z", schema.get("pattern", "")), value):
            bad("has the wrong form")
    if isinstance(value, list):
        for i, item in enumerate(value):
            check(schema["items"], item, tool, f"{path}[{i}]")
    if isinstance(value, dict):
        for name, item in value.items():
            check(schema.get("properties", {}).get(name) or schema["additionalProperties"], item, tool,
                  f"{path}.{short(name)}" if path else name)


def check_names(schema, value, tool, path):
    known, prefix = schema.get("properties", {}), path and path+"."
    unknown = [] if schema["additionalProperties"] else [name for name in value if name not in known]
    if unknown:
        near = difflib.get_close_matches(short(unknown[0]), known, 1)
        names = [short(name) for name in unknown[:8]]
        raise Refused("invalid_argument", f"unknown argument(s) for {tool}: " + ", ".join(prefix+name for name in names)
                      + (f" (did you mean {prefix}{near[0]}?)" if near else ""),
                      dict(path=path, unknown=names, allowed=sorted(known)))
    for name in schema.get("required", ()):
        if name not in value:
            raise Refused("invalid_argument", f"{prefix}{name} is required.", dict(path=prefix+name))


def keeps(rule, args):
    """Whether args keep one of the tool's rules. rules.arguments in tools.json explains the keys."""
    when = dict(rule.get("when", {}))
    present = when.pop("present", None)
    if present and not any(name in args for name in present):
        return True
    if any(name not in args or args[name] not in values for name, values in when.items()):
        return True
    scope = args.get(rule["within"]) if "within" in rule else args
    if scope is None:
        return True

    def given(key):
        return sum(name in scope for name in rule[key])

    if ("require" in rule and given("require") < len(rule["require"])
            or "forbid" in rule and given("forbid")
            or "only" in rule and scope.keys() - set(rule["only"])
            or "exactlyOne" in rule and given("exactlyOne") != 1
            or "atLeastOne" in rule and not given("atLeastOne")
            or "atMostOne" in rule and given("atMostOne") > 1
            or "anyTrue" in rule and not any(scope.get(name) is True for name in rule["anyTrue"])
            or any(name in scope and scope[name] not in values for name, values in rule.get("among", {}).items())
            or any(len(scope.get(name, ())) > most for name, most in rule.get("maxItemsOf", {}).items())):
        return False
    if "ascending" in rule and rule["ascending"][0] in scope:
        name, field = rule["ascending"]
        times = [row[field] for row in scope[name]]
        if times[0] != rule.get("first", times[0]) or any(a >= b for a, b in zip(times, times[1:])):
            return False
    if "of" in rule and rule["of"][0] in scope:
        name, field = rule["of"]
        return scope[name][-1][field] * scope.get(rule["times"], 1) <= rule["maxTotalMs"]
    return True


def authority(rule, args, status):
    """The class of a call, and whether it would undo what the person did. status is None without a desk."""
    kind = rule.get("cases", {}).get(args.get(rule.get("by")), rule["default"])
    if rule.get("condition") == "audio" and "audio" in args:
        if status is None:
            return "always", False  # Nothing to judge it by. The call ends as desk_offline.
        now, after = status["audio"], {**status["audio"], **args["audio"]}
        before, loudness = (0 if audio["muted"] else audio["volume"] for audio in (now, after))
        if (args.keys() <= {"actor", "audio"} and after["volume"] <= now["volume"] and after["muted"] >= now["muted"]
                and after["monitor"] <= now["monitor"]):
            return "always", False
        if before == 0 < loudness and now["microphones"]:
            kind = "devices"
        louder = after["volume"] > now["volume"] or now["muted"] > after["muted"]
        return kind, now["mutedBy"] == "operator" and louder
    returns = args.get("action") == "return" and status is not None
    return kind, returns and status["actors"][args["actor"]-1]["awayBy"] == "operator"


class Command:
    """One line of the ledger. `args` are the caller's without id, wait and timeoutMs; `sent` are those for the desk."""
    def __init__(self, seq, ident, tool, args, sent, kind, now, blob=None, client=None):
        self.seq, self.id, self.tool, self.args, self.sent, self.kind = seq, ident, tool, args, sent, kind
        self.client = client
        self.actor, self.created, self.blob = args.get("actor"), now, blob
        self.after = args.get("start", {}).get("after")
        # The kind of blob that completes the command. The desk reports only its failure.
        self.blob_kind = ("picture" if tool == "studio_picture" else
                          "profile" if tool == "studio_profile" and args["operation"] == "save" else None)
        self.state, self.code, self.message, self.frame, self.data, self.notes = "queued", None, None, None, {}, []
        self.runner = None    # "desk" or "host" once it took the command
        self.offered = None   # the page that got the command and has not said yet whether it took it
        self.saving = False   # the host writes the file, whatever becomes of the page
        self.told = False     # a reply has shown the state, so later changes become events
        self.tries, self.image = 0, None

    def record(self):
        failure = dict(code=self.code, message=self.message) if self.code else {}
        return dict(id=self.id, seq=self.seq, tool=self.tool, actor=self.actor, state=self.state, **failure,
                    frame=self.frame, data=self.data, notes=self.notes)


class Remote:
    def __init__(self, actor_count, definition, grants=("record",), secrets=(), hooks=None, typed=()):
        """secrets are the random tokens of this host, typed what a person entered: a password or a stream key."""
        if type(actor_count) is not int or actor_count not in (1, 2):
            raise ValueError("Expected one or two actors.")
        self.actor_count, self.hooks = actor_count, hooks or Hooks()
        self.definition = definition
        self.specs = {tool["name"]: tool for tool in definition["tools"] if "hosts" not in tool}
        # Guards everything below. Notified at every change a call can wait for.
        self.changed = threading.Condition()
        self.started = time.monotonic()
        self.closing = self.closed = False    # no new commands; nothing at all
        self.opener = None    # the command that opens the desk of a Studio without a window
        # Desk: `desk` is the id of the page that performs, `seen` its last /control, `status` None when it is offline.
        self.desk = self.kind = self.seen = self.status = self.window_seen = None
        self.sections = {}    # replaced as a whole per section, so hooks may read them without the lock
        self.heard = -1       # newest event number of this page
        # Agent and person
        self.asked = self.acted = None
        self.stdio = self.paused = False
        self.grants, self.wanted, self.destinations = set(grants), {}, {}
        self.secrets, self.typed = frozenset(filter(None, secrets)), frozenset(filter(None, typed))
        self.client = None    # the name of the client on stdio
        self.sessions = OrderedDict()    # and those of the clients on /mcp
        # Ledger and events
        self.seq = self.cursor = 0
        self.commands, self.ids = {}, {}
        self.recent, self.created = deque(maxlen=20), deque(maxlen=120)
        self.events = deque(maxlen=512)
        self.output = threading.Lock()
        self.reads = threading.Semaphore(64)    # studio_wait and studio_picture calls at once

    # For the host

    def tools(self):
        """The definitions as clients see them."""
        public = ("name", "title", "description", "inputSchema", "annotations")
        return [{key: tool[key] for key in public} for tool in self.specs.values()]

    def call(self, tool, args, client=None):
        """Run one tool and wait as it asks. Returns (result, images) or raises Refused."""
        reply = self._begin(tool, args, client)
        return reply() if callable(reply) else reply

    def save_recording(self, seconds):
        """Let the page finish its recording, although new commands are refused already."""
        with self.changed:
            self._tick()
            if self.status is None:
                return
            args = dict(operation="stop")
            command = self._submit("studio_record", args, args, "always", internal=True)
            self._until(lambda: LEVEL[command.state] == 3, time.monotonic() + seconds)

    def agent(self, paused=None, grants=None):
        """What the desk shows of the agent, after a change by the person."""
        if type(paused) not in (bool, type(None)) or grants is not None and (
                not isinstance(grants, (list, tuple)) or any(grant not in GRANTS for grant in grants)):
            raise ValueError("Invalid agent settings.")
        with self.changed:
            self._tick()
            if paused not in (None, self.paused):
                self.paused = paused
                self.event("operator", "paused" if paused else "resumed")
            if grants is not None and set(grants) != self.grants:
                self.grants = set(grants)
                self.event("operator", "grants", " ".join(self._granted()))
                for grant in grants:
                    self.wanted.pop(grant, None)
            return self._agent()

    def arm(self, name, secure, secrets=()):
        """Offer a stream destination to the agent by name."""
        with self.changed:
            self.destinations[name] = dict(name=name, secure=secure)
            self.typed = self.typed.union(filter(None, secrets))

    def ages(self):
        """Seconds since the last agent request, /control of a page in a window, and /control of the owner."""
        with self.changed:
            self._tick()
            now = time.monotonic()
            seen = dict(agent=self.asked, person=self.window_seen, desk=self.seen)
            return {name: None if at is None else now - at for name, at in seen.items()}

    def latest(self):
        """For X-Studio-Commands: the newest command that waits for the desk, 0 if none does."""
        with self.changed:
            return max((command.seq for command in self._waiting()), default=0)

    def browser_ended(self):
        """The page of the managed browser is gone for certain. The next one need not wait for its silence."""
        with self.changed:
            if self.kind == "headless":
                if self.status is not None:
                    self._lose("The browser ended.")
                    self.event("desk", "lost", "The browser ended.")
                self.seen = self.kind = None

    def owns(self, desk):
        with self.changed:
            return desk is not None and desk == self.desk

    def event(self, kind, code, text="", actor=None, id=None):
        with self.changed:
            self.cursor += 1
            ms = int((time.monotonic() - self.started) * 1000)
            self.events.append(dict(cursor=self.cursor, ms=ms, kind=kind, actor=actor, id=id, code=code,
                                    text=self._clean(text)[:400]))
            self.changed.notify_all()

    def scrub(self, text):
        """For text that others wrote: a program, an exception, a page. A stream key can be a plain word such as live,
        and taking that out of the words of the Studio itself would break them and tell the key."""
        return without(text, self.secrets | self.typed)

    def session(self, client):
        """Remember an MCP client on HTTP. Returns the id it sends back with its calls."""
        with self.changed:
            ident = token_hex(16)
            self.sessions[ident] = client
            if len(self.sessions) > 64:
                self.sessions.popitem(last=False)
            return ident

    def close(self):
        with self.changed:
            self.closed = True
            self.changed.notify_all()

    # Desk

    def exchange(self, body):
        """POST /control: take the page's report and return its commands. Raises NotOwner or ValueError."""
        if not isinstance(body, dict) or not re.fullmatch("[0-9a-f]{32}", str(body.get("desk"))):
            raise ValueError("Invalid Studio desk.")
        desk, watch = body["desk"], body.get("watch") is True
        with self.changed:
            self._tick()
            now = time.monotonic()
            if not watch:
                self._check_report(body)
            kind = body.get("kind") if watch else body["status"]["desk"]["kind"]
            if kind == "window":
                self.window_seen = now
            free = self.seen is None or now - self.seen > OWNER_SILENT
            if watch or desk != self.desk and not free and body.get("claim") is not True:
                raise NotOwner(self._not_owner())
            if desk != self.desk or self.status is None:
                self._connect(desk, kind)
            self.seen, self.status = now, body["status"]
            sections = body.get("sections", {})
            self.sections.update((name, sections[name]) for name in SECTIONS if name in sections)
            for command in self._waiting():
                if command.seq <= body["after"]:
                    command.runner = "desk"
                elif command.offered == desk:
                    command.offered = None  # The reply that held it was lost.
            self._review()
            for result in body.get("results", ()):
                self._report(result)
            for event in body.get("events", ()):
                if event["n"] > self.heard:
                    self.heard = event["n"]
                    text = event["text"]
                    self.event(event["kind"], event["code"], self.scrub(text) if event["kind"] == "notice"
                               or event["code"] in ("failed", "lost") else text, event["actor"], event["id"])
            commands = self._waiting()
            for command in commands:
                command.offered = desk
            return dict(commands=[dict(seq=c.seq, id=c.id, tool=c.tool, args=c.sent,
                                       **(dict(blob=c.blob) if c.blob else {})) for c in commands],
                        agent=self._agent())

    def _check_report(self, body):
        """The page has the desk token, so this only finds mistakes."""
        status, after = body.get("status"), body.get("after")
        try:
            ok = (type(after) is int and 0 <= after <= self.seq and OFFLINE.keys() <= status.keys()
                  and "kind" in status["desk"] and [actor["actor"] for actor in status["actors"]]
                  == [*range(1, self.actor_count+1)] and all("awayBy" in actor for actor in status["actors"])
                  and {"volume", "muted", "mutedBy", "microphones", "monitor"} <= status["audio"].keys()
                  and all(type(result["seq"]) is int and result["state"] in LEVEL for result in body.get("results", ()))
                  and all(type(event["n"]) is int and event["kind"] in DESK_EVENTS and isinstance(event["text"], str)
                          and {"code", "actor", "id"} <= event.keys() for event in body.get("events", ())))
        except (AttributeError, KeyError, TypeError):
            ok = False
        if not ok:
            raise ValueError("Invalid Studio status.")

    def _connect(self, desk, kind):
        if desk != self.desk:
            replaced = self.status is not None
            self._lose("Another page performs now.")
            self.desk, self.heard, self.kind, self.sections = desk, -1, kind, {}
            if replaced:
                return self.event("desk", "replaced", "A person performs here now." if kind == "window"
                                  else "Another page performs here now.")
        self.event("desk", "connected", kind or "")

    def _lose(self, message):
        """The page is gone, and with it what it took and did not finish."""
        self.status = None
        for command in list(self.commands.values()):
            if command.runner == "desk" and not command.saving:
                self._set(command, "failed", "desk_offline", message)

    def _not_owner(self):
        age = None if self.seen is None else time.monotonic() - self.seen
        owner = None if age is None or age > OWNER_SILENT else dict(kind=self.kind, ageMs=int(age*1000))
        return dict(error="Another page performs the show." if owner else "No page performs the show.",
                    code="not_owner", owner=owner, agent=self._agent(), status=self.status)

    def _report(self, result):
        command, state = self.commands.get(result["seq"]), result["state"]
        if command is None or command.runner == "host" or command.saving:
            return
        command.runner = "desk"
        code = message = None
        if state in FAILURES:
            code = result.get("code") if result.get("code") in self.definition["codes"] else "internal_error"
            message = str(result.get("message") or "The desk could not do it.")
            if code in UNPLANNED:
                message = self.scrub(message)
        elif command.blob_kind and state != "cancelled":
            return
        data = dict(result.get("data") or {})
        if "replacedBy" in data:
            other = self.ids.get(data["replacedBy"])  # None for what a person did at the desk.
            data["replacedBy"] = (dict(id=other.id, tool=other.tool, client=other.client) if other
                                  else dict(id=None, tool=None, client="operator"))
        notes = [{**note, "text": self.scrub(str(note.get("text", "")))} for note in result.get("notes") or ()]
        self._set(command, state, code, message, result.get("frame"), data, notes)

    def accept(self, header, data):
        """POST /control/blob: a picture, or a profile to save. accepted false: the desk takes the picture again."""
        if not isinstance(header, dict) or type(header.get("seq")) is not int:
            raise ValueError("Invalid Studio file.")
        with self.changed:
            if not self.owns(header.get("desk")):
                raise NotOwner(self._not_owner())
            command, kind = self.commands.get(header["seq"]), header.get("kind")
            if command is None or LEVEL[command.state] == 3 or command.saving:
                return dict(accepted=True)  # Nobody waits for it any more, or it came twice.
            picture = {name: header.get(name) for name in ("frame", "width", "height", "actors")}
            if kind != command.blob_kind or kind == "picture" and None in (*picture.values(), header.get("mimeType")):
                raise ValueError("Invalid Studio file.")
            command.runner, command.saving = "desk", kind == "profile"
        try:
            with self._private():
                more = self.hooks.finish(dict(seq=command.seq, tool=command.tool, args=command.args),
                                         kind, header, data)
        except Refused as exc:
            with self.changed:
                self._set(command, "failed", exc.code, exc.message)
            return dict(accepted=True)
        with self.changed:
            command.saving = False
            if more is None:
                command.tries += 1
                if command.tries < 3:
                    return dict(accepted=False)
                self._set(command, "failed", "not_ready", "The program changed too fast for a picture. Try again.")
            elif kind == "picture":
                command.image = dict(mimeType=header["mimeType"], data=base64.b64encode(data).decode())
                self._set(command, "ended", data={**picture, **more})
            else:
                self._set(command, "ended", frame=header.get("frame"), data=more)
        return dict(accepted=True)

    # Ledger. The caller holds the lock.

    def _tick(self):
        """Apply what silence means: a lost desk and commands that nobody took."""
        if self.status is not None and time.monotonic() - self.seen > DESK_SILENT:
            self._lose("The desk stopped answering.")
            self.event("desk", "lost", f"No answer for {DESK_SILENT} s.")
        self._review()

    def _review(self):
        """End what waited too long or what the person has forbidden since, unless the desk may be executing it."""
        for command in self._waiting():
            if self.status and command.offered == self.desk:
                continue  # Its next /control tells.
            if time.monotonic() - command.created > DESK_SILENT:
                if command.offered:
                    self._set(command, "failed", "desk_offline", "The page that got the command stopped answering. "
                              "It may have started it.")
                else:
                    self._set(command, "expired", "timeout" if self.status else "desk_offline",
                              f"The desk did not take the command within {DESK_SILENT} s. It was not executed.")
                continue
            try:
                self._permit(command.kind)
            except Refused as exc:
                self._set(command, "refused", exc.code, exc.message)

    def _waiting(self):
        return [c for c in self.commands.values() if c.runner is None and c.state == "queued"]

    def _granted(self):
        return [grant for grant in GRANTS if grant in self.grants]

    def _agent(self):
        now = time.monotonic()
        moves = any(actor.get("agent") or actor.get("speaking") for actor in (self.status or OFFLINE)["actors"])
        state = ("paused" if self.paused else
                 "acting" if moves or self.acted is not None and now - self.acted < 3 else
                 "connected" if self.stdio or self.asked is not None and now - self.asked < AGENT_SILENT else "off")
        return dict(state=state, paused=self.paused, grants=self._granted(),
                    wanted=[g for g in GRANTS if now - self.wanted.get(g, -AGENT_SILENT) < AGENT_SILENT],
                    destinations=list(self.destinations.values()),
                    log=[dict(id=c.id, tool=c.tool, actor=c.actor, state=c.state, code=c.code) for c in self.recent])

    def _permit(self, kind, held=None):
        """Raise unless the person allows this class now. `held` says what the call would undo."""
        if kind == "always":
            return
        if self.paused:
            raise Refused("paused_by_operator",
                          "A person paused the agent. Reading, studio_stop, Away, muting and the stops still work.")
        if held:
            raise Refused("held_by_operator", held)
        if kind != "perform" and kind not in self.grants:
            self.wanted[kind] = time.monotonic()
            desk = f"on the desk under Agent ({self.opener} opens it)" if self.opener else "on the desk under Agent"
            raise Refused("grant_required", f"A person must allow {kind} first: {desk}, or at launch with "
                          "--agent-allow.", dict(grant=kind))

    def _find(self, ident):
        if ident not in self.ids:
            raise Refused("not_found", "No command has that id. The Studio keeps the last 256.")
        return self.ids[ident]

    def _need_desk(self):
        if self.status is None:
            raise Refused("desk_offline", "No desk performs now. Wait until studio_status shows connected true.")

    def _room(self):
        if len(self._waiting()) >= 64:
            raise Refused("busy", "64 commands wait for the desk already.")
        if len(self.created) == 120 and time.monotonic() - self.created[0] < 1:
            raise Refused("rate_limited", "At most 120 commands per second. Use studio_motion for fast movement.")

    def _admit(self, tool, args, ident):
        """(command, class): the command that this id made already, or None if a new one may run. Raises Refused."""
        if self.closing or self.closed:
            raise Refused("studio_closing", "The Studio is closing.")
        self._tick()
        known = self.ids.get(ident)
        if known:
            if (known.tool, known.args) != (tool, args):
                raise Refused("id_conflict", "This id belongs to another command. Use a new one.")
            return known, known.kind
        kind, held = authority(self.specs[tool]["authority"], args, self.status)
        self._permit(kind, held and ("A person muted the sound. Leave it to them." if "audio" in args else
                                     "A person chose Away. Leave it to them."))
        after = args.get("start", {}).get("after")
        if after and self._find(after).runner == "host" and LEVEL[self.ids[after].state] < 3:
            raise Refused("not_ready", "The host still runs the command in start.after. Use studio_wait first.")
        if (tool, args.get("operation")) not in HOSTED:
            self._need_desk()
        if kind != "always":  # studio_stop must get through what a runaway loop sent.
            self._room()
        return None, kind

    def _submit(self, tool, args, sent, kind, ident=None, blob=None, internal=False, client=None):
        now = time.monotonic()
        self.seq += 1
        if not internal and ident is None:
            ident = f"c{self.seq}"
            while ident in self.ids:
                ident += "_"
        command = self.commands[self.seq] = Command(self.seq, ident, tool, args, sent, kind, now, blob, client)
        self.created.append(now)
        if not internal:
            self.ids[ident], self.acted = command, now
            self.recent.append(command)
            if len(self.commands) > 256:
                oldest = next((c for c in self.commands.values() if LEVEL[c.state] == 3), None)
                oldest = oldest or next(iter(self.commands.values()))
                del self.commands[oldest.seq]
                self.ids.pop(oldest.id, None)
            self._follow_dependency(command)
        return command

    def _follow_dependency(self, command):
        """End a command that must not start because of what became of the one in start.after."""
        before = self.ids.get(command.after)
        if before and before.code:
            self._set(command, "refused", "dependency_failed", "The command in start.after did not succeed.")
        elif before and before.state == "cancelled":
            self._set(command, "cancelled")

    def _set(self, command, state, code=None, message=None, frame=None, data=None, notes=()):
        """Move a command on. A report that does not lead further changes nothing, so repeats are harmless."""
        if LEVEL[state] <= LEVEL[command.state]:
            return
        command.state, command.code, command.message = state, code, message
        command.frame = frame if command.frame is None else command.frame
        command.data, command.notes = {**command.data, **(data or {})}, [*command.notes, *notes]
        if command.id and command.told:
            self.event("command", state, command.tool, command.actor, command.id)
        if LEVEL[state] == 3 and command.id:
            for other in self._waiting():
                if other.after == command.id:
                    self._follow_dependency(other)
        if state == "ended" and command.tool == "studio_quit":
            self.closing = True
            # The reply goes out first.
            timer = threading.Timer(.25, self.hooks.quit, [command.args.get("finish", True)])
            timer.daemon = True
            timer.start()
        self.changed.notify_all()

    def _until(self, done, deadline):
        """Wait for done(). False at the deadline."""
        while True:
            self._tick()
            if done():
                return True
            if self.closed:
                raise Refused("studio_closing", "The Studio is closing.")
            left = deadline - time.monotonic()
            if left <= 0:
                return False
            # Silence makes no notification, so look again.
            self.changed.wait(min(left, .25))

    # Calls

    @contextmanager
    def _private(self):
        """Keep secrets out of refusals, and turn a fault of the host into one."""
        try:
            yield
        except Refused as exc:
            if exc.code in UNPLANNED:
                exc.message = self.scrub(exc.message)
            exc.message, exc.details, exc.record = map(self._clean, (exc.message, exc.details, exc.record))
            raise
        except Exception:
            sys.stderr.write(self.scrub(traceback.format_exc()))
            raise Refused("internal_error", "The Studio failed. Its error output has the reason.") from None

    def _clean(self, value):
        """Take the tokens of this host out. They are random, so no word of the Studio contains one."""
        if isinstance(value, str):
            return without(value, self.secrets)
        if isinstance(value, dict):
            return {key: self._clean(item) for key, item in value.items()}
        return [self._clean(item) for item in value] if isinstance(value, (list, tuple)) else value

    def _begin(self, tool, args, client=None):
        """Accept a call in order. Returns (result, images), or a function that waits for them."""
        def reply(result, images):
            shown = self._clean(result)
            if tool == "studio_status" and "output" in result:
                shown["output"] = result["output"]  # The one place for the output token.
            return shown, images

        def finish():
            try:
                with self._private():
                    return reply(*pending())
            finally:
                if tool in reads:
                    self.reads.release()

        with self._private():
            self.asked = time.monotonic()
            spec = self.specs.get(tool) if isinstance(tool, str) else None
            if spec is None:
                raise Refused("unknown_tool", f"unknown tool: {short(tool)}")
            check(spec["inputSchema"], args, tool)
            for rule in spec.get("rules", ()):
                if not keeps(rule, args):
                    raise Refused("invalid_argument", rule["text"], dict(path=rule.get("within", "")))
            if args.get("actor", 1) > self.actor_count:
                raise Refused("unknown_actor", "This Studio has one performer.")
            reads = dict(studio_status=self._status, studio_wait=self._wait, studio_picture=self._picture)
            pending = reads[tool](args) if tool in reads else self._act(tool, args, client)
            if not callable(pending):
                return reply(*pending)
            if tool in reads and not self.reads.acquire(blocking=False):
                raise Refused("busy", "64 calls of studio_wait and studio_picture run already.")
            return finish

    def _timeout(self, tool, args):
        limits = self.definition["rules"]["defaults"]["timeoutMs"]
        default = limits[tool] if tool in limits else limits[args.get("wait", "applied")]
        return args.get("timeoutMs", default) / 1000

    def _act(self, tool, call, client):
        args, ident = {key: value for key, value in call.items() if key not in ENVELOPE}, call.get("id")
        try:
            with self.changed:
                command, _ = self._admit(tool, args, ident)
            if not command:
                command = self._start(tool, args, ident, client)
        except Refused as exc:
            refusal = Command(0, ident, tool, args, None, None, 0)
            refusal.state, refusal.code = "refused", exc.code
            with self.changed:
                self.recent.append(refusal)
            raise
        deadline = time.monotonic() + self._timeout(tool, call)

        def outcome():
            with self.changed:
                self._until(lambda: LEVEL[command.state] >= LEVEL[call.get("wait", "applied")], deadline)
                command.told = True
                record = command.record()
            if command.code:
                raise Refused(record["code"], record["message"], record=record)
            return record, []
        return outcome() if call.get("wait") == "none" else outcome

    def _start(self, tool, args, ident, client):
        sent, blob = self.hooks.prepare(tool, args)
        job = self.hooks.run(tool, sent, self.status is not None)
        with self.changed:
            # Another call or the person can have come in between.
            command, kind = self._admit(tool, args, ident)
            if command:
                return command
            if not job:
                self._need_desk()
            command = self._submit(tool, args, sent, kind, ident, blob, client=client)
            if job:
                command.runner = "host"
                threading.Thread(target=self._run, args=(command, job), daemon=True).start()
            return command

    def _run(self, command, job):
        thing = "recording" if command.tool == "studio_record" else "stream"
        notes = [dict(code="ended_by_host", text=f"The desk was offline. The host ended the {thing}.")
                 ] if command.args.get("operation") == "stop" else []
        try:
            with self._private():
                data = job()
        except Refused as exc:
            with self.changed:
                return self._set(command, "failed", exc.code, exc.message)
        with self.changed:
            self._set(command, "ended", data=data, notes=notes)

    def _status(self, args):
        include = args.get("include", [])
        with self.changed:
            self._tick()
            now, status = time.monotonic(), deepcopy(self.status or OFFLINE)
            result = dict(status, connected=self.status is not None, desk=dict(status["desk"], restarts=0),
                          ageMs=None if self.seen is None else int((now - self.seen) * 1000), cursor=self.cursor,
                          agent=dict(paused=self.paused, grants=self._granted(),
                                     destinations=list(self.destinations.values())))
            sections = self.sections if self.status else {}
            result.update((name, deepcopy(sections.get(name))) for name in SECTIONS if name in include)
            if "log" in include:
                result["log"] = [dict(c.record(), ageMs=int((now - c.created) * 1000))
                                 for c in list(self.ids.values())[-50:]]
        for record in result.get("log", ()):
            if record["tool"] == "studio_guest":  # An invitation shows network addresses.
                record["data"] = {key: value for key, value in record["data"].items() if key != "code"}
        result.update(self.hooks.status(result, include))
        for part in (result.get(name) for name in ("record", "broadcast", "camera")):
            if part and part.get("error"):
                part["error"] = self.scrub(part["error"])
        if "actor" in args:
            def one(part):
                return {**part, "actors": [actor for actor in part["actors"] if actor["actor"] == args["actor"]]}
            result = {name: one(part) if isinstance(part, dict) and "actors" in part else part
                      for name, part in one(result).items()}
        return result, []

    def _wait(self, args):
        ids, kinds, deadline = args.get("ids"), args.get("kinds"), time.monotonic() + self._timeout("studio_wait", args)
        with self.changed:
            commands = [self._find(ident) for ident in ids or ()]
            since = args.get("after", self.cursor)
            foreign = since > self.cursor  # A cursor of an earlier Studio.
        level = LEVEL[args.get("until", "settled")]

        def news():
            return [e for e in self.events if (foreign or e["cursor"] > since) and (not kinds or e["kind"] in kinds)]

        def reached():
            return all(LEVEL[command.state] >= level for command in commands) if ids else bool(news())

        def outcome():
            with self.changed:
                done = self._until(reached, deadline)
                missed = foreign or since < self.cursor - len(self.events)
                return dict(cursor=self.cursor, missed=missed, timedOut=not done,
                            commands=[command.record() for command in commands],
                            events=news() if not ids or "after" in args or kinds else []), []
        return outcome

    def _picture(self, args):
        deadline = time.monotonic() + self._timeout("studio_picture", args)
        with self.changed:
            before = self._find(args["after"]) if "after" in args else None
        sent = dict(width=args.get("width", 640), format=args.get("format", "jpeg"), values=args.get("values", False),
                    **(dict(afterFrame=args["afterFrame"]) if "afterFrame" in args else {}))

        def outcome():
            with self.changed:
                if before and not self._until(lambda: LEVEL[before.state] >= 2, deadline):
                    raise Refused("timeout", "The command in after did not settle in time.")
                if before and before.code:
                    raise Refused("dependency_failed", "The command in after did not succeed.")
                self._tick()
                self._need_desk()
                self._room()
                command = self._submit("studio_picture", args, sent, "always", internal=True)
                try:
                    done = self._until(lambda: LEVEL[command.state] == 3, deadline)
                finally:
                    self.commands.pop(command.seq, None)
            if not done:
                raise Refused("timeout", "The desk sent no picture in time.")
            if command.state != "ended":
                raise Refused(command.code or "cancelled", command.message or "The desk cancelled the picture.")
            return command.data, [command.image]
        return outcome

    # MCP

    def request(self, rpc, client=None):
        """Answer one JSON-RPC message, or None for a notification. Can wait."""
        reply = self._answer(rpc, client)
        return reply() if callable(reply) else reply

    def _answer(self, rpc, client):
        """The reply, or a function that waits for it."""
        def reply(result):
            return dict(jsonrpc="2.0", id=rpc["id"], result=result)

        def run(step, *args):
            """The reply of a tool call, or a function for it if the call has to wait."""
            try:
                done = step(*args)
            except Refused as exc:
                return reply(dict(isError=True, structuredContent=dict(error=exc.error()),
                                  content=[dict(type="text", text=f"{exc.code}: {exc.message}")]))
            if callable(done):
                return lambda: run(done)
            result, images = done
            text = dict(type="text", text=json.dumps(result, ensure_ascii=False))
            return reply(dict(isError=False, structuredContent=result,
                              content=[*(dict(type="image", **image) for image in images), text]))

        if (not isinstance(rpc, dict) or rpc.get("jsonrpc") != "2.0" or not isinstance(rpc.get("method"), str)
                or "id" in rpc and type(rpc["id"]) not in (str, int)):
            return rpc_error(-32600, "Invalid request.")
        if "id" not in rpc:
            return None
        method, params = rpc["method"], rpc.get("params", {})
        self.asked = time.monotonic()
        if not isinstance(params, dict):
            return rpc_error(-32602, "Invalid parameters.", rpc["id"])
        if method == "initialize":
            asked = params.get("protocolVersion")
            return reply(dict(protocolVersion=asked if asked in PROTOCOLS else PROTOCOLS[-1],
                              capabilities=dict(tools={}),
                              serverInfo=dict(name="soul2d-studio", version=self.definition["version"]),
                              instructions=self.definition["instructions"]))
        if method == "ping":
            return reply({})
        if method == "tools/list":
            return reply(dict(tools=self.tools()))
        if method != "tools/call":
            return rpc_error(-32601, "Method not found.", rpc["id"])
        return run(self._begin, params.get("name"), params.get("arguments", {}), client)

    def serve(self, on_eof, initial=b""):
        """MCP on stdin and stdout. Calls start in order; one that waits does not hold up the next."""
        # Use raw descriptors so a daemon blocked on a pipe cannot hold a buffered stream lock at exit.
        chunk, pending, oversized, waits = initial, b"", False, set()
        self.stdio = True
        try:
            while True:
                lines = (pending + chunk).split(b"\n")
                pending = lines.pop()
                for line in lines:
                    if oversized or len(line) > MAX_LINE:
                        reply = rpc_error(-32700, "Request too large.")
                        oversized = False
                    elif line.strip():
                        try:
                            rpc = json.loads(line.decode("utf-8"))
                            self.client = client_name(rpc) or self.client
                            reply = self._answer(rpc, self.client)
                        except (ValueError, RecursionError):
                            reply = rpc_error(-32700, "Invalid JSON.")
                    else:
                        continue
                    if callable(reply):
                        waits = {thread for thread in waits if thread.is_alive()}
                        thread = threading.Thread(target=self._write_later, args=(reply,), daemon=True)
                        thread.start()
                        waits.add(thread)
                    elif reply is not None:
                        self._write(reply)
                if oversized or len(pending) > MAX_LINE:
                    oversized, pending = True, b""
                chunk = os.read(sys.stdin.fileno(), 65536)
                if not chunk:
                    break
        except OSError:
            pass
        finally:
            # A client that pipes its calls in and closes stdin still reads the replies.
            deadline = time.monotonic() + 2
            for thread in waits:
                thread.join(max(0, deadline - time.monotonic()))
            self.stdio = False
            on_eof()

    def _write(self, reply):
        data = memoryview(json.dumps(reply).encode() + b"\n")
        with self.output:
            while data:
                data = data[os.write(1, data):]

    def _write_later(self, reply):
        try:
            self._write(reply())
        except OSError:
            pass  # The client is gone. The reader sees the end of stdin.


def without(text, secrets):
    longest_first = sorted(secrets, key=len, reverse=True)
    return re.sub("|".join(map(re.escape, longest_first)), "[private]", text) if secrets else text


def client_name(rpc):
    """What a client calls itself in initialize, or None for every other message."""
    try:
        return short(rpc["params"]["clientInfo"]["name"]) if rpc["method"] == "initialize" else None
    except (KeyError, TypeError):
        return None


def rpc_error(code, message, request_id=None):
    return dict(jsonrpc="2.0", id=request_id, error=dict(code=code, message=message))
