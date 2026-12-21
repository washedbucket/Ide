//! SQL completion: a small SQL lexer, the tables and aliases a query names (common table expressions included) and
//! the keywords, columns and joins that fit where the cursor is.

use super::{Catalog, Dialect, Table};
use crate::lang::fuzzy::Scorer;
use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum K {
    Word,
    Quoted,
    Str,
    Num,
    Punct,
    Param,
}

#[derive(Clone, Debug)]
pub struct Tok {
    pub kind: K,
    pub text: String,
    pub start: usize,
    pub end: usize,
}

impl Tok {
    pub fn upper(&self) -> String {
        if self.kind == K::Word { self.text.to_ascii_uppercase() } else { String::new() }
    }

    pub fn ident(&self) -> String {
        match self.kind {
            K::Quoted => {
                let q = self.text.chars().next().unwrap_or('"');
                let close = if q == '[' { ']' } else { q };
                self.text[1..self.text.len().saturating_sub(1)].replace(&format!("{close}{close}"), &close.to_string())
            }
            _ => self.text.clone(),
        }
    }
}

pub fn lex(sql: &str, d: Dialect) -> Vec<Tok> {
    let b = sql.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        let st = i;
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if c == b'-' && b.get(i + 1) == Some(&b'-') || c == b'#' && d == Dialect::Mysql {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if c == b'/' && b.get(i + 1) == Some(&b'*') {
            i = sql[i + 2..].find("*/").map_or(b.len(), |p| i + 2 + p + 2);
            continue;
        }
        let kind = if c == b'\'' {
            let mut j = i + 1;
            while j < b.len() {
                if b[j] == b'\\' && d == Dialect::Mysql {
                    j += 2;
                    continue;
                }
                if b[j] == b'\'' {
                    if b.get(j + 1) == Some(&b'\'') {
                        j += 2;
                        continue;
                    }
                    break;
                }
                j += 1;
            }
            i = (j + 1).min(b.len());
            K::Str
        } else if c == b'"' || c == b'`' || (c == b'[' && d == Dialect::Sqlite) {
            let close = if c == b'[' { b']' } else { c };
            let mut j = i + 1;
            while j < b.len() {
                if b[j] == close {
                    if b.get(j + 1) == Some(&close) && close != b']' {
                        j += 2;
                        continue;
                    }
                    break;
                }
                j += 1;
            }
            i = (j + 1).min(b.len());
            K::Quoted
        } else if c == b'$' && d != Dialect::Mysql && sql[i..].starts_with("$$") {
            i = sql[i + 2..].find("$$").map_or(b.len(), |p| i + 2 + p + 2);
            K::Str
        } else if c.is_ascii_digit() {
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'.') {
                i += 1;
            }
            K::Num
        } else if c.is_ascii_alphabetic() || c == b'_' || c >= 0x80 {
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_' || b[i] == b'$' || b[i] >= 0x80) {
                i += 1;
            }
            K::Word
        } else if (c == b':' || c == b'@')
            && b.get(i + 1).is_some_and(|x| x.is_ascii_alphabetic())
            && !(i > 0 && b[i - 1] == b':')
        {
            i += 1;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            K::Param
        } else {
            let two = sql.get(i..i + 2).unwrap_or("");
            i += if ["<=", ">=", "<>", "!=", "::", "||"].contains(&two) { 2 } else { 1 };
            K::Punct
        };
        out.push(Tok { kind, text: sql[st..i].to_string(), start: st, end: i });
    }
    out
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TableRef {
    pub schema: Option<String>,
    pub name: String,
    pub alias: Option<String>,
    pub start: usize,
    pub end: usize,
}

const STOP: &[&str] = &[
    "WHERE",
    "GROUP",
    "ORDER",
    "HAVING",
    "LIMIT",
    "OFFSET",
    "UNION",
    "EXCEPT",
    "INTERSECT",
    "ON",
    "USING",
    "JOIN",
    "LEFT",
    "RIGHT",
    "INNER",
    "FULL",
    "CROSS",
    "NATURAL",
    "SET",
    "VALUES",
    "SELECT",
    "RETURNING",
    "WINDOW",
    "FOR",
    "OUTER",
    "LATERAL",
    "AS",
    "DEFAULT",
    "FETCH",
    "WITH",
];

pub fn table_refs(toks: &[Tok]) -> Vec<TableRef> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < toks.len() {
        let u = toks[i].upper();
        let after_list = matches!(u.as_str(), "FROM" | "JOIN" | "UPDATE" | "INTO" | "TABLE");
        if !after_list {
            i += 1;
            continue;
        }
        let in_from = u == "FROM";
        i += 1;
        loop {
            if i < toks.len() && toks[i].upper() == "ONLY" {
                i += 1;
            }
            if i >= toks.len()
                || !matches!(toks[i].kind, K::Word | K::Quoted)
                || STOP.contains(&toks[i].upper().as_str())
            {
                break;
            }
            let start = toks[i].start;
            let mut parts = vec![toks[i].ident()];
            let mut end = toks[i].end;
            i += 1;
            while i + 1 < toks.len() && toks[i].text == "." && matches!(toks[i + 1].kind, K::Word | K::Quoted) {
                parts.push(toks[i + 1].ident());
                end = toks[i + 1].end;
                i += 2;
            }
            if i < toks.len() && toks[i].text == "(" {
                break;
            }
            let name = parts.pop().unwrap_or_default();
            let schema = parts.pop();
            let mut alias = None;
            if i < toks.len() && toks[i].upper() == "AS" {
                i += 1;
            }
            if i < toks.len()
                && matches!(toks[i].kind, K::Word | K::Quoted)
                && !STOP.contains(&toks[i].upper().as_str())
                && !matches!(toks[i].upper().as_str(), "WHERE" | "ORDER")
            {
                alias = Some(toks[i].ident());
                i += 1;
            }
            out.push(TableRef { schema, name, alias, start, end });
            if in_from && i < toks.len() && toks[i].text == "," {
                i += 1;
                continue;
            }
            break;
        }
    }
    out
}

pub fn cte_names(toks: &[Tok]) -> Vec<String> {
    let mut out = Vec::new();
    for w in toks.windows(3) {
        if matches!(w[0].kind, K::Word | K::Quoted) && w[1].upper() == "AS" && w[2].text == "(" {
            out.push(w[0].ident());
        }
    }
    out
}

pub fn find_table<'a>(cat: &'a Catalog, schema: Option<&str>, name: &str) -> Option<&'a Table> {
    let eq = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
    cat.schemas
        .iter()
        .filter(|s| schema.is_none_or(|x| eq(&s.name, x)))
        .flat_map(|s| s.tables.iter())
        .find(|t| eq(&t.name, name))
}

#[derive(Clone, Debug, Serialize)]
pub struct Item {
    pub label: String,
    pub kind: String,
    pub detail: String,
    pub insert: String,
    pub score: i32,
}

const SQL_KEYWORDS: &[&str] = &[
    "SELECT",
    "FROM",
    "WHERE",
    "AND",
    "OR",
    "NOT",
    "IN",
    "IS NULL",
    "IS NOT NULL",
    "LIKE",
    "BETWEEN",
    "EXISTS",
    "JOIN",
    "LEFT JOIN",
    "RIGHT JOIN",
    "INNER JOIN",
    "FULL JOIN",
    "CROSS JOIN",
    "ON",
    "GROUP BY",
    "ORDER BY",
    "HAVING",
    "LIMIT",
    "OFFSET",
    "DISTINCT",
    "AS",
    "CASE",
    "WHEN",
    "THEN",
    "ELSE",
    "END",
    "UNION",
    "UNION ALL",
    "INSERT INTO",
    "VALUES",
    "UPDATE",
    "SET",
    "DELETE FROM",
    "CREATE TABLE",
    "ALTER TABLE",
    "DROP TABLE",
    "CREATE INDEX",
    "PRIMARY KEY",
    "FOREIGN KEY",
    "REFERENCES",
    "DEFAULT",
    "NULL",
    "TRUE",
    "FALSE",
    "WITH",
    "RETURNING",
    "ASC",
    "DESC",
    "COUNT",
    "SUM",
    "AVG",
    "MIN",
    "MAX",
    "COALESCE",
    "CAST",
    "BEGIN",
    "COMMIT",
    "ROLLBACK",
    "EXPLAIN",
    "TRUNCATE",
];

const FUNCTIONS: &[(&str, &str)] = &[
    ("count", "count(*)"),
    ("sum", "sum(expr)"),
    ("avg", "avg(expr)"),
    ("min", "min(expr)"),
    ("max", "max(expr)"),
    ("coalesce", "coalesce(a, b, ...)"),
    ("nullif", "nullif(a, b)"),
    ("lower", "lower(text)"),
    ("upper", "upper(text)"),
    ("length", "length(text)"),
    ("substring", "substring(text, from, len)"),
    ("trim", "trim(text)"),
    ("replace", "replace(text, from, to)"),
    ("concat", "concat(a, b, ...)"),
    ("round", "round(n, digits)"),
    ("abs", "abs(n)"),
    ("now", "now()"),
    ("current_date", "current_date"),
    ("date_trunc", "date_trunc(unit, ts)"),
    ("extract", "extract(field FROM ts)"),
    ("row_number", "row_number() OVER (...)"),
    ("rank", "rank() OVER (...)"),
    ("string_agg", "string_agg(expr, sep)"),
    ("group_concat", "group_concat(expr)"),
    ("json_extract", "json_extract(json, path)"),
    ("to_char", "to_char(value, format)"),
    ("strftime", "strftime(format, time)"),
    ("ifnull", "ifnull(a, b)"),
    ("date", "date(value)"),
];

fn ctx_keyword(toks: &[Tok]) -> String {
    for t in toks.iter().rev() {
        let u = t.upper();
        if matches!(
            u.as_str(),
            "SELECT"
                | "FROM"
                | "JOIN"
                | "WHERE"
                | "ON"
                | "BY"
                | "SET"
                | "INTO"
                | "UPDATE"
                | "HAVING"
                | "VALUES"
                | "TABLE"
                | "AND"
                | "OR"
                | "RETURNING"
                | "USING"
                | "DELETE"
        ) {
            return u;
        }
        if t.text == ";" {
            return String::new();
        }
    }
    String::new()
}

pub fn complete(sql: &str, offset: usize, d: Dialect, cat: &Catalog) -> (usize, Vec<Item>) {
    let offset = offset.min(sql.len());
    let stmt = super::split::statement_at(sql, d, offset);
    let (base, text) = match &stmt {
        Some(s) if offset >= s.start && offset <= s.end + 1 => {
            (s.start, &sql[s.start..sql.len().min(s.end.max(offset))])
        }
        _ => (offset, ""),
    };
    let local = offset - base;
    let before = &text[..local.min(text.len())];
    let word_start = before.rfind(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$')).map_or(0, |p| p + 1);
    let prefix = &before[word_start..];
    let all = lex(text, d);
    let prev: Vec<Tok> = lex(&before[..word_start], d);
    let refs = table_refs(&all);
    let ctes = cte_names(&all);
    let mut items: Vec<Item> = Vec::new();
    let mut add = |label: String, kind: &str, detail: String, insert: String, boost: i32| {
        items.push(Item { label, kind: kind.into(), detail, insert, score: boost })
    };
    let dotted = prev.last().is_some_and(|t| t.text == ".");
    if dotted {
        let qual = prev.iter().rev().nth(1).map(Tok::ident).unwrap_or_default();
        let table = refs
            .iter()
            .find(|r| {
                r.alias.as_deref().is_some_and(|a| a.eq_ignore_ascii_case(&qual)) || r.name.eq_ignore_ascii_case(&qual)
            })
            .and_then(|r| find_table(cat, r.schema.as_deref(), &r.name));
        if let Some(t) = table {
            for c in &t.columns {
                add(
                    c.name.clone(),
                    "field",
                    format!("{}{}", c.data_type, if c.primary_key { " · PK" } else { "" }),
                    c.name.clone(),
                    90,
                );
            }
        }
        if let Some(s) = cat.schemas.iter().find(|s| s.name.eq_ignore_ascii_case(&qual)) {
            for t in &s.tables {
                add(t.name.clone(), "class", t.kind.clone(), t.name.clone(), 80);
            }
        }
        return (base + word_start, rank(items, prefix));
    }
    let ctx = ctx_keyword(&prev);
    let wants_tables = matches!(ctx.as_str(), "FROM" | "JOIN" | "INTO" | "UPDATE" | "TABLE" | "DELETE");
    if wants_tables {
        for s in &cat.schemas {
            for t in &s.tables {
                let detail = format!(
                    "{} · {}{}",
                    t.kind,
                    s.name,
                    t.row_estimate.map(|n| format!(" · ~{n} rows")).unwrap_or_default()
                );
                add(t.name.clone(), "class", detail, t.name.clone(), 95);
            }
            add(s.name.clone(), "namespace", "schema".into(), s.name.clone(), 40);
        }
        for c in &ctes {
            add(c.clone(), "class", "CTE".into(), c.clone(), 96);
        }
        if ctx == "JOIN" {
            join_suggestions(&refs, cat, d, &mut add);
        }
    } else if matches!(
        ctx.as_str(),
        "SELECT" | "WHERE" | "ON" | "BY" | "SET" | "HAVING" | "AND" | "OR" | "RETURNING" | "USING"
    ) {
        for r in &refs {
            if let Some(t) = find_table(cat, r.schema.as_deref(), &r.name) {
                let owner = r.alias.clone().unwrap_or_else(|| r.name.clone());
                for c in &t.columns {
                    let insert = if refs.len() > 1 { format!("{owner}.{}", c.name) } else { c.name.clone() };
                    add(c.name.clone(), "field", format!("{} · {}", c.data_type, owner), insert, 92);
                }
            }
        }
        for (f, sig) in FUNCTIONS {
            add(f.to_string(), "function", sig.to_string(), format!("{f}("), 30);
        }
        if ctx == "SELECT" && refs.is_empty() {
            add("*".into(), "keyword", "all columns".into(), "*".into(), 10);
        }
    }
    for k in SQL_KEYWORDS {
        add(k.to_string(), "keyword", String::new(), k.to_string(), 0);
    }
    if prev.is_empty() {
        add("sel".into(), "snippet", "SELECT * FROM …".into(), "SELECT * FROM ".into(), 20);
        add(
            "ins".into(),
            "snippet",
            "INSERT INTO … VALUES".into(),
            "INSERT INTO table (columns) VALUES ();".into(),
            20,
        );
        add(
            "upd".into(),
            "snippet",
            "UPDATE … SET … WHERE".into(),
            "UPDATE table SET column = value WHERE condition;".into(),
            20,
        );
    }
    (base + word_start, rank(items, prefix))
}

fn join_suggestions(
    refs: &[TableRef],
    cat: &Catalog,
    d: Dialect,
    add: &mut impl FnMut(String, &str, String, String, i32),
) {
    let Some(last_known) = refs.iter().rev().find(|r| find_table(cat, r.schema.as_deref(), &r.name).is_some()) else {
        return;
    };
    let left = find_table(cat, last_known.schema.as_deref(), &last_known.name).expect("checked");
    let lname = last_known.alias.clone().unwrap_or_else(|| last_known.name.clone());
    for s in &cat.schemas {
        for t in &s.tables {
            for f in &t.foreign_keys {
                if f.ref_table.eq_ignore_ascii_case(&left.name) {
                    let alias = short_alias(&t.name);
                    let on = f
                        .columns
                        .iter()
                        .zip(&f.ref_columns)
                        .map(|(a, b)| format!("{alias}.{a} = {lname}.{b}"))
                        .collect::<Vec<_>>()
                        .join(" AND ");
                    add(
                        format!("{} {alias} ON {on}", t.name),
                        "snippet",
                        format!("foreign key {}", f.name),
                        format!("{} {alias} ON {on}", d.quote_ident(&t.name).trim_matches(['"', '`'])),
                        99,
                    );
                }
            }
        }
    }
    for f in &left.foreign_keys {
        let alias = short_alias(&f.ref_table);
        let on = f
            .columns
            .iter()
            .zip(&f.ref_columns)
            .map(|(a, b)| format!("{alias}.{b} = {lname}.{a}"))
            .collect::<Vec<_>>()
            .join(" AND ");
        add(
            format!("{} {alias} ON {on}", f.ref_table),
            "snippet",
            format!("foreign key {}", f.name),
            format!("{} {alias} ON {on}", f.ref_table),
            99,
        );
    }
}

fn short_alias(name: &str) -> String {
    let parts: Vec<&str> = name.split('_').filter(|p| !p.is_empty()).collect();
    let a: String = if parts.len() > 1 {
        parts.iter().filter_map(|p| p.chars().next()).collect()
    } else {
        name.chars().take(1).collect()
    };
    a.to_lowercase()
}

fn rank(items: Vec<Item>, prefix: &str) -> Vec<Item> {
    let mut scorer = Scorer::default();
    let mut seen = std::collections::HashSet::new();
    let mut out: Vec<Item> = items
        .into_iter()
        .filter_map(|mut it| {
            if !seen.insert((it.label.to_lowercase(), it.kind.clone(), it.insert.clone())) {
                return None;
            }
            if prefix.is_empty() {
                return Some(it);
            }
            let m = scorer.score(prefix, &it.label)?;
            it.score += m.score * 4;
            Some(it)
        })
        .collect();
    out.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.label.len().cmp(&b.label.len())));
    out.truncate(200);
    out
}

#[cfg(test)]
pub fn tests_catalog() -> Catalog {
    use crate::db::{ColumnInfo, ForeignKey, Schema};
    let col = |n: &str, pk: bool| ColumnInfo {
        name: n.into(),
        data_type: "int".into(),
        primary_key: pk,
        ..Default::default()
    };
    Catalog {
        schemas: vec![Schema {
            name: "public".into(),
            tables: vec![
                Table {
                    name: "users".into(),
                    kind: "table".into(),
                    columns: vec![col("id", true), col("email", false)],
                    ..Default::default()
                },
                Table {
                    name: "orders".into(),
                    kind: "table".into(),
                    columns: vec![col("id", true), col("user_id", false), col("total", false)],
                    foreign_keys: vec![ForeignKey {
                        name: "orders_user_fk".into(),
                        columns: vec!["user_id".into()],
                        ref_table: "users".into(),
                        ref_columns: vec!["id".into()],
                        ..Default::default()
                    }],
                    ..Default::default()
                },
            ],
            ..Default::default()
        }],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_tables_and_aliases() {
        let toks = lex(
            "select * from public.users u, \"weird name\" w join orders as o on o.user_id = u.id where 1=1",
            Dialect::Postgres,
        );
        let refs = table_refs(&toks);
        assert_eq!(refs.len(), 3, "{refs:?}");
        assert_eq!(refs[0].schema.as_deref(), Some("public"));
        assert_eq!(refs[0].alias.as_deref(), Some("u"));
        assert_eq!(refs[1].name, "weird name");
        assert_eq!(refs[2].alias.as_deref(), Some("o"));
    }

    #[test]
    fn completes_by_context() {
        let cat = tests_catalog();
        let sql = "select u. from users u";
        let (_, items) = complete(sql, 9, Dialect::Postgres, &cat);
        assert_eq!(items[0].kind, "field");
        assert!(items.iter().any(|i| i.label == "email"));
        let (_, items) = complete("select * from us", 16, Dialect::Postgres, &cat);
        assert_eq!(items[0].label, "users");
        let sql = "select * from users u join ";
        let (_, items) = complete(sql, sql.len(), Dialect::Postgres, &cat);
        assert!(
            items.iter().any(|i| i.insert == "orders o ON o.user_id = u.id"),
            "{:?}",
            items.iter().take(5).map(|i| &i.insert).collect::<Vec<_>>()
        );
        let sql = "select to from orders where ";
        let (start, items) = complete(sql, 9, Dialect::Postgres, &cat);
        assert_eq!(start, 7);
        assert_eq!(items[0].label, "total");
    }
}
