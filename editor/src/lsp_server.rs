//! The built-in language engine as a Language Server on standard input and output (`cascade-ide lsp`), so every
//! language the IDE knows has completion, symbols, definitions, references, hover and live problems in any editor
//! without installing a server.

use crate::lang::{self, analyze, complete, fuzzy::Scorer, index};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{self, BufRead, Read, Write};
use std::path::PathBuf;

const LIMIT: usize = 16 << 20;

pub fn run() -> io::Result<()> {
    serve(&mut io::stdin().lock(), &mut io::stdout().lock())
}

fn read(input: &mut impl BufRead) -> io::Result<Option<Value>> {
    let mut length = 0;
    loop {
        let mut line = String::new();
        if input.read_line(&mut line)? == 0 {
            return Ok(None);
        }
        if line.trim().is_empty() {
            break;
        }
        if let Some(n) = line.strip_prefix("Content-Length:") {
            length = n.trim().parse().unwrap_or(0);
        }
    }
    if length == 0 || length > LIMIT {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "bad Content-Length"));
    }
    let mut body = vec![0; length];
    input.read_exact(&mut body)?;
    Ok(Some(serde_json::from_slice(&body)?))
}

fn write(output: &mut impl Write, value: &Value) -> io::Result<()> {
    let body = value.to_string();
    write!(output, "Content-Length: {}\r\n\r\n{body}", body.len())?;
    output.flush()
}

struct Server {
    root: PathBuf,
    index: index::Index,
    open: HashMap<PathBuf, String>,
}

pub fn serve(input: &mut impl BufRead, output: &mut impl Write) -> io::Result<()> {
    let mut server = Server { root: PathBuf::new(), index: index::Index::empty(), open: HashMap::new() };
    while let Some(message) = read(input)? {
        let method = message["method"].as_str().unwrap_or("");
        let params = &message["params"];
        if method == "exit" {
            break;
        }
        if let Some(id) = message.get("id") {
            let result = server.request(method, params);
            write(output, &json!({ "jsonrpc": "2.0", "id": id, "result": result }))?;
        } else if let Some(report) = server.notice(method, params) {
            write(output, &report)?;
        }
    }
    Ok(())
}

fn range(line: u32, col: u32, length: usize) -> Value {
    let (line, col) = (line.saturating_sub(1), col.saturating_sub(1));
    json!({ "start": { "line": line, "character": col }, "end": { "line": line, "character": col as usize + length } })
}

fn byte(text: &str, offset16: usize) -> usize {
    let mut seen = 0;
    for (at, c) in text.char_indices() {
        if seen >= offset16 {
            return at;
        }
        seen += c.len_utf16();
    }
    text.len()
}

fn word(text: &str, at: usize) -> &str {
    let part = |c: char| c.is_alphanumeric() || c == '_';
    let start = text[..at].rfind(|c| !part(c)).map_or(0, |i| i + text[i..].chars().next().map_or(1, char::len_utf8));
    let end = text[at..].find(|c| !part(c)).map_or(text.len(), |i| at + i);
    &text[start..end.max(start)]
}

impl Server {
    fn document(&self, params: &Value) -> Option<(PathBuf, &str, &'static lang::Language)> {
        let path = crate::lsp::path_of(params["textDocument"]["uri"].as_str()?)?;
        let text = self.open.get(&path)?;
        let language = lang::for_path(&path)?;
        Some((path, text, language))
    }

    fn notice(&mut self, method: &str, params: &Value) -> Option<Value> {
        let uri = params["textDocument"]["uri"].as_str()?;
        let path = crate::lsp::path_of(uri)?;
        let text = match method {
            "textDocument/didOpen" => params["textDocument"]["text"].as_str()?,
            "textDocument/didChange" => params["contentChanges"].as_array()?.last()?["text"].as_str()?,
            "textDocument/didClose" => {
                self.open.remove(&path);
                return None;
            }
            _ => return None,
        };
        self.open.insert(path.clone(), text.to_string());
        let analysis = analyze::analyze(lang::for_path(&path)?, text);
        let problems: Vec<Value> = analysis
            .problems
            .iter()
            .map(|p| {
                let severity = if matches!(p.severity, crate::diagnostics::Severity::Error) { 1 } else { 2 };
                json!({ "range": range(p.line, p.col, 1), "severity": severity, "source": "cascade", "message": p.message })
            })
            .collect();
        self.index.update(&path, analysis.symbols, analysis.members);
        Some(
            json!({ "jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": { "uri": uri, "diagnostics": problems } }),
        )
    }

    fn request(&mut self, method: &str, params: &Value) -> Value {
        if method == "initialize" {
            if let Some(root) = params["rootUri"].as_str().and_then(crate::lsp::path_of) {
                self.index = index::Index::build(&root);
                self.root = root;
            }
            return json!({ "serverInfo": { "name": "cascade-ide", "version": env!("CARGO_PKG_VERSION") }, "capabilities": {
                "textDocumentSync": 1,
                "completionProvider": { "triggerCharacters": [".", ":"] },
                "definitionProvider": true,
                "referencesProvider": true,
                "hoverProvider": true,
                "documentSymbolProvider": true,
                "workspaceSymbolProvider": true,
            } });
        }
        self.index.pump();
        if method == "workspace/symbol" {
            let found = self.index.search(params["query"].as_str().unwrap_or(""), 200);
            return found
                .iter()
                .map(|(path, s, _)| json!({ "name": s.name, "kind": 13, "location": { "uri": crate::lsp::uri(path), "range": range(s.line, s.col, s.name.len()) } }))
                .collect();
        }
        let Some((path, text, language)) = self.document(params) else { return Value::Null };
        let cursor = byte(text, crate::lsp::offset(text, &params["position"]));
        match method {
            "textDocument/completion" => {
                let analysis = analyze::analyze(language, text);
                let request = complete::Request { lang: language, text, cursor, analysis: &analysis, index: &self.index, explicit: true };
                let items = complete::complete(&request, &mut Scorer::default()).map_or_else(Vec::new, |c| c.items);
                items.iter().enumerate().map(|(n, i)| json!({ "label": i.label, "detail": i.detail, "insertText": i.insert, "insertTextFormat": 2, "sortText": format!("{n:05}") })).collect()
            }
            "textDocument/definition" => self
                .index
                .definitions(word(text, cursor))
                .iter()
                .map(|(p, s)| json!({ "uri": crate::lsp::uri(p), "range": range(s.line, s.col, s.name.len()) }))
                .collect(),
            "textDocument/references" => {
                let name = word(text, cursor).to_string();
                let found = index::find_references(&self.root, &name, self.open.clone());
                found.iter().flatten().map(|r| json!({ "uri": crate::lsp::uri(&r.path), "range": range(r.line, r.col, name.encode_utf16().count()) })).collect()
            }
            "textDocument/hover" => self
                .index
                .definitions(word(text, cursor))
                .first()
                .map_or(Value::Null, |(_, s)| json!({ "contents": { "kind": "markdown", "value": format!("```{}\n{}\n```\n{}", language.id, s.signature, s.doc) } })),
            "textDocument/documentSymbol" => analyze::analyze(language, text)
                .symbols
                .iter()
                .map(|s| json!({ "name": s.name, "kind": 13, "location": { "uri": crate::lsp::uri(&path), "range": range(s.line, s.col, s.name.len()) } }))
                .collect(),
            _ => Value::Null,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_symbols_of_an_open_file() {
        let mut input = Vec::new();
        let uri = "file:///tmp/a.rs";
        for message in [
            json!({ "id": 1, "method": "initialize", "params": {} }),
            json!({ "method": "textDocument/didOpen", "params": { "textDocument": { "uri": uri, "text": "fn alpha() {}\n" } } }),
            json!({ "id": 2, "method": "textDocument/documentSymbol", "params": { "textDocument": { "uri": uri } } }),
            json!({ "method": "exit" }),
        ] {
            write(&mut input, &message).unwrap();
        }
        let mut output = Vec::new();
        serve(&mut input.as_slice(), &mut output).unwrap();
        assert!(String::from_utf8(output).unwrap().contains("\"alpha\""));
    }
}
