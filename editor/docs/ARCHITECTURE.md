# Architecture

```
ui/                    Tauri front end (plain HTML/CSS/JS, no framework)
  app.js               layout, tabs, editor wiring, palette, panels, keybindings
  cascade-editor/      the editor component: state, view, commands, languages, completion, diffs (my own)
  cascade-term/        the terminal emulator (VT100/xterm-compatible)
src/
  main.rs              Tauri setup, loads user languages/snippets before start
  ipc.rs               every command the UI can call, plus event streaming
  lang/                Cascade IDE's language engine (no external processes)
    langs.rs           built-in language table: comments, brackets, indent rules, snippets
    knowledge.rs       keywords, types, string syntax and definition rules per language
    user.rs            user-defined languages and snippets (JSON)
    lexer.rs           one tokenizer driven by the two tables above
    analyze.rs         definitions, containers, fields, enum members, structural problems
    fuzzy.rs           Rust port of VS Code's fuzzyScore (filters.ts)
    complete.rs        completion candidates and ranking
    index.rs           parallel background project index, references, rename edits
  diagnostics.rs       compiler / runtime output parsers, stack traces, explanations
  toolchain.rs         build-system detection, commands, fast-build environment
  languages.rs         single-file run / debug / shared-library commands
  buildcache.rs        single-file compile cache (skips compiling unchanged sources)
  process.rs           job runner + sandbox (secret scrubbing, bubblewrap, sandbox-exec)
  pty.rs               real terminal sessions (portable-pty)
  preview.rs           127.0.0.1 static server with live reload for the web preview
  debug.rs             debugger drivers (gdb, lldb, pdb, delve, jdb, node)
  extensions.rs        extension host
  settings.rs          settings / themes / keybindings loading and merging
  markdown.rs          Markdown to HTML (raw HTML escaped), JSON format / minify
```

## Language engine

1. The **lexer** tokenizes with comments and brackets from VS Code's `language-configuration.json` data. Strings, char literals, raw strings, regex literals and keywords come from `knowledge.rs`. Unclosed strings and comments are reported as they are found.
2. The **analyzer** walks the significant tokens and records definitions:
   - keyword definitions such as `fn`, `class`, `def`, `func`, `let`
   - C-style `Type name(...) {` functions and typed variables
   - JS/TS/Dart method shorthand
   - `name = value` assignments in dynamic languages
   - struct fields and enum members
   Containers are tracked by braces, or by indentation for Python, Ruby, Nim and similar languages. That drives the outline, methods-vs-functions and member completion.
3. **Completion** gathers symbols from the file and the index, member names seen after `.`, `->` or `::`, keywords, VS Code snippets, user snippets and words. It ranks them with the VS Code fuzzy scorer. Nothing is suggested inside strings or comments.
4. **References and rename** re-lex files in parallel and match identifier tokens exactly, so strings and comments are never touched. Open files are edited through the editor (undoable). Closed files are rewritten by the backend.

The engine is structural rather than type-aware. Type errors still come from the real compiler, via Build/Run, and show up as problems with explanations.

## Process model and security

- Every build, run, task, debugger and git command goes through `process.rs`. API keys, tokens, passwords and AWS credentials are removed from the environment.
- Strict mode wraps commands in bubblewrap on Linux: read-only system, hidden home, project-only writes, private `/tmp`, optional no-network. On macOS it uses sandbox-exec.
- Extensions always run in the strict sandbox when available, with the extension folder read-only.
- The web preview server listens on 127.0.0.1 only, rejects `..` escapes and serves only files inside the project.
- Remote pages (preview iframe, preview windows) cannot call Cascade IDE commands. Tauri only exposes IPC to the bundled UI.
- Markdown preview renders escaped HTML inside a sandboxed iframe with no scripts.
- Locks recover from poisoning, and panics unwind instead of aborting, so a failure in one background task does not take down the editor.
