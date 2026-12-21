# This is a copy of the `todo-finder` example extension. It reads JSON messages from standard input and writes JSON messages to standard output, and it reports `TODO`, `FIXME` and `HACK` markers as problems. The copy in the `editor` folder is the same example kept with the editor sources.
#
#
# - `MARKER`: the regular expression for the marker words.
# - `send(msg)`: writes one JSON message per line.
# - `scan(file, text)`: builds the list of marker problems for a file and sends it.
# - Main loop: handles `initialize`, `command` (the `todo.find` command), `event` and `shutdown` messages.

import json
import re
import sys

MARKER = re.compile(r"\b(TODO|FIXME|HACK)\b[:\s]*(.*)")


def send(msg):
    print(json.dumps(msg), flush=True)


def scan(file, text):
    if text is None:
        send({"type": "message", "message": "needs the read_files permission"})
        return
    items = []
    for n, line in enumerate(text.splitlines(), start=1):
        m = MARKER.search(line)
        if m:
            severity = "warning" if m.group(1) != "TODO" else "info"
            items.append({"line": n, "column": m.start() + 1, "severity": severity,
                          "code": m.group(1), "message": m.group(2) or m.group(1)})
    send({"type": "problems", "file": file, "items": items})
    send({"type": "message", "message": f"{len(items)} marker(s) in {file}"})


for raw in sys.stdin:
    msg = json.loads(raw)
    kind = msg.get("type")
    if kind == "initialize":
        send({"type": "log", "message": f"todo-finder ready (API v{msg['api_version']})"})
    elif kind == "command" and msg.get("id") == "todo.find":
        scan(msg.get("file"), msg.get("text"))
    elif kind == "event":
        scan(msg.get("file"), msg.get("text"))
    elif kind == "shutdown":
        break
