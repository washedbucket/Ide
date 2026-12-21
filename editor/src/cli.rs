//! The `cascade-ide` command line: answers queries about a project from the terminal when the IDE is started with
//! command-line arguments instead of opening a window.

use crate::db::{export, inspect, session, source, split};
use std::io::Read;

const USAGE: &str = "usage:
  cascade-ide sources [--json]
  cascade-ide lsp       the built-in language engine as a language server on standard input and output
  cascade-ide mcp       the data sources as a Model Context Protocol server on standard input and output
  cascade-ide query -s <source id or name> [-f table|csv|tsv|json|jsonl|markdown] [--max N] [--yes] <SQL | ->

The password comes from the system keychain, the source's password variable, ~/.pgpass, or CASCADE_IDE_DB_PASSWORD.";

pub fn wants_cli() -> bool {
    matches!(std::env::args().nth(1).as_deref(), Some("query" | "sources" | "mcp" | "lsp" | "--help-cli"))
}

pub fn run() -> i32 {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let root = std::env::current_dir().ok();
    let (list, errors) = source::load(root.as_deref());
    for e in errors {
        eprintln!("warning: {e}");
    }
    match args.first().map(String::as_str) {
        Some("sources") => {
            if args.iter().any(|a| a == "--json") {
                println!("{}", serde_json::to_string_pretty(&list).unwrap_or_default());
            } else {
                for s in &list {
                    println!("{:<24} {:<10} {}", s.id, format!("{:?}", s.kind).to_lowercase(), s.label());
                }
            }
            0
        }
        Some("lsp") => match crate::lsp_server::run() {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("error: {e}");
                1
            }
        },
        Some("mcp") => match mcp(list) {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("error: {e}");
                1
            }
        },
        Some("query") => match query(&args[1..], &list) {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("error: {e}");
                1
            }
        },
        _ => {
            println!("{USAGE}");
            0
        }
    }
}

fn query(args: &[String], list: &[source::DataSource]) -> Result<(), String> {
    let (mut src_name, mut format, mut max, mut yes, mut sql) = (None, "table".to_string(), 1000usize, false, None);
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-s" | "--source" => {
                i += 1;
                src_name = args.get(i).cloned();
            }
            "-f" | "--format" => {
                i += 1;
                format = args.get(i).cloned().unwrap_or_default();
            }
            "--max" => {
                i += 1;
                max = args.get(i).and_then(|m| m.parse().ok()).ok_or("--max needs a number")?;
            }
            "--yes" | "-y" => yes = true,
            other => sql = Some(other.to_string()),
        }
        i += 1;
    }
    let name = src_name.ok_or(USAGE)?;
    let src = list
        .iter()
        .find(|s| s.id == name || s.name == name)
        .ok_or_else(|| format!("no data source {name}; run `cascade-ide sources`"))?;
    let mut text = sql.ok_or(USAGE)?;
    if text == "-" {
        text.clear();
        std::io::stdin().read_to_string(&mut text).map_err(|e| e.to_string())?;
    }
    let dialect = src.kind.dialect();
    let stmts: Vec<String> = if src.kind.is_sql() {
        split::split(&text, dialect).into_iter().map(|s| s.text).collect()
    } else {
        vec![text.trim().to_string()]
    };
    if src.production && !yes {
        let reasons: Vec<String> = stmts.iter().filter_map(|s| inspect::is_destructive(s, dialect)).collect();
        if !reasons.is_empty() {
            return Err(format!(
                "{} is marked as production: {}. Pass --yes to run anyway",
                src.label(),
                reasons.join("; ")
            ));
        }
    }
    let pw = src.resolve_password(std::env::var("CASCADE_IDE_DB_PASSWORD").ok());
    let (mut d, _tunnel) = session::open_driver(src, pw.as_deref())?;
    for st in stmts {
        let r = d.execute(&st, max)?;
        if r.columns.is_empty() {
            eprintln!("ok{}", r.affected.map(|a| format!(", {a} row(s) affected")).unwrap_or_default());
            continue;
        }
        let fmt = if format == "table" { "text" } else { format.as_str() };
        print!("{}", export::render(&r, fmt, "result", dialect, "NULL")?);
        if r.truncated {
            eprintln!("(truncated to {max} rows; use --max)");
        }
    }
    Ok(())
}

/// `cascade-ide mcp`: the project's data sources for an agent. A source marked as production refuses destructive
/// statements unless the call says `confirm: true`, as `query --yes` does.
fn mcp(list: Vec<source::DataSource>) -> std::io::Result<()> {
    use extras::mcp::{Tool, capped, serve_stdio, text};
    use serde_json::{Value, json};
    let source = json!({ "type": "string", "description": "A data source id or name (from sources)." });
    let tools = [
        Tool {
            name: "sources",
            description: "The data sources of this project: id, kind, address, and whether each is production.",
            schema: json!({ "type": "object", "properties": {} }),
        },
        Tool {
            name: "query",
            description: "Run SQL (or the source's own query language) and get the rows as Markdown. Several statements run in order.",
            schema: json!({ "type": "object", "properties": { "source": source, "sql": { "type": "string" }, "max": { "type": "integer", "minimum": 1, "maximum": 10000 }, "confirm": { "type": "boolean", "description": "Run destructive statements on a production source." } }, "required": ["source", "sql"] }),
        },
        Tool {
            name: "tables",
            description: "The tables and views of a schema (the current one when left out), with their columns.",
            schema: json!({ "type": "object", "properties": { "source": source, "schema": { "type": "string" } }, "required": ["source"] }),
        },
    ];
    serve_stdio("cascade-ide-db", env!("CARGO_PKG_VERSION"), &tools, |tool, arguments: &Value| {
        if tool == "sources" {
            return Ok(list
                .iter()
                .map(|s| {
                    format!("{} {:?} {}{}\n", s.id, s.kind, s.label(), if s.production { " (production)" } else { "" })
                })
                .collect());
        }
        let name = text(arguments, "source")?;
        let src =
            list.iter().find(|s| s.id == name || s.name == name).ok_or_else(|| format!("no data source {name}"))?;
        let pw = src.resolve_password(std::env::var("CASCADE_IDE_DB_PASSWORD").ok());
        let (mut d, _tunnel) = session::open_driver(src, pw.as_deref())?;
        if tool == "tables" {
            let schema = match arguments.get("schema").and_then(Value::as_str) {
                Some(s) => s.to_string(),
                None => d.current_schema()?,
            };
            let catalog = d.catalog(&schema)?;
            let mut out = String::new();
            for t in catalog.schemas.iter().flat_map(|s| &s.tables) {
                let columns: Vec<String> = t.columns.iter().map(|c| format!("{} {}", c.name, c.data_type)).collect();
                out += &format!("{} ({}): {}\n", t.name, t.kind, columns.join(", "));
            }
            return Ok(capped(out, 64 << 10));
        }
        let sql = text(arguments, "sql")?;
        let max = arguments.get("max").and_then(Value::as_u64).unwrap_or(200).clamp(1, 10_000) as usize;
        let dialect = src.kind.dialect();
        let stmts: Vec<String> = if src.kind.is_sql() {
            split::split(sql, dialect).into_iter().map(|s| s.text).collect()
        } else {
            vec![sql.trim().to_string()]
        };
        if src.production && !arguments.get("confirm").and_then(Value::as_bool).unwrap_or(false) {
            let reasons: Vec<String> = stmts.iter().filter_map(|s| inspect::is_destructive(s, dialect)).collect();
            if !reasons.is_empty() {
                return Err(format!(
                    "{} is marked as production: {}. Call again with confirm: true to run anyway",
                    src.label(),
                    reasons.join("; ")
                ));
            }
        }
        let mut out = String::new();
        for st in stmts {
            let r = d.execute(&st, max)?;
            if r.columns.is_empty() {
                out += &format!("ok{}\n", r.affected.map(|a| format!(", {a} row(s) affected")).unwrap_or_default());
                continue;
            }
            out += &export::render(&r, "markdown", "result", dialect, "NULL")?;
            if r.truncated {
                out += &format!("\n(truncated to {max} rows)\n");
            }
        }
        Ok(capped(out, 64 << 10))
    })
}
