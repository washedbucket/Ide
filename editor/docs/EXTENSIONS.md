# Cascade IDE Extension API (v2)

v2 is backward compatible: every v1 extension keeps working.

Cascade IDE extensions are separate programs, written in any language. Cascade IDE starts each one in the
Strict sandbox and talks to it with **one JSON object per line** on stdin/stdout. Anything an
extension prints that isn't JSON shows up in the Output panel as a log line.

## Install

Put a folder containing `extension.json` in either place:

- `<project>/.cascade-ide/extensions/<name>/` (ships with the project)
- `<config>/extensions/<name>/` for all projects. `<config>` is `~/.config/cascade-ide` on Linux, `~/Library/Application Support/cascade-ide` on macOS and `%APPDATA%\cascade-ide` on Windows

Then open the **Extensions** view in the activity bar and click **Enable**. Commands also appear in the command palette (Ctrl+Shift+P). Nothing runs until you do, except user-level extensions that ask for `"activation": ["startup"]`.

**Extensions: New Extension** in the command palette creates a working skeleton in `.cascade-ide/extensions/`. **Extensions: API Reference** opens this page.

## Manifest (`extension.json`)

```json
{
  "name": "todo-finder",
  "version": "1.0.0",
  "description": "Lists TODO comments.",
  "command": ["python3", "main.py"],
  "permissions": ["read_files"],
  "commands": [{ "id": "todo.find", "title": "Find TODOs" }],
  "events": ["save", "open"],
  "file_types": ["py", "rs"],
  "activation": ["startup"],
  "completion": true,
  "hover": true,
  "panels": [{ "id": "todos", "title": "TODOs" }],
  "language_servers": [{ "name": "zls", "languages": ["zig"], "command": ["zls"] }]
}
```

| Field | Meaning |
|---|---|
| `command` | The program and its arguments. An argument that names a file inside the extension folder becomes an absolute path. |
| `permissions` | `read_files`: messages include file text. `edit_files`: may replace file contents inside the project. `network`: may use the network. |
| `commands` | Buttons in the Extensions tab and command palette entries (`ext.<name>.<id>`). Add `"key": "Ctrl+Alt+T"` to bind a shortcut. |
| `events` | `open` and/or `save`. |
| `file_types` | Only get events, completion and hover requests for these extensions. Leave it empty for all files. |
| `activation` | `["startup"]` starts the extension when a project opens. Only honoured for user-level extensions; project extensions always need **Enable**. |
| `completion` / `hover` | The extension answers completion / hover requests (see below). |
| `panels` | Panels the extension may fill. Each gets a palette entry "<name>: Show <title>". Undeclared panel ids are rejected. |
| `language_servers` | Language servers to use for the given language ids. They run outside the sandbox like any language server, so they are only registered for user-level extensions (or when `lsp.project_local` is on). |

Per-extension settings live in `settings.json` under `"extensions": { "<name>": { ... } }` and arrive in `initialize`.

The environment includes `CASCADE_IDE_API_VERSION` and `CASCADE_IDE_EXTENSION_DIR`. API keys and tokens are removed.

## Cascade IDE → extension

```json
{"type":"initialize","api_version":2,"cascade-ide_version":"0.1.0","root":"/project","permissions":["read_files"],"settings":{}}
{"type":"command","id":"todo.find","file":"/project/a.py","text":"...","cursor_line":3}
{"type":"event","event":"save","file":"/project/a.py","text":"..."}
{"type":"completion","request":7,"file":"/project/a.py","text":"...","offset":120}
{"type":"hover","request":8,"file":"/project/a.py","text":"...","offset":42}
{"type":"prompt_result","request":3,"value":"answer or null"}
{"type":"shutdown"}
```

`text` is `null` unless the extension has `read_files`. `offset` counts UTF-16 code units, like JavaScript string indices.

Answer `completion` and `hover` with a `response` carrying the same `request` id within 600 ms; later answers are dropped:

```json
{"type":"response","request":7,"result":{"items":[{"label":"printf","insert":"printf()","detail":"libc","kind":"function"}]}}
{"type":"response","request":8,"result":{"markdown":"**printf** — formatted output"}}
{"type":"response","request":9,"result":null}
```

## Extension → Cascade IDE

```json
{"type":"log","message":"shown in Output"}
{"type":"message","message":"shown in the status bar"}
{"type":"problems","file":"/project/a.py","items":[{"line":1,"column":5,"severity":"warning","code":"X1","message":"..."}]}
{"type":"replace_text","file":"/project/a.py","text":"new full contents"}
{"type":"open_file","file":"/project/a.py","line":10}
{"type":"status","id":"count","text":"42 words","tooltip":"Word count","command":"ext.stats.refresh"}
{"type":"panel","id":"todos","items":[{"label":"Fix parser","detail":"a.py:3","file":"a.py","line":3,"children":[]}]}
{"type":"decorations","file":"/project/a.py","items":[{"line":3,"text":"⏱ 12 ms","kind":"info"}]}
{"type":"execute","command":"editor.format"}
{"type":"prompt","request":3,"title":"Branch name","value":"main"}
{"type":"pick","request":4,"title":"Choose","items":["a","b",{"label":"c","detail":"third","value":"C"}]}
```

- `severity` is `error`, `warning` or `info`.
- `problems` replaces this extension's earlier problems.
- `replace_text` needs `edit_files`. It updates the open editor buffer, which the user still has to save.
- File paths outside the project root are rejected.
- `status` adds or updates a status bar item; send an empty `text` to hide it.
- `panel` replaces the panel's items. Items may nest with `children`; clicking one opens `file`/`line` and/or runs `command`.
- `decorations` replaces this extension's end-of-line hints for that file. `kind` is `info`, `warning` or `error`.
- `execute` runs a command palette command and needs the `commands` permission. Extensions can't run other extensions' commands this way.
- `prompt` asks for text and `pick` for a choice; the answer comes back as `prompt_result` (`null` when cancelled).
- Everything an extension sends is shown as plain text, never as HTML.

## Security model

- Extensions run as their own process, so they can't read Cascade IDE's memory (API keys included) or crash it.
- Linux uses bubblewrap: the system is read-only, your home folder is hidden (apart from the extension's own folder), writes only reach the project, and the network is off unless the extension has `network`. macOS uses `sandbox-exec`.
- Windows has no Strict sandbox, so only the secret scrubbing applies there. Only enable extensions you trust.

Examples: `examples/extensions/todo-finder/` (v1) and `examples/extensions/word-stats/` (status, panel, completion, hover, decorations, prompts, a keybinding).
