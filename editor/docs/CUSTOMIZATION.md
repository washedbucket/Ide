# Customizing Cascade IDE

Everything is plain JSON, CSS or JS in your config folder:

| OS | Config folder |
|---|---|
| Linux | `~/.config/cascade-ide` (or `$XDG_CONFIG_HOME/cascade-ide`) |
| macOS | `~/Library/Application Support/cascade-ide` |
| Windows | `%APPDATA%\cascade-ide` |
| Any | set `CASCADE_IDE_CONFIG_DIR` to use another folder |

Every file below can be opened, and created from a template, through the ⚙ menu or the command palette (Ctrl+Shift+P, then "Preferences"). Files may contain `//` and `/* */` comments and trailing commas (JSONC). Saving a config file inside Cascade IDE reloads it right away. New languages and snippets take effect after a restart.

## settings.json

A project can override any key in `<project>/.cascade-ide/settings.json`.

| Key | Meaning |
|---|---|
| `theme` | Name of a built-in theme (`Cascade IDE Dark`, `Cascade IDE Light`) or one of yours |
| `font_size`, `ui_scale` | Editor font size, whole-UI zoom |
| `editor.tab_size`, `editor.insert_spaces` | `null` means detect from the file |
| `editor.auto_close_pairs`, `editor.auto_indent` | VS Code-style bracket/quote closing and Enter indentation |
| `editor.suggest_on_type`, `editor.word_suggestions` | Completion while typing; whether plain words from the file are suggested |
| `editor.hover`, `editor.live_problems` | Hover cards; live structural errors |
| `editor.line_numbers`, `editor.minimap`, `editor.word_wrap`, `editor.sticky_scroll`, `editor.bracket_pair_colorization`, `editor.render_whitespace`, `editor.cursor_style`, `editor.font_family` | Editor look |
| `editor.format_on_save`, `editor.trim_trailing_whitespace_on_save` | Save actions |
| `layout.files_width`, `layout.side_width`, `layout.bottom_height` | Starting panel sizes |
| `exclude` | Folder names hidden from the file tree |
| `languages.<id>.tab_size`, `.insert_spaces` | Per-language indentation |
| `languages.<id>.run`, `.build`, `.debug`, `.format` | Per-language commands. `{file}`, `{dir}` and `{stem}` are replaced with shell-quoted paths |
| `tasks` | `[{ "name": "...", "command": "...", "key": "Ctrl+Alt+T" }]`. These appear in the palette as "Task: …" |
| `security.strict_sandbox`, `security.allow_network` | OS sandbox for builds and programs; network access |
| `cross_target` | Target triple used by Build / Export (e.g. `x86_64-pc-windows-gnu`) |
| `index_project` | Turn the background project index off for huge repositories |
| `allow_user_scripts` | Allow `user.js` to run (see below) |

## keybindings.json

```json
[
  { "key": "Ctrl+Shift+R", "command": "build.run" },
  { "key": "F5", "command": "-build.run" }
]
```

A leading `-` removes a default binding. Commands are listed in the palette. They include all app commands, `task:<name>`, `ext:<extension>:<command>`, `theme:<name>`, and every editor action as `cm:<command>` (e.g. `cm:copyLineDown`, `cm:toggleComment`, `cm:foldAll`).

## Themes (`themes/*.json`)

```json
{
  "name": "My Theme",
  "dark": true,
  "syntax": "vs-dark",
  "colors": { "background": "#1b1d23", "panel": "#21252b", "editor": "#1e2127", "text": "#d7dae0",
              "weak_text": "#7f848e", "accent": "#c678dd", "selection": "#3e4451",
              "error": "#e06c75", "warning": "#e5c07b", "info": "#61afef", "error_line": "#4b2a2e" },
  "tokens": { "keyword": "#c678dd", "string": "#98c379", "comment": "#7f848e",
              "number": "#d19a66", "type": "#e5c07b", "function": "#61afef" }
}
```

`dark` picks the dark or light base; `tokens` colors the syntax. `syntax` is read from older theme files and has no effect. Switch themes with the palette ("Color Theme: …").

## New languages (`languages/*.json`)

```json
{
  "id": "mylang", "name": "MyLang", "extensions": [".mylang"],
  "line_comment": "--", "block_comment": ["{-", "-}"],
  "strings": [{ "open": "\"", "close": "\"", "escape": true, "multiline": false }],
  "keywords": ["let", "fn", "if", "else", "return"],
  "types": ["Int", "String", "true", "false"],
  "definitions": { "fn": "function", "let": "variable", "type": "type" },
  "brackets": [["{", "}"], ["(", ")"]],
  "auto_closing": [["{", "}"], ["(", ")"], ["\"", "\""]],
  "increase_indent": "\\{[^}]*$", "decrease_indent": "^\\s*\\}",
  "indent_scopes": false, "c_style": false, "assign_defs": false, "case_insensitive": false
}
```

This gives the language highlighting, completion, outline, go-to-definition, find usages, rename and bracket checking. A user language with the same id as a built-in one replaces it.

- Definition kinds: `function`, `method`, `class`, `struct`, `enum`, `interface`, `trait`, `module`, `type`, `variable`, `constant`, `field`, `macro`.
- `indent_scopes` nests definitions by indentation.
- `c_style` enables `Type name(...) {` functions.
- `assign_defs` treats `name = value` at line start as a definition.

## Snippets (`snippets/<language-id>.json`)

These use VS Code's snippet format and syntax (`$1`, `${1:default}`, `${1|a,b|}`, `$0`):

```json
{ "Print": { "prefix": "pr", "body": ["print(${1:value})$0"], "description": "print a value" } }
```

## user.css

Loaded after Cascade IDE's stylesheet, so it can restyle anything. Cascade IDE's colors are CSS variables (`--bg`, `--panel`, `--editor`, `--text`, `--accent`, ...). Useful selectors include `#activity`, `#sidebar`, `#tabs`, `#panel` and `#statusbar`.

## user.js

This file runs only when `"allow_user_scripts": true`, because it runs with the same rights as Cascade IDE itself. It gets a `cascade` object:

```js
cascade.registerCommand("user.upper", "User: Uppercase Selection", () => {
  const view = cascade.editor;
  const { from, to } = view.state.selection.main;
  view.dispatch({ changes: { from, to, insert: view.state.sliceDoc(from, to).toUpperCase() } });
});
cascade.onSave((path, text) => cascade.log(`saved ${path} (${text.length} chars)`));
```

| API | |
|---|---|
| `cascade.cm`, `cascade.editor` | The editor namespace (state, view, commands, language, ...) and the active editor view |
| `cascade.registerCommand(id, title, fn)` | Adds a palette command; bind it in keybindings.json |
| `cascade.runCommand(id)` | Runs any command |
| `cascade.openFile(path, line?)` | Opens a file |
| `cascade.onSave(fn)` | `fn(path, text)` after each save |
| `cascade.notify(msg)`, `cascade.log(msg)` | Toast / Output panel |
| `cascade.addStyle(css)` | Injects CSS |
| `cascade.invoke(command, args)` | Calls a Cascade IDE backend command directly |
| `cascade.state` | Read-only view of open tabs, problems and more |
