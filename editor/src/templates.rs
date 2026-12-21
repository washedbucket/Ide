//! Starting contents for the user's customization files: keybindings, themes, languages and snippets.

pub const KEYBINDINGS: &str = r##"[
  { "key": "Ctrl+Shift+R", "command": "build.run" },
  { "key": "Ctrl+Alt+L", "command": "editor.format" }
]
"##;

pub const THEME: &str = r##"{
  "name": "My Theme",
  "dark": true,
  "syntax": "vs-dark",
  "colors": {
    "background": "#141414",
    "panel": "#21252b",
    "editor": "#1e2127",
    "text": "#d7dae0",
    "weak_text": "#7f848e",
    "accent": "#c678dd",
    "selection": "#3e4451",
    "error": "#e06c75",
    "warning": "#e5c07b",
    "info": "#61afef",
    "error_line": "#4b2a2e"
  },
  "tokens": {
    "keyword": "#c678dd",
    "string": "#98c379",
    "comment": "#7f848e",
    "number": "#d19a66",
    "type": "#e5c07b",
    "function": "#61afef"
  }
}
"##;

pub const LANGUAGE: &str = r##"{
  "id": "mylang",
  "name": "MyLang",
  "extensions": [".mylang"],
  "line_comment": "--",
  "block_comment": ["{-", "-}"],
  "strings": [{ "open": "\"", "close": "\"", "escape": true, "multiline": false }],
  "keywords": ["let", "fn", "if", "else", "return", "type"],
  "types": ["Int", "String", "Bool", "true", "false"],
  "definitions": { "fn": "function", "let": "variable", "type": "type" },
  "brackets": [["{", "}"], ["[", "]"], ["(", ")"]],
  "auto_closing": [["{", "}"], ["[", "]"], ["(", ")"], ["\"", "\""]],
  "increase_indent": "\\{[^}]*$",
  "decrease_indent": "^\\s*\\}",
  "indent_scopes": false,
  "c_style": false,
  "assign_defs": false,
  "case_insensitive": false
}
"##;

pub const SNIPPETS: &str = r##"{
  "Print": {
    "prefix": "pr",
    "body": ["print(${1:value})$0"],
    "description": "print a value"
  }
}
"##;

pub const USER_CSS: &str = r##".cascade-ide-statusbar { font-weight: 500; }
"##;

pub const USER_JS: &str = r##"cascade.registerCommand("user.hello", "User: Say Hello", () => cascade.notify("Hello from user.js"));
cascade.onSave((path) => cascade.log("saved " + path));
"##;
