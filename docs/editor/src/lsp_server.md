# lsp_server.rs

The built-in language engine as a Language Server (`cascade-ide lsp`), over standard input and output with `Content-Length` framing.

- `initialize` indexes the folder given as `rootUri`.
- `didOpen` and `didChange` (full text) keep the document and publish the problems the engine finds.
- Requests: completion, definition, references, hover, document symbols, workspace symbols. Anything else answers `null`.
- Messages over 16 MiB are refused.
