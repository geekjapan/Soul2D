"""The call graph of the operations in rust/src, shared by gen-edit-ops.py and gen-op-arguments.py.

The graph holds the methods of the `impl Session` blocks and the free functions that take a session, with an edge
for each call made on the session (`self.x(`, `session.x(`) or with it (`x(self`). `request_reads` follows the
request value instead, through every function it is passed to.
"""
import json
import re
from functools import cache
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SRC = ROOT / "rust/src"
LIB = SRC / "lib.rs"
ALIASES = SRC / "mcp_aliases.rs"
MANIFEST = ROOT / "doc/commands.manifest.json"
FN = re.compile(r"\bfn\s+([A-Za-z_][A-Za-z0-9_]*)\s*[<(]")
ARM_START = re.compile(r'^\s*(?:\|\s*)?"[a-z0-9_.]+"')
OP_LITERAL = re.compile(r'"([a-z0-9_.]+)"')
KEYWORDS = {"if", "match", "while", "for", "return", "Some", "Ok", "Err", "json", "format", "vec", "let", "fn", "move"}


TOKEN = re.compile(r"""//[^\n]*|/\*.*?\*/|(?<!\w)r(?P<hashes>\#*)".*?"(?P=hashes)|"(?:[^"\\]|\\.)*"|'(?:\\[^']+|\\'|[^\\'])'""", re.S)


def strip_comments(text, strings=False):
    """Comments and, unless `strings`, the contents of string, raw-string and char literals replaced by spaces (length
    kept), so braces inside them do not count. A lifetime (`'a`) is not a char literal."""
    def blank(match):
        token = match.group(0)
        if token[0] == "/":
            return " " * len(token)
        if strings:
            return token
        quote = "'" if token[0] == "'" else '"'
        return quote + " " * (len(token) - 2) + quote
    return TOKEN.sub(blank, text)


def brace_block(text, open_brace):
    """The text between the brace at `open_brace` and its match, exclusive."""
    depth = 0
    for i in range(open_brace, len(text)):
        if text[i] == "{":
            depth += 1
        elif text[i] == "}":
            depth -= 1
            if depth == 0:
                return text[open_brace + 1:i]
    return text[open_brace + 1:]


def functions(text):
    """Every `fn` of `text` as (name, signature, body)."""
    for match in FN.finditer(text):
        open_brace = text.find("{", match.end())
        if open_brace < 0:
            continue
        signature = text[match.end():open_brace]
        depth = 0
        declaration = False
        for c in signature:  # a `;` outside parentheses and brackets ends a declaration without a body
            depth += c in "(["
            depth -= c in ")]"
            if c == ";" and depth == 0:
                declaration = True
                break
        if declaration:
            continue
        yield match.group(1), signature, brace_block(text, open_brace)


SESSION_IMPL = re.compile(r"^impl\s+(?:crate::)?Session\s*\{", re.M)
SESSION_PARAM = re.compile(r"\b([a-z_][a-z0-9_]*)\s*:\s*&(?:mut\s+)?(?:crate::)?Session\b")


def edges(body, receiver):
    """Function names `body` calls on the session held in `receiver` (`self` or a parameter name), or with it."""
    found = set(re.findall(rf"\b{receiver}\.([a-z_][A-Za-z0-9_]*)\s*\(", body))
    if receiver == "self":
        found |= set(re.findall(r"\bSelf::([a-z_][A-Za-z0-9_]*)\s*\(", body))
    found |= set(re.findall(rf"\b([a-z_][A-Za-z0-9_]*)\s*\(\s*(?:&mut\s+)?{receiver}\b", body))
    return found - KEYWORDS


def call_graph():
    """Session methods (from `impl Session` blocks) and free functions that take a session, by name, and the names
    among them that take the session as `&mut`."""
    graph = {}
    mutators = set()
    for path in sorted(SRC.glob("*.rs")):
        if path.name.startswith("editor_") or path.name == "window_shell.rs":
            continue  # the egui editor calls the session; it holds no operation
        text = strip_comments(path.read_text())
        for match in SESSION_IMPL.finditer(text):
            block = brace_block(text, text.index("{", match.start()))
            for name, signature, body in functions(block):
                graph.setdefault(name, set()).update(edges(body, "self"))
                if re.search(r"&\s*mut\s+self\b", signature.split(")")[0]):
                    mutators.add(name)
        for name, signature, body in functions(text):
            param = SESSION_PARAM.search(signature)
            if param:
                graph.setdefault(name, set()).update(edges(body, param.group(1)))
                if "&mut" in param.group(0):
                    mutators.add(name)
    for entry in ("handle_inner", "handle_request", "handle_prepared_request", "handle_mcp", "handle_mcp_guarded"):
        graph.pop(entry, None)  # re-entry through the dispatcher would make every operation reach every sink
    return graph, mutators


def dispatch_arms():
    """Operation name to (the function names its arm calls, the arm's text), from the `match op` of `handle_inner`."""
    text = re.sub(r"//[^\n]*", "", LIB.read_text())
    start = text.index("let result = match op {")
    body_start = text.index("{", start)
    body = brace_block(text, body_start)
    arms = {}
    current = None
    for line in body.splitlines():
        if ARM_START.match(line) and not line.lstrip().startswith("_ =>"):
            pattern, sep, rest = line.partition("=>")
            ops = OP_LITERAL.findall(pattern) if sep else OP_LITERAL.findall(line)
            if not line.lstrip().startswith("|"):
                current = []  # a continuation line (`| "op"`) extends the arm the previous line opened
            current.extend(ops)
            for op in current:
                arms.setdefault(op, (set(), ""))
            if sep:
                for op in current:
                    arms[op] = (arms[op][0] | edges(rest, "self"), arms[op][1] + rest + "\n")
            continue
        if current is not None:
            for op in current:
                arms[op] = (arms[op][0] | edges(line, "self"), arms[op][1] + line + "\n")
    return arms


DOTTED = re.compile(r'"([a-z][a-z0-9_]*(?:\.[a-z0-9_]+)+|undo|redo)"')
ALIAS_ARM = re.compile(r'^        (?:"[A-Za-z0-9_]+"(?:\s*\|\s*"[A-Za-z0-9_]+")*|[a-z_]+ if .*|_) =>', re.M)
# Arms of `tool_request` that pick their tools with a predicate on the name; the tools each one covers.
PREDICATE_PREFIX = {
    "inspector_transform_component": "Inspector_Apply_",
    "inspector_node_property": "Inspector_Apply_",
    "inspector_physics_key": "Inspector_Apply_",
}


def arm_ops(body, tools, found):
    """Adds to `found` the dotted operations each arm of a `match name` body names, for the tools its pattern covers."""
    arms = list(ALIAS_ARM.finditer(body))
    for index, arm in enumerate(arms):
        header = arm.group(0)
        tail = body[arm.end():arms[index + 1].start() if index + 1 < len(arms) else len(body)]
        ops = set(DOTTED.findall(tail))
        names = set(re.findall(r'"([A-Za-z0-9_]+)"', header))
        for prefix in re.findall(r'starts_with\("([A-Za-z0-9_]+)"\)', header):
            names |= {tool for tool in tools if tool.startswith(prefix)}
        for predicate, prefix in PREDICATE_PREFIX.items():
            if predicate in header:
                names |= {tool for tool in tools if tool.startswith(prefix) and tool not in found}
        for name in names & tools:
            found.setdefault(name, set()).update(ops)


def alias_ops(tools):
    """Tool id to the operations `mcp::tool_request` (rust/src/mcp.rs) or `mcp_aliases::request` sends it to. A D
    alias of `SIBLING_TOOLS` takes its sibling's operations: the arm that serves several siblings picks the
    operation by name, which the text of the arm cannot show."""
    found = {}
    aliases = re.sub(r"//[^\n]*", "", ALIASES.read_text())
    for alias, op in re.findall(r'\("([A-Za-z0-9_]+)",\s*"([a-z0-9_.]+)"\)', aliases):
        if alias in tools:
            found.setdefault(alias, set()).add(op)
    arm_ops(brace_block(aliases, aliases.index("Some(match name {") + len("Some(match name ")), tools, found)
    text = re.sub(r"//[^\n]*", "", (SRC / "mcp.rs").read_text())
    start = text.index("fn tool_request(")
    arm_ops(brace_block(text, text.index("let op = match name {", start) + len("let op = match name ")), tools, found)
    table_start = text.index("const SIBLING_TOOLS")
    table = text[table_start:text.index("];", table_start)]
    by_tool = {op.replace(".", "_"): op for op in dispatch_arms()}
    for sibling, alias in re.findall(r'\("([a-z0-9_]+)",\s*"([A-Za-z0-9_]+)",\s*&\[', table):
        if alias in tools and sibling in by_tool:
            found[alias] = {by_tool[sibling]}
    return found


# ---------------------------------------------------------------------------------------- arguments an operation reads

STRING = re.compile(r'"((?:[^"\\]|\\.)*)"')
CALL = re.compile(r"(?<![\w!])((?:[A-Za-z_]\w*::)*[a-z_]\w*)\s*(?:::<[^()]*>)?\(")
MATCH = re.compile(r"\bmatch\s+([^{};]+?)\s*\{")
OBJECT_STEP = r"(?:\s*\.(?:as_object|as_object_mut|as_ref|clone|cloned|to_owned|unwrap_or_default|ok_or|ok_or_else|unwrap|expect)\((?:[^()]|\([^()]*\))*\)|\s*\?)*"
READ = r"\s*(\[|\.\s*(?:get|get_mut|contains_key|remove)\s*\()\s*"


def closing(text, start):
    """Index of the bracket that closes the one at `start`, in text without string contents."""
    pairs = {"(": ")", "[": "]", "{": "}"}
    stack = []
    for i in range(start, len(text)):
        if text[i] in pairs:
            stack.append(pairs[text[i]])
        elif stack and text[i] == stack[-1]:
            stack.pop()
            if not stack:
                return i
    return len(text)


def pieces(text, start, end):
    """The top-level comma-separated parts of `text[start:end]` as (start, end)."""
    parts = []
    depth = angle = 0
    begin = start
    skip = -1
    for i in range(start, end):
        c = text[i]
        if i <= skip:
            continue
        if c == "|" and not text[begin:i].replace("move", "").strip():  # the parameters of a closure
            skip = text.find("|", i + 1)
            continue
        depth += c in "([{"
        depth -= c in ")]}"
        if c == "<" and text[i - 1:i] in (":", "&", "") or c == "<" and text[i - 1:i].isalnum() and text[i - 1:i] != " ":
            angle += 1
        elif c == ">" and text[i - 1] not in "-=" and angle:
            angle -= 1
        if c == "," and depth == 0 and angle == 0:
            parts.append((begin, i))
            begin = i + 1
    if text[begin:end].strip():
        parts.append((begin, end))
    return parts


class Function:
    def __init__(self, path, name, raw, code, owner=None):
        self.path, self.name, self.raw, self.code, self.owner = path, name, raw, code, owner
        self.params, self.types, self.returns = [], [], ""


class Sources:
    """Every function and string constant of the library, for following a request value through it."""

    def __init__(self):
        self.functions = {}
        self.constants = {}
        self.structs = {}
        self.selectors = set(dispatch_arms()) | set(module_ops()) | {tool["id"] for tool in json.loads(MANIFEST.read_text())["commands"]}
        for path in sorted(SRC.glob("*.rs")) + sorted(SRC.glob("*/*.rs")):
            if path.name.startswith("editor_") and path.name != "editor_controller.rs" or path.name.endswith("_tests.rs"):
                continue
            text = path.read_text()
            raw, code = strip_comments(text, strings=True), strip_comments(text)
            for match in re.finditer(r"#\[cfg\(test\)\]\s*mod \w+ \{", code):
                stop = closing(code, match.end() - 1)
                raw = raw[:match.start()] + " " * (stop - match.start()) + raw[stop:]
                code = code[:match.start()] + " " * (stop - match.start()) + code[stop:]
            owners = [(match.end(), closing(code, match.end() - 1), match.group(1))
                      for match in re.finditer(r"^impl\b[^{;]*?\b(\w+)(?:<[^{]*>)?\s*\{", code, re.M)]
            for match in FN.finditer(code):
                start = match.end() - 1
                owner = next((name for a, b, name in owners if a <= start < b), None)
                if code[start] == "<":
                    depth = 0
                    while True:
                        depth += code[start] == "<"
                        depth -= code[start] == ">" and code[start - 1] != "-"
                        start += 1
                        if depth == 0:
                            break
                    start = code.index("(", start)
                end = closing(code, start)
                brace, semicolon = code.find("{", end), code.find(";", end)
                if brace < 0 or 0 <= semicolon < brace and "[" not in code[end:semicolon]:
                    continue
                stop = closing(code, brace)
                function = Function(path, match.group(1), raw[brace + 1:stop], code[brace + 1:stop], owner)
                function.returns = code[end + 1:brace]
                for a, b in pieces(code, start + 1, end):
                    name, colon, kind = code[a:b].partition(":")
                    function.params.append(name.replace("mut ", "").strip(" &\n") if colon else "self")
                    function.types.append(kind.strip())
                self.functions.setdefault(function.name, []).append(function)
            for match in re.finditer(r"\b(?:const|static)\s+([A-Z][A-Z0-9_]*)\s*:[^=;]*(?:;[^=;]*)?=", code):
                self.constants.setdefault(match.group(1), STRING.findall(raw[match.end():statement_end(code, match.end())]))
            for match in re.finditer(r"\bstruct\s+(\w+)\s*\{", code):
                body = raw[match.end():closing(code, match.end() - 1)]
                fields = re.findall(r'(?:rename\s*=\s*"(\w+)"[^\n]*\n\s*)?(?:pub(?:\([a-z]+\))?\s+)?\b([a-z_]\w*)\s*:\s', body)
                camel = 'rename_all = "camelCase"' in raw[max(0, match.start() - 200):match.start()]
                self.structs[path, match.group(1)] = [
                    given or (re.sub(r"_(\w)", lambda m: m.group(1).upper(), name) if camel else name) for given, name in fields]

    def resolve(self, path, caller):
        """The functions a call written `path` in `caller` may mean."""
        *module, name = path.split("::")
        found = self.functions.get(name, [])
        if module and module[-1] not in ("Self", "self", "super", "crate"):
            if module[-1][0].isupper():
                return [f for f in found if f.owner == module[-1]]
            named = [f for f in found if f.path.stem == module[-1]]
            return named or [f for f in found if f.path.parent.name == module[-1]]
        same = [f for f in found if f.path == caller.path]
        return same or found


def statement_end(code, start):
    """Index of the `;` that ends the statement holding `start`, or of the `{` of its `else` or block."""
    depth = 0
    for i in range(start, len(code)):
        depth += code[i] in "([{"
        depth -= code[i] in ")]}"
        if depth < 0 or code[i] == ";" and depth == 0:
            return i
    return len(code)


class Reads:
    """The keys one operation or tool reads from its request: `keys` maps each to where, `unresolved` lists reads
    whose key the scan cannot tell."""

    def __init__(self, sources, selector):
        self.sources, self.selector = sources, selector
        self.keys, self.unresolved, self.memo = {}, set(), {}

    def prune(self, function):
        """The function with the arms of a `match` on operation or tool names blanked where they are not `selector`."""
        raw, code = function.raw, function.code
        for match in MATCH.finditer(code):
            if code[match.end() - 1] != "{":  # in an arm that is already blanked
                continue
            end = closing(code, match.end() - 1)
            arms, taken = [], False
            i = match.end()
            while i < end:
                arrow = code.find("=>", i, end)
                if arrow < 0:
                    break
                body = arrow + 2
                while body < end and code[body].isspace():
                    body += 1
                stop = closing(code, body) + 1 if code[body] == "{" else body
                while stop < end and code[stop] != ",":
                    stop = closing(code, stop) + 1 if code[stop] in "([{" else stop + 1
                    if code[body] == "{" and stop <= end and code[stop:stop + 1] not in (",", ".", "?"):
                        break
                pattern = raw[i:arrow]
                arms.append((pattern, i, stop))
                i = stop + (code[stop:stop + 1] == ",")
            literal = [set(STRING.findall(p)) for p, _, _ in arms]
            if not set().union(*literal) & self.sources.selectors:
                continue
            for (pattern, begin, stop), names in zip(arms, literal):
                starts = re.findall(r'starts_with\("([^"]*)"\)', pattern)
                if self.selector in names or any(self.selector.startswith(p) for p in starts) and not taken:
                    keep = taken = True
                elif names and not starts or any(predicate in pattern and not self.selector.startswith(prefix)
                                                 for predicate, prefix in PREDICATE_PREFIX.items()):
                    keep = False
                else:
                    keep = not names and not taken
                if not keep:
                    raw = raw[:begin] + " " * (stop - begin) + raw[stop:]
                    code = code[:begin] + " " * (stop - begin) + code[stop:]
        return raw, code

    def function(self, function, tainted):
        """Follows the request in the parameters `tainted` and returns the parameters the function uses as keys."""
        memo = (function.path, function.name, function.code[:80], frozenset(tainted))
        if memo in self.memo:
            return self.memo[memo]
        self.memo[memo] = set()
        self.memo[memo] = self.body(function, {function.params[i] for i in tainted})
        return self.memo[memo]

    def body(self, function, names):
        raw, code = self.prune(function)
        names = set(names)
        while True:
            union = "|".join(map(re.escape, sorted(names)))
            grown = set(names)
            for match in re.finditer(
                    rf"\b(?:let|if let|while let)\s+(?:(?:Some|Ok)\s*\()?\s*(?:mut\s+)?([a-z_]\w*)\)?\s*(?::[^=;]+)?=\s*(?:&\s*)?(?:mut\s+)?(?:{union})\b{OBJECT_STEP}\s*(?:;|else\b|\{{)", code):
                grown.add(match.group(1))
            # `let map = object(request, ..)?`, a helper that checks the request and hands its object back.
            for match in re.finditer(rf"\blet\s+(?:mut\s+)?([a-z_]\w*)\s*=\s*((?:\w+::)*[a-z_]\w*)\(\s*(?:&\s*)?(?:{union})\s*[,)]", code):
                if any(re.search(r"&(?:'\w+ )?Map<", f.returns) for f in self.sources.resolve(match.group(2), function)):
                    grown.add(match.group(1))
            if grown == names:
                break
            names = grown
        key_params = set()
        where = f"{function.path.name}:{function.name}"
        for match in re.finditer(rf"(?<![\w.])(?:{union})\b{OBJECT_STEP}{READ}", code):
            end = closing(code, match.start(1) if match.group(1) == "[" else match.end(1) - 1)
            if match.group(1) == "[" and re.match(r"\s*=[^=]", code[end + 1:]):
                continue
            self.key(function, raw, code, raw[match.end():end], match.start(), key_params, where)
        for match in re.finditer(rf"\bin\s+(?:&\s*)?(?:{union})\b{OBJECT_STEP}\s*\{{", code):
            block = raw[match.end():closing(code, match.end() - 1)]
            for pattern in re.findall(r'((?:"\w+"\s*\|\s*)*"\w+")\s*(?:if [^=]*)?=>', block):
                for key in STRING.findall(pattern):
                    self.keys.setdefault(key, where)
        for match in re.finditer(rf":\s*(\w+)\s*=\s*serde_json::from_value\((?:{union})\.clone\(\)\)", code):
            for key in self.sources.structs.get((function.path, match.group(1)), []):
                self.keys.setdefault(key, where)
        for match in CALL.finditer(code):
            if match.group(1) in KEYWORDS | {"get", "contains_key", "remove", "from_value"} | set(function.params):
                continue
            opening = match.end() - 1
            args = pieces(code, opening + 1, closing(code, opening))
            texts = [code[a:b].strip() for a, b in args]
            held = [i for i, text in enumerate(texts) if re.fullmatch(rf"(?:&\s*)?(?:mut\s+)?(?:{union})(?:\.clone\(\))?", text)]
            if not held:
                continue
            for callee in self.sources.resolve(match.group(1), function):
                method = callee.params[:1] == ["self"]
                shift = 1 if method and code[match.start() - 1:match.start()] == "." else 0
                positions = [i + shift for i in held if i + shift < len(callee.params)]
                if len(callee.params) != len(args) + shift or not positions:
                    continue
                for index in self.function(callee, positions):
                    a, b = args[index - shift]
                    self.key(function, raw, code, raw[a:b], match.start(), key_params, f"{where} -> {callee.name}")
            for text in texts:  # a function handed on together with the request (`op_authoring_edit(request, module::set)`)
                if re.fullmatch(r"(?:\w+::)*[a-z_]\w*", text) and text not in names:
                    for callee in self.sources.resolve(text, function) if "::" in text else []:
                        self.function(callee, [i for i, kind in enumerate(callee.types)
                                               if callee.params[i] in ("request", "args", "arguments", "options")])
        return key_params

    def key(self, function, raw, code, text, at, key_params, where):
        """Records the key an index expression names: a literal, a constant, or a variable traced to its literals."""
        text = text.strip().lstrip("&*").strip()
        if text.startswith(('"', "[")) and STRING.search(text):  # one key, or a list of them for a helper that loops
            for key in STRING.findall(text):
                self.keys.setdefault(key, where)
            return
        name = re.match(r"(?:\w+::)*(\w+)", text)
        name = name.group(1) if name else ""
        if name.isupper() and self.sources.constants.get(name):
            for key in self.sources.constants[name]:
                self.keys.setdefault(key, where)
            return
        found = self.trace(function, raw, code, name, at, key_params, where) if name else False
        if not found:
            self.unresolved.add(f"{where}[{' '.join(text.split())}]")

    def trace(self, function, raw, code, name, at, key_params, where):
        before = code[:at]
        loops = [m for m in re.finditer(rf"\bfor\s+([^{{}};]*?)\s+in\s+([^{{}};]*?)\s*\{{", before) if re.search(rf"\b{name}\b", m.group(1))]
        # (start, parameters, name of the closure or None)
        closures = [m for m in re.finditer(r"\|([^|;{}]*)\|", before) if re.search(rf"\b{name}\b", m.group(1))]
        last = max(loops + closures, key=lambda m: m.start(), default=None)
        if last is None:
            if name in function.params:
                key_params.add(function.params.index(name))
                return True
            values = [m for m in re.finditer(rf"\blet\s+(?:mut\s+)?(?:{name}|\([^()=]*\b{name}\b[^()=]*\))\s*(?::[^=]+?)?=(?!=)", before)]
            keys = STRING.findall(raw[values[-1].end():statement_end(code, values[-1].end())]) if values else []
            for key in keys:
                self.keys.setdefault(key, where)
            return bool(keys)
        if last in closures:
            bound = re.search(r"\blet\s+(?:mut\s+)?(\w+)\s*=\s*(?:move\s*)?$", before[:last.start()])
            if bound:
                params = [part.split(":")[0].strip(" &\n") for part in last.group(1).split(",")]
                index = next(i for i, part in enumerate(params) if re.fullmatch(rf"(?:mut )?{name}", part))
                done = False
                for call in re.finditer(rf"(?<![\w.]){bound.group(1)}\(", code):
                    args = pieces(code, call.end(), closing(code, call.end() - 1))
                    if index < len(args):
                        a, b = args[index]
                        self.key(function, raw, code, raw[a:b], call.start(), key_params, where)
                        done = True
                return done
            start = max(before.rfind(";", 0, last.start()), before.rfind("{", 0, last.start()), before.rfind("}", 0, last.start())) + 1
            source, pattern = (start, last.start()), last.group(1)
        else:
            source, pattern = last.span(2), last.group(1)
        text, plain = raw[source[0]:source[1]], code[source[0]:source[1]]
        keys = STRING.findall(text)
        if not keys:
            for constant in re.findall(r"\b([A-Z][A-Z0-9_]+)\b", plain):
                keys += self.sources.constants.get(constant, [])
        if not keys:
            for variable in re.findall(r"\b([a-z_]\w*)\b", plain):
                for value in re.finditer(rf"\blet\s+(?:mut\s+)?{variable}\s*(?::[^=]+?)?=(?!=)", before):
                    keys += STRING.findall(raw[value.end():statement_end(code, value.end())])
                if variable in function.params:
                    key_params.add(function.params.index(variable))
                    return True
        if "," in pattern and "(" in pattern:  # `for (key, value) in [("a", x), ..]`
            position = [part.strip(" &()\n") for part in pattern.split(",")].index(name)
            tuples = re.findall(r"\(([^()]*(?:\([^()]*\)[^()]*)*)\)", text)
            chosen = [STRING.findall(t.split(",")[position]) for t in tuples if len(t.split(",")) > position]
            keys = [key for group in chosen for key in group] or keys
        for key in keys:
            self.keys.setdefault(key, where)
        return bool(keys)


@cache
def module_ops():
    """Operation to (tool, effect, module file stem) from the `TOOLS` rows of the modules `mcp::module_tool` lists."""
    rows = {}
    for path in SRC.glob("*.rs"):
        code = strip_comments(path.read_text(), strings=True)
        if "TOOLS: &[ModuleTool]" not in code:
            continue
        for row in re.findall(r"ModuleTool\s*\{([^}]*)\}", code[code.index("TOOLS: &[ModuleTool]"):]):
            field = dict(re.findall(r'(\w+)\s*:\s*"([^"]*)"', row))
            if {"name", "op", "effect"} <= field.keys():
                rows[field["op"]] = (field["name"], field["effect"], path.stem)
    return rows


# Operations that a preset store serves: the function its `entry` field holds, which the scan cannot follow.
STORE_ENTRIES = {
    "automesh.preset.save": ("automesh", "preset_entry"),
    "physics.preset.save": ("physics", "preset_entry"),
    "live2d.physics3.preset.save": ("authoring_physics", "preset_entry"),
    "animation.template.save": ("animation", "template_entry"),
}


def request_reads(sources, op):
    """What the dispatch of `op` reads from its request, in `handle_inner` or in the module that serves it."""
    reads = Reads(sources, op)
    for name in ("mcp_edit_tools", *([module_ops()[op][2]] if op in module_ops() else [])):
        for function in sources.functions.get("dispatch", []):
            if function.path.stem == name:
                reads.function(function, [function.params.index(p) for p in function.params if p.lstrip("_") == "request"])
    handle = sources.functions["handle_inner"][0]
    raw, code = handle.raw, handle.code
    start = code.index("let result = match op {")
    arm = Function(handle.path, op, raw[start:], code[start:])
    reads.body(arm, {"request"})
    if op in STORE_ENTRIES:
        module, name = STORE_ENTRIES[op]
        function = next(f for f in sources.functions[name] if f.path.stem == module)
        reads.function(function, [function.params.index("request")])
    return reads


def alias_reads(sources, tool):
    """What `mcp::tool_request` reads from the arguments of `tool`, a D name with arguments of its own."""
    reads = Reads(sources, tool)
    function = next(f for f in sources.functions["tool_request"] if f.path.stem == "mcp")
    reads.body(function, {"arguments", "args"})
    return reads
