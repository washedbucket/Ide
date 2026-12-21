//! Exporting results as CSV, JSON, HTML or SQL and importing CSV, guessing column types for the new table.

use super::{Cell, Dialect, QueryResult};

pub const FORMATS: &[(&str, &str, &str)] = &[
    ("csv", "CSV", "csv"),
    ("tsv", "TSV", "tsv"),
    ("json", "JSON array", "json"),
    ("jsonl", "JSON lines", "jsonl"),
    ("sql", "SQL INSERT statements", "sql"),
    ("sql-batch", "SQL multi-row INSERT", "sql"),
    ("markdown", "Markdown table", "md"),
    ("html", "HTML table", "html"),
    ("xml", "XML", "xml"),
    ("text", "Plain text table", "txt"),
    ("xlsx", "Excel workbook", "xlsx"),
];

fn csv_field(s: &str, sep: char) -> String {
    if s.contains(sep) || s.contains('"') || s.contains('\n') || s.contains('\r') {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn json_value(c: &Cell) -> serde_json::Value {
    serde_json::to_value(c).unwrap_or(serde_json::Value::Null)
}

pub fn render(r: &QueryResult, format: &str, table: &str, dialect: Dialect, null_text: &str) -> Result<String, String> {
    let names: Vec<&str> = r.columns.iter().map(|c| c.name.as_str()).collect();
    let text = |c: &Cell| if matches!(c, Cell::Null) { null_text.to_string() } else { c.as_text() };
    let mut out = String::new();
    match format {
        "csv" | "tsv" => {
            let sep = if format == "csv" { ',' } else { '\t' };
            out.push_str(&names.iter().map(|n| csv_field(n, sep)).collect::<Vec<_>>().join(&sep.to_string()));
            out.push('\n');
            for row in &r.rows {
                out.push_str(&row.iter().map(|c| csv_field(&text(c), sep)).collect::<Vec<_>>().join(&sep.to_string()));
                out.push('\n');
            }
        }
        "json" | "jsonl" => {
            let objs: Vec<serde_json::Value> = r
                .rows
                .iter()
                .map(|row| {
                    serde_json::Value::Object(
                        names.iter().zip(row).map(|(n, c)| (n.to_string(), json_value(c))).collect(),
                    )
                })
                .collect();
            if format == "json" {
                out = serde_json::to_string_pretty(&objs).map_err(|e| e.to_string())?;
                out.push('\n');
            } else {
                for o in objs {
                    out.push_str(&o.to_string());
                    out.push('\n');
                }
            }
        }
        "sql" | "sql-batch" => {
            let t = if table.is_empty() { "exported" } else { table };
            let target = t.split('.').map(|p| dialect.quote_ident(p)).collect::<Vec<_>>().join(".");
            let cols = names.iter().map(|n| dialect.quote_ident(n)).collect::<Vec<_>>().join(", ");
            let values: Vec<String> = r
                .rows
                .iter()
                .map(|row| format!("({})", row.iter().map(|c| dialect.literal(c)).collect::<Vec<_>>().join(", ")))
                .collect();
            if format == "sql" {
                for v in values {
                    out.push_str(&format!("INSERT INTO {target} ({cols}) VALUES {v};\n"));
                }
            } else {
                for chunk in values.chunks(500) {
                    out.push_str(&format!("INSERT INTO {target} ({cols}) VALUES\n    {};\n", chunk.join(",\n    ")));
                }
            }
        }
        "markdown" => {
            let esc = |s: String| s.replace('|', "\\|").replace('\n', "<br>");
            out.push_str(&format!(
                "| {} |\n",
                names.iter().map(|n| esc(n.to_string())).collect::<Vec<_>>().join(" | ")
            ));
            out.push_str(&format!("|{}|\n", names.iter().map(|_| " --- ").collect::<Vec<_>>().join("|")));
            for row in &r.rows {
                out.push_str(&format!("| {} |\n", row.iter().map(|c| esc(text(c))).collect::<Vec<_>>().join(" | ")));
            }
        }
        "html" => {
            out.push_str("<table>\n  <thead><tr>");
            for n in &names {
                out.push_str(&format!("<th>{}</th>", html_escape(n)));
            }
            out.push_str("</tr></thead>\n  <tbody>\n");
            for row in &r.rows {
                out.push_str("    <tr>");
                for c in row {
                    out.push_str(&format!("<td>{}</td>", html_escape(&text(c))));
                }
                out.push_str("</tr>\n");
            }
            out.push_str("  </tbody>\n</table>\n");
        }
        "xml" => {
            let tag = |n: &str| {
                let t: String = n
                    .chars()
                    .map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' })
                    .collect();
                if t.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_') { t } else { format!("_{t}") }
            };
            out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<rows>\n");
            for row in &r.rows {
                out.push_str("  <row>\n");
                for (n, c) in names.iter().zip(row) {
                    let t = tag(n);
                    if matches!(c, Cell::Null) {
                        out.push_str(&format!("    <{t} null=\"true\"/>\n"));
                    } else {
                        out.push_str(&format!("    <{t}>{}</{t}>\n", html_escape(&c.as_text())));
                    }
                }
                out.push_str("  </row>\n");
            }
            out.push_str("</rows>\n");
        }
        "text" => {
            let cells: Vec<Vec<String>> =
                r.rows.iter().map(|row| row.iter().map(|c| text(c).replace('\n', "\\n")).collect()).collect();
            let widths: Vec<usize> = names
                .iter()
                .enumerate()
                .map(|(i, n)| {
                    cells.iter().map(|r| r[i].chars().count()).chain([n.chars().count()]).max().unwrap_or(0).min(80)
                })
                .collect();
            let line = |vals: Vec<String>| {
                vals.iter()
                    .zip(&widths)
                    .map(|(v, w)| {
                        let v: String = v.chars().take(*w).collect();
                        format!("{v}{}", " ".repeat(w.saturating_sub(v.chars().count())))
                    })
                    .collect::<Vec<_>>()
                    .join(" | ")
            };
            out.push_str(&line(names.iter().map(|s| s.to_string()).collect()));
            out.push('\n');
            out.push_str(&widths.iter().map(|w| "-".repeat(*w)).collect::<Vec<_>>().join("-+-"));
            out.push('\n');
            for row in cells {
                out.push_str(&line(row));
                out.push('\n');
            }
        }
        other => return Err(format!("unknown export format `{other}`")),
    }
    Ok(out)
}

pub fn parse_csv(text: &str, sep: char) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.trim_start_matches('\u{feff}').chars().peekable();
    let mut any = false;
    while let Some(c) = chars.next() {
        any = true;
        if quoted {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    field.push('"');
                    chars.next();
                } else {
                    quoted = false;
                }
            } else {
                field.push(c);
            }
            continue;
        }
        match c {
            '"' if field.is_empty() => quoted = true,
            c if c == sep => row.push(std::mem::take(&mut field)),
            '\r' => {}
            '\n' => {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
                any = false;
            }
            _ => field.push(c),
        }
    }
    if any || !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows
}

pub fn infer_type(values: &[&str], dialect: Dialect) -> &'static str {
    let non_empty: Vec<&&str> = values.iter().filter(|v| !v.is_empty()).collect();
    if non_empty.is_empty() {
        return "TEXT";
    }
    if non_empty.iter().all(|v| v.parse::<i64>().is_ok()) {
        return if dialect == Dialect::Sqlite { "INTEGER" } else { "BIGINT" };
    }
    if non_empty.iter().all(|v| v.parse::<f64>().is_ok()) {
        return if dialect == Dialect::Sqlite { "REAL" } else { "DOUBLE PRECISION" };
    }
    if non_empty.iter().all(|v| matches!(v.to_ascii_lowercase().as_str(), "true" | "false")) {
        return if dialect == Dialect::Sqlite { "INTEGER" } else { "BOOLEAN" };
    }
    "TEXT"
}

pub fn import_statements(
    rows: &[Vec<String>],
    table: &str,
    header: bool,
    create: bool,
    dialect: Dialect,
    empty_as_null: bool,
) -> Result<(Vec<String>, usize), String> {
    let Some(first) = rows.first() else {
        return Err("the file is empty".into());
    };
    let names: Vec<String> =
        if header { first.clone() } else { (1..=first.len()).map(|i| format!("column{i}")).collect() };
    let data = if header { &rows[1..] } else { rows };
    let target = table.split('.').map(|p| dialect.quote_ident(p)).collect::<Vec<_>>().join(".");
    let cols = names.iter().map(|n| dialect.quote_ident(n)).collect::<Vec<_>>().join(", ");
    let mut out = Vec::new();
    let mut types = Vec::new();
    if create {
        let defs: Vec<String> = names
            .iter()
            .enumerate()
            .map(|(i, n)| {
                let sample: Vec<&str> = data.iter().take(1000).filter_map(|r| r.get(i).map(String::as_str)).collect();
                let ty = infer_type(&sample, dialect);
                types.push(ty);
                format!("{} {ty}", dialect.quote_ident(n))
            })
            .collect();
        out.push(format!("CREATE TABLE {target} ({})", defs.join(", ")));
    }
    let mut count = 0;
    for chunk in data.chunks(500) {
        let values: Vec<String> = chunk
            .iter()
            .filter(|r| !(r.len() == 1 && r[0].is_empty()))
            .map(|r| {
                let vals: Vec<String> = (0..names.len())
                    .map(|i| {
                        let v = r.get(i).map(String::as_str).unwrap_or("");
                        if v.is_empty() && empty_as_null {
                            return "NULL".into();
                        }
                        match types.get(i) {
                            Some(&"INTEGER") | Some(&"BIGINT") | Some(&"REAL") | Some(&"DOUBLE PRECISION")
                                if v.parse::<f64>().is_ok() =>
                            {
                                v.to_string()
                            }
                            Some(&"BOOLEAN") => v.to_ascii_uppercase(),
                            _ => dialect.string_literal(v),
                        }
                    })
                    .collect();
                format!("({})", vals.join(", "))
            })
            .collect();
        if values.is_empty() {
            continue;
        }
        count += values.len();
        out.push(format!("INSERT INTO {target} ({cols}) VALUES {}", values.join(", ")));
    }
    Ok((out, count))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Column;

    fn sample() -> QueryResult {
        QueryResult {
            columns: vec![
                Column { name: "id".into(), type_name: "int".into() },
                Column { name: "name".into(), type_name: "text".into() },
            ],
            rows: vec![vec![Cell::Int(1), Cell::Text("a,\"b\"".into())], vec![Cell::Int(2), Cell::Null]],
            ..Default::default()
        }
    }

    #[test]
    fn renders_formats() {
        let r = sample();
        assert_eq!(render(&r, "csv", "", Dialect::Generic, "").unwrap(), "id,name\n1,\"a,\"\"b\"\"\"\n2,\n");
        let json = render(&r, "json", "", Dialect::Generic, "").unwrap();
        assert!(json.contains("\"name\": null"));
        let sql = render(&r, "sql", "public.t", Dialect::Postgres, "").unwrap();
        assert!(sql.starts_with("INSERT INTO \"public\".\"t\" (\"id\", \"name\") VALUES (1, 'a,\"b\"');"));
        assert!(render(&r, "markdown", "", Dialect::Generic, "NULL").unwrap().contains("| 2 | NULL |"));
        assert!(render(&r, "html", "", Dialect::Generic, "").unwrap().contains("<td>a,&quot;b&quot;</td>"));
        assert!(render(&r, "xml", "", Dialect::Generic, "").unwrap().contains("<name null=\"true\"/>"));
        assert!(render(&r, "text", "", Dialect::Generic, "").unwrap().contains("id | name"));
    }

    #[test]
    fn csv_roundtrip_and_import() {
        let rows = parse_csv("id,name,score\n1,\"x, \"\"y\"\"\",2.5\n2,,3\n", ',');
        assert_eq!(rows[1], vec!["1", "x, \"y\"", "2.5"]);
        let (stmts, n) = import_statements(&rows, "people", true, true, Dialect::Sqlite, true).unwrap();
        assert_eq!(n, 2);
        assert!(stmts[0].contains("\"id\" INTEGER") && stmts[0].contains("\"score\" REAL"));
        assert!(stmts[1].contains("(2, NULL, 3)"), "{}", stmts[1]);
    }
}
