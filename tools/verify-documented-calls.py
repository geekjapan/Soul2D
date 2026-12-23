#!/usr/bin/env python3
"""Check that the calls the documentation shows use only arguments that the tools declare.

Tool schemas are closed, so a documented argument that a schema lacks is a call that fails. The script reads the
operating skill, doc/mcp_api.md, the English tutorials and the prompts and guides of rust/src/mcp_guides.rs, and takes
the arguments objects from these places:
  - a row of a table whose first cell lists tools: the object at the start of the second cell, and one after `or`;
  - a list item that is only a tool name: the object at the start of each item below it;
  - an object right behind a tool name, as in `node_rename {id, name}` or `tools call node_rename --json '{"id":1}'`.
Objects may be JSON or the short form of the skill (`{id, name?, nodes:[uuid]}`). Only their own keys are compared with
`inputSchema.properties` in doc/commands.manifest.json, not the keys of inner objects. A row that lists several tools
is checked as a whole, as in verify-operating-skill.py: a key one of them declares satisfies the others.

usage: tools/verify-documented-calls.py
"""
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
FILES = ["doc/mcp_api.md", "rust/src/mcp_guides.rs", *sorted(
    str(path.relative_to(ROOT)) for pattern in (".cursor/skills/operate-soul2d/**/*.md", "user-doc/tutorial/en/**/*.md")
    for path in ROOT.glob(pattern))]
NAMES = re.compile(r"^\|\s*((?:`\w+`(?:\s*/\s*)?)+)\s*\|\s*(.*)")
ITEM = re.compile(r"^\s*- `(\w+)`\s*$")
CALL = re.compile(r"\b([A-Za-z]\w+)(?:`\s*`|\s+--json\s+'|\s+)(?=\{)")
KEY = re.compile(r'\s*"?([A-Za-z_]\w*)"?\??\s*(?::|=|$)')


def members(text):
    """The top-level members of the object `text` starts with, or None when it is not closed."""
    depth, quote, begin, parts = 0, False, 1, []
    for i, c in enumerate(text):
        if c == '"' and text[i - 1] != "\\":
            quote = not quote
        if quote:
            continue
        depth += c in "{[("
        if depth == 1 and c in ",}":
            parts.append(text[begin:i])
            begin = i + 1
        depth -= c in "}])"
        if depth == 0:
            return parts
    return None


def calls(line, item):
    """(tools, object text) of every call `line` shows; `item` is the tool of the list item the line stands under."""
    row = NAMES.match(line)
    if row:
        tools = re.findall(r"`(\w+)`", row.group(1))
        shape = re.match(r"`(\{[^`]*\})`(?:[^`.]{0,40}\bor\s+`(\{[^`]*\})`)?", row.group(2))
        for text in shape.groups() if shape else ():
            if text:
                yield tools, text
    elif item:
        shape = re.match(r"\s+- `(\{[^`]*\})`", line)
        if shape:
            yield [item], shape.group(1)
    for call in CALL.finditer(line):
        yield [call.group(1)], line[call.end():]


def main():
    commands = json.loads((ROOT / "doc/commands.manifest.json").read_text())["commands"]
    declared = {tool["id"]: tool["inputSchema"]["properties"] for tool in commands}
    checked, problems = 0, []
    for name in FILES:
        item = None
        for number, line in enumerate((ROOT / name).read_text().splitlines(), 1):
            head = ITEM.match(line)
            if head or line and not line[0].isspace():
                item = head.group(1) if head else None
            for tools, text in calls(line, item):
                keys = [match.group(1) for match in map(KEY.match, members(text) or []) if match]
                tools = [tool for tool in tools if tool in declared]
                checked += len(tools)
                problems += [f"{name}:{number}: {' / '.join(tools)} does not declare {key}" for key in keys
                             if tools and not any(key in declared[tool] for tool in tools)]
    if problems:
        sys.exit("\n".join(problems))
    if checked < 300:
        sys.exit(f"only {checked} documented calls were found: has the layout of the documents changed?")
    print(f"documented calls: {checked} use declared arguments only")


if __name__ == "__main__":
    main()
