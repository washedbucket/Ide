# Cascade IDE

Cascade IDE is a fast, lightweight, local-first code editor. It uses a Rust backend with a Tauri desktop shell. The editor component is Cascade's own (`ui/cascade-editor/`), with no outside editor library. Language intelligence comes from Cascade IDE's own Rust engine and runs in-process. Cascade IDE starts no external language servers, has no cloud features, and has no telemetry.

```
cargo run --release -- /path/to/project
```

## What's built in

| Area | Cascade IDE |
|---|---|
| Text editing | Cascade's own editor: multi-cursor, find/replace, folding, bracket matching and pair colors, indentation guides, minimap, color swatches with a picker, cyclic word expansion (Alt+/), side-by-side diff, Vim and Emacs modes, very long files |
| Navigation | Back/forward, recent files and locations, last edit location (Ctrl+Shift+Backspace), a switcher for open files (Ctrl+Tab), bookmarks with mnemonics, go to test, implementation, super and related files |
| Syntax highlighting | Built in for every language the engine knows, from its keyword, type, string and comment rules, plus generated grammars for Zig, Nim, Haskell, OCaml, TOML, Erlang, Fortran, Assembly and ymy own languages |
| Autocomplete | Cascade IDE's own engine: file symbols, project index, members, keywords, built-in snippets, words, ranked by its own fuzzy scorer |
| Code understanding | Definitions, outline, hover, go to definition (F12 / Ctrl+click), find usages (Alt+F7 / Shift+F12), workspace symbols (Ctrl+T) |
| Refactoring | Rename symbol across the project (F2 / Shift+F6). Undoable in open files, previewed before it is applied |
| Live problems | Unclosed strings, comments and brackets, mixed indentation, marked while you type |
| Build system | Detects Cargo, Gradle, Maven, npm, Go, CMake, Make, .NET, Zig, SwiftPM, Dart, Mix, sbt and Python. Build, run, test, release, export executable or library (dll/so/dylib), cross-target |
| Error explanations | Compiler and runtime output becomes clickable problems with a plain-English explanation |
| Debugger | Breakpoints in the gutter. Drives gdb / rust-gdb / lldb / pdb / delve / jdb / node inspect, with a call stack and a current-line marker |
| Terminal | Real PTY terminal (its own VT100/xterm-compatible emulator), multiple tabs. vim, htop and friends work |
| Web preview | Opens inside the app: a live-reload server for HTML files, and dev servers (`npm run dev` and others) detected from output links. Markdown preview is sandboxed |
| Git | Status in the file tree, stage/unstage/discard, commit, pull, push, fetch, log, and a HEAD-vs-working diff |
| Plugins | Out-of-process extensions in any language, sandboxed, with declared permissions (docs/EXTENSIONS.md) |
| Customization | Settings, keybindings, themes, new languages, snippets, user CSS and user JS as plain JSON/CSS/JS files (docs/CUSTOMIZATION.md) |
| Security | Secrets are stripped from every process Cascade IDE starts. The optional strict OS sandbox uses bubblewrap on Linux and sandbox-exec on macOS. Web content has no access to Cascade IDE's APIs |

## Speed and size

- The release binary carries the whole UI. The editor component is about 150 KB of my own code instead of a 1.7 MB outside bundle, and only the lines on screen are drawn. Lines whose text and decorations did not change are kept between draws, line positions come from a cached running sum, and scrolling inside the drawn margin draws nothing: on a 200,000-line file a keystroke takes about 12 ms and 300 scroll steps about 0.2 s in headless Chromium.
- On a GPU-less VM with software rendering, Cascade IDE is ready in about 1.6 s with a project open, and the UI is up in about 0.9 s. It is faster on real hardware.
- The project index is built in parallel in the background. Highlighting and completion never wait for it.
- Builds use every CPU core: `-j`/`-T` for Make, CMake, Maven and Gradle (`--parallel --build-cache`), plus sccache, ccache, and the mold or lld linker when they are installed. The same environment is used in the built-in terminal, so its builds and Cascade IDE's share one cache. User-set variables and `.cargo/config.toml` are never overridden.
- Running a single Rust, C, C++, Fortran or Kotlin file compiles it into `.cascade-ide/build/` and records a fingerprint of the source and its sibling files. If nothing changed, the next run starts the program without compiling. Single-file Rust also uses incremental compilation. CMake runs its configure step only once.
- The terminal library loads the first time a terminal is opened. The Output panel keeps the last 5000 lines.
- `cargo build --release` takes about 3 minutes from clean and about 1 minute incrementally. `cargo build --profile dist` builds a smaller, slower-to-compile binary.

Editor tests: `node ui/cascade-editor/test-state.mjs` and `node ui/cascade-editor/test-view.cjs` (Playwright).

## Terminal

`cargo run -p cascade-ide-cli -- [file | folder]` edits in the terminal with Vim keys (normal, insert, `:` commands, `/` search), with dark panels, a status row and a Ctrl+P file palette.

## Building

Rust 1.85+ is required.

```
cargo build --release
```

The window runs on LwLaF: the interface in `ui/` is drawn by the system webview (WebView2, WKWebView or WebKitGTK). For installers (nsis, msi, app, dmg, appimage), run `lwlaf bundle` on `ui/` (see `lwlaf --help`).


## Documentation

- docs/ARCHITECTURE.md: how the pieces fit together
- docs/CUSTOMIZATION.md: settings, themes, keybindings, languages, snippets, user CSS/JS
- docs/EXTENSIONS.md: the extension API
- [NOTICE.md](NOTICE.md)

`cargo test` runs 38 tests covering the lexer, analyzer, completion, fuzzy scorer, index, rename, sandbox, PTY, preview server, extensions and settings.
