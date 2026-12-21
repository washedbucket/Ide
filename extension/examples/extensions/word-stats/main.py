# This is a copy of the `word-stats` example extension. It counts words in the current file and sends a status item, a word panel and long-line decorations to the editor. The copy in the `editor` folder is the same example kept with the editor sources.
#
#
# - `WORD` and `state`: the word pattern and the stored file, text and line limit.
# - `send(msg)`: writes one JSON message per line.
# - `utf16_to_index(text, offset)`: converts UTF-16 offsets sent by the editor to Python string indexes.
# - `analyse(file, text)`: produces the `status`, `panel` and `decorations` messages.
# - `word_at(text, index)`: finds the word under a position.

import json
import re
import sys
from collections import Counter

WORD = re.compile(r"[A-Za-z][A-Za-z'-]{2,}")
state = {"limit": 100, "file": None, "text": "", "next": 1, "pending": {}}


def send(msg):
    print(json.dumps(msg), flush=True)


def utf16_to_index(text, offset):
    units = 0
    for i, ch in enumerate(text):
        if units >= offset:
            return i
        units += 2 if ord(ch) > 0xFFFF else 1
    return len(text)


def analyse(file, text):
    if text is None:
        return
    state["file"], state["text"] = file, text
    words = WORD.findall(text)
    counts = Counter(w.lower() for w in words)
    send({"type": "status", "id": "count", "text": f"{len(words)} words", "tooltip": file, "command": "ext.word-stats.refresh"})
    send({"type": "panel", "id": "words", "items": [{"label": w, "detail": f"{n}×"} for w, n in counts.most_common(50)]})
    hints = [{"line": n, "text": f"{len(line)} chars", "kind": "warning"} for n, line in enumerate(text.splitlines(), 1) if len(line) > state["limit"]]
    send({"type": "decorations", "file": file, "items": hints})


def word_at(text, index):
    for m in WORD.finditer(text):
        if m.start() <= index <= m.end():
            return m
    return None


for raw in sys.stdin:
    msg = json.loads(raw)
    kind = msg.get("type")
    if kind == "initialize":
        state["limit"] = int((msg.get("settings") or {}).get("limit", 100))
    elif kind == "event":
        analyse(msg["file"], msg.get("text"))
    elif kind == "command" and msg["id"] == "refresh":
        analyse(msg.get("file"), msg.get("text"))
    elif kind == "command" and msg["id"] == "limit":
        rid = state["next"]
        state["next"] += 1
        state["pending"][rid] = (msg.get("file"), msg.get("text"))
        send({"type": "prompt", "request": rid, "title": "Long-line limit", "value": str(state["limit"])})
    elif kind == "prompt_result":
        file, text = state["pending"].pop(msg["request"], (None, None))
        if (msg.get("value") or "").isdigit():
            state["limit"] = int(msg["value"])
            analyse(file, text)
    elif kind == "completion":
        text = msg.get("text") or ""
        i = utf16_to_index(text, msg["offset"])
        prefix = re.search(r"[A-Za-z'-]*$", text[:i]).group(0).lower()
        seen = Counter(w.lower() for w in WORD.findall(text))
        items = [{"label": w, "detail": f"{n}× in file"} for w, n in seen.most_common() if w.startswith(prefix) and w != prefix][:30] if len(prefix) >= 2 else []
        send({"type": "response", "request": msg["request"], "result": {"items": items}})
    elif kind == "hover":
        text = msg.get("text") or ""
        m = word_at(text, utf16_to_index(text, msg["offset"]))
        result = None
        if m:
            n = sum(1 for w in WORD.findall(text) if w.lower() == m.group(0).lower())
            result = {"markdown": f"**{m.group(0)}** appears {n} time(s) in this file"}
        send({"type": "response", "request": msg["request"], "result": result})
    elif kind == "shutdown":
        break
