#!/usr/bin/env python3
"""Check the current and pinned source tables, optionally emitting a per-row JSON index.

A route is a link to an actual MCP entry, never an assertion of identical behavior in another product.
"""

import argparse
from collections import Counter
import json
from pathlib import Path
import re
import sys

ROOT = Path(__file__).resolve().parents[1]
INVENTORY = ROOT / "doc/gui-operation-inventory.md"
MANIFEST = ROOT / "doc/commands.manifest.json"
EDITOR = "resource://soul2d/editor/state"
DOCUMENT = "resource://soul2d/document/state"
# Keep all source tables, including unsupported rows. Only a change to the source inventory changes the pins.
PINNED = {
    "Cubism Editor menu bar": 319,
    "Cubism Editor palettes and tool details": 405,
    "Cubism Editor dialogs": 339,
    "Cubism Editor dialogs, animation side": 246,
    "Cubism Editor view area, toolbar and view features": 103,
    "nijigenerate-derived D editor, pinned at its last tree": 316,
}
HUMAN = {"ACP allow a covered operation once", "ACP deny covered changes for the prompt",
         "Coding agent (permission replies and configuration)"}
SOURCE_STATUS = {"covered", "bounded", "absent", "tracked", "no", "container"}


def require(condition, line, reason):
    if not condition:
        raise ValueError(f"{INVENTORY.name}:{line} {reason}")


def tools(raw, commands, line):
    result = {}
    for token in raw:
        if token.endswith("_*"):
            matches = [key for key in commands if key.startswith(token[:-1])]
        else:
            matches = [token] if token in commands else []
        require(matches, line, f"unknown tool or family {token!r}")
        for name in matches:
            cmd = commands[name]
            require(cmd["mcpExposed"] and isinstance(cmd["headless_ok"], bool), line, f"inaccessible tool {name}")
            result[name] = {"effect": cmd["effect"], "headless": cmd["headless_ok"]}
    return result


def operation(columns, heading, section, line, commands):
    title, status = columns[0], columns[-1]
    current = section.startswith("Soul2D")
    detail = heading[0] == "Operation"
    verb = status.split()[0].rstrip(".;").lower()
    if detail:
        source, action, read = columns[1:4]
        raw = re.findall(r"`([A-Za-z0-9_]+)", action)
        require(read and source and action, line, "missing action, entry or observation")
    else:
        source = columns[1] if heading[0] == "Panel" and current else title
        action, read = columns[-2], None
        raw = [t.strip().strip("`") for t in action.split(";")[0].split(",") if t.strip() and t.strip() != EDITOR]
    calls = tools(raw, commands, line)
    if current:
        if title in HUMAN or source in HUMAN:
            require(not calls, line, "human decisions must not acquire an executable alias")
            kind = "human"
        elif not calls and action == EDITOR:
            kind = "resource"
            read = EDITOR
        else:
            kind = "bounded" if verb == "bounded" else "route"
            require(calls, line, "missing editor route")
            for name in calls:
                label = columns[1] if detail else title
                require(label in commands[name].get("guiEntry", []), line, f"missing guiEntry for {name}")
    else:
        require(section in PINNED and verb in SOURCE_STATUS, line, f"unknown section or status {verb!r}")
        if verb in ("covered", "bounded"):
            kind = "route" if verb == "covered" else "bounded"
            require(calls, line, "a supported operation requires an executable route")
            primary = re.match(r"(?:covered|bounded) \(([a-zA-Z0-9_]+)\)", status)
            if primary:
                require(primary[1] in calls, line, f"unlisted primary route {primary[1]}")
        elif verb == "container":
            kind = "container"
            require(not calls, line, "list actions as separate menu rows")
        else:
            kind = "reference"
    # A related operation on an absent or tracked row is only a lead for the operator.
    if read is None and calls:
        read = "original MCP reply"
        effects = {info["effect"] for info in calls.values()}
        if any(not info["headless"] for info in calls.values()):
            read += f", {EDITOR}"
        if effects & {"document-edit", "session-state", "project-reset", "import"}:
            read += f", {DOCUMENT}"
        if "file-write" in effects:
            read += ", inspect the requested artifact after completion"
    return {"line": line, "section": section, "operation": title, "source": source, "kind": kind, "status": status,
            "action": action, "calls" if kind != "reference" else "related": calls, "read": read}


def audit(lines, commands):
    section, heading = "Soul2D actions", None
    rows = []
    retired = set()
    for index, text in enumerate(lines, 1):
        if text.startswith("## "):
            section = text[3:].split(" (`")[0]
            heading = None
        if not text.startswith("| "):
            continue
        fields = [t.strip() for t in re.split(r"(?<!\\)\|", text)[1:-1]]
        if fields and fields[-1] == "Status":
            heading = fields
            continue
        require(heading and len(fields) == len(heading) and fields[0] and fields[-1], index, "malformed table row")
        if heading[0] == "D command":
            require(fields[0] not in retired and fields[0] not in commands, index, "duplicate or reinstated D command")
            retired.add(fields[0])
        rows.append(operation(fields, heading, section, index, commands))
    sections = Counter(row["section"] for row in rows)
    for name, count in PINNED.items():
        require(sections[name] == count, 1, f"{name} has {sections[name]} rows, expected {count}")
    require(len(retired) == 230, 1, "expected the 230 retired D commands")
    decisions = [row["operation"] if row["operation"] in HUMAN else row["source"]
                 for row in rows if row["kind"] == "human"]
    require(Counter(decisions) == Counter(HUMAN), 1, "missing or repeated human decision boundary")
    for name in ("Soul2D actions", "Soul2D editor menu bar", "Soul2D editor panels"):
        require(sections[name], 1, f"missing {name}")
    return rows


def main():
    args = argparse.ArgumentParser(description=__doc__)
    args.add_argument("--json", action="store_true", help="list the resolution and lookup route for each operation")
    opts = args.parse_args()
    commands = {c["id"]: c for c in json.loads(MANIFEST.read_text(encoding="utf-8"))["commands"]}
    rows = audit(INVENTORY.read_text(encoding="utf-8").splitlines(), commands)
    if opts.json:
        print(json.dumps(rows, ensure_ascii=False, indent=2))
        return
    for editor in ("Soul2D", "Cubism", "nijigenerate"):
        counts = Counter(r["kind"] for r in rows if r["section"].startswith(editor))
        print(editor, sum(counts.values()), "rows", ", ".join(f"{v} {k}" for k, v in sorted(counts.items())))
    print(f"ok: {len(rows)} rows checked against {len(commands)} tools")


if __name__ == "__main__":
    try:
        main()
    except ValueError as error:
        sys.exit(str(error))
