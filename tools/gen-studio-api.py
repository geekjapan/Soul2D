#!/usr/bin/env python3
"""Write doc/studio-api.md, the reference of the Studio tools, from tools/studio/tools.json.

    python3 tools/gen-studio-api.py          write the page
    python3 tools/gen-studio-api.py --check  exit 1 when the page is out of date
"""
import argparse
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SOURCE = ROOT / "tools/studio/tools.json"
PAGE = ROOT / "doc/studio-api.md"

HEAD = """# Studio tools

This page is generated from `tools/studio/tools.json`. Do not edit it. Run `python3 tools/gen-studio-api.py`.

These {count} tools perform a live avatar. How to use them together is in
[the performance guide for agents](../.cursor/skills/operate-soul2d/families/studio.md). Routes, tokens and `curl`
examples are in [http-api.md](http-api.md). `soul2d-core` and the editor offer all of them. A VTuber Studio offers all
but `studio_start`.

{index}

## Every acting tool

- The reply is the record of the command: `{{id, seq, tool, actor, state, frame, data, notes}}`.
- `state` is `queued`, `applied`, `settled`, `ended`, `refused`, `expired`, `replaced`, `cancelled` or `failed`.
- `id`, `wait` and `timeoutMs` are optional. The same `id` with the same arguments acts once.
- An argument that is not in the table of its tool is refused with `invalid_argument`.

## Who may call

| Class | Meaning |
| --- | --- |
| always | Allowed, also while a person has paused the agent. |
| perform | Allowed unless a person has paused the agent. |
| record | Like perform, and needs the grant `record`. It is given unless a person took it away. |
| devices, guest, broadcast | Like perform, and needs the grant of that name. Only a person gives it. |

Nobody undoes an Away or a mute of a person with a tool: that is `held_by_operator`.

## Error codes

| HTTP status | Codes |
| --- | --- |
{codes}
"""


def cell(text):
    return " ".join(str(text).split()).replace("|", "\\|")


def kind(schema):
    """The type and the allowed values of an argument, in one phrase."""
    if "enum" in schema:
        return "one of " + ", ".join(f"`{value}`" for value in schema["enum"])
    names = schema.get("type", "object")
    names = names if isinstance(names, list) else [names]
    text = " or ".join("list" if name == "array" else name for name in names)
    items = schema.get("items", {})
    if "array" in names and items.get("type", "object") != "object":
        text += " of " + kind(items)
    low, high = schema.get("minimum"), schema.get("maximum")
    if low is not None and high is not None and high < 2**53 - 1:
        text += f", {low} to {high}"
    elif low is not None:
        text += f", {low} or more"
    return text


def rows(schema, seen, prefix=""):
    """One table row for each argument, with the members of objects and lists below it."""
    required = schema.get("required", [])
    for name, argument in schema.get("properties", {}).items():
        path = prefix + name
        yield f"| `{path}` | {cell(kind(argument))} | {'yes' if name in required else ''} | " \
              f"{cell(argument.get('description', ''))} |"
        inner, below = (argument["items"], path + "[].") if argument.get("items", {}).get("properties") \
            else (argument, path + ".")
        members = tuple(inner.get("properties", {}))
        if len(members) > 40 and members in seen:  # The channels, which two tools share.
            yield f"| `{below}<name>` | number |  | The same names as in `{seen[members]}`. |"
            continue
        seen.setdefault(members, below.rstrip("."))
        yield from rows(inner, seen, below)


def authority(rule):
    text = f"**{rule['default']}**"
    cases = {}
    for value, name in rule.get("cases", {}).items():
        cases.setdefault(name, []).append(f"`{rule['by']}` `{value}`")
    for name, values in cases.items():
        text += f"; {', '.join(values)}: **{name}**"
    if rule.get("condition") == "audio":
        text += "; muting or lowering the sound: **always**; making a silent mix audible while a microphone is live: " \
                "**devices**"
    return text


def section(tool, seen):
    lines = [f"## {tool['name']}", "", f"**{tool['title']}.** {tool['description']}", "",
             f"- Class: {authority(tool['authority'])}"]
    hints = tool["annotations"]
    lines.append("- Effect: " + ("reads only" if hints["readOnlyHint"] else f"`{tool['effect']}`")
                 + (", may replace or end something for good" if hints["destructiveHint"] else ""))
    if "hosts" in tool:
        lines.append("- Only in: " + ", ".join(f"`{host}`" for host in tool["hosts"]))
    lines += [f"- {rule['text']}" for rule in tool.get("rules", [])]
    table = list(rows(tool["inputSchema"], seen))
    if table:
        lines += ["", "| Argument | Type | Required | Meaning |", "| --- | --- | --- | --- |", *table]
    return "\n".join(lines) + "\n"


def page(definition):
    codes = {}
    for code, status in definition["codes"].items():
        codes.setdefault(status, []).append(f"`{code}`")
    tools, seen = definition["tools"], {}
    head = HEAD.format(
        count=len(tools), index="\n".join(f"- [`{tool['name']}`](#{tool['name']}): {tool['title']}" for tool in tools),
        codes="\n".join(f"| {status} | {', '.join(names)} |" for status, names in sorted(codes.items())))
    return head + "\n" + "\n".join(section(tool, seen) for tool in tools)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--check", action="store_true", help="compare the page and write nothing")
    check = parser.parse_args().check
    text = page(json.loads(SOURCE.read_text(encoding="utf-8")))
    name = PAGE.relative_to(ROOT)
    if check:
        if not PAGE.exists() or PAGE.read_text(encoding="utf-8") != text:
            raise SystemExit(f"{name} is out of date: run python3 tools/gen-studio-api.py")
        print(f"{name} is up to date")
    else:
        PAGE.write_text(text, encoding="utf-8")
        print(f"wrote {name}")


if __name__ == "__main__":
    main()
