# This is an example extension for the editor. It finds `TODO`, `FIXME` and `HACK` markers in a file and reports them as problems. The editor starts it as a child process and talks to it with one JSON message per line on standard input and standard output. A copy of the same example is kept under the `extension` folder.
#
#
# - `MARKER`: the regular expression that matches the three marker words and captures the text after them.
# - `send(msg)`: writes one JSON message to standard output and flushes it.
# - `scan(file, text)`: checks the text line by line. It sends a `problems` message with one entry per marker (line, column, severity, code and message) and a `message` with the count. Without text it asks for the `read_files` permission.
# - Main loop: answers `initialize` with a log line, runs `scan` for the `todo.find` command or for `event` messages, and stops on `shutdown`.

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
