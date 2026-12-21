//! Checks run before a query: destructive statements without a WHERE clause and similar mistakes, with fixes.

use super::complete::{K, Tok, cte_names, find_table, lex, table_refs};
use super::{Catalog, Dialect, split};
use serde::Serialize;

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Fix {
    pub title: String,
    pub start: usize,
    pub end: usize,
    pub replacement: String,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Problem {
    pub code: &'static str,
    pub severity: &'static str,
    pub message: String,
    pub start: usize,
    pub end: usize,
    pub line: usize,
    pub col: usize,
    pub fix: Option<Fix>,
}

fn top_level(toks: &[Tok]) -> Vec<(usize, &Tok)> {
    let mut depth = 0i32;
    let mut out = Vec::new();
    for (i, t) in toks.iter().enumerate() {
        match t.text.as_str() {
            "(" => depth += 1,
            ")" => depth -= 1,
            _ if depth == 0 => out.push((i, t)),
            _ => {}
        }
    }
    out
}

fn has_top(toks: &[Tok], kw: &str) -> bool {
    top_level(toks).iter().any(|(_, t)| t.upper() == kw)
}

pub fn is_destructive(sql: &str, d: Dialect) -> Option<String> {
    let toks = lex(sql, d);
    let first = toks.first().map(Tok::upper).unwrap_or_default();
    match first.as_str() {
        "DELETE" | "UPDATE" if !has_top(&toks, "WHERE") => Some(format!("{first} without WHERE changes every row")),
        "DROP" | "TRUNCATE" => Some(format!("{first} permanently removes data")),
        "ALTER" if toks.iter().any(|t| t.upper() == "DROP") => Some("ALTER … DROP removes data".into()),
        _ => None,
    }
}

pub fn inspect(sql: &str, d: Dialect, cat: Option<&Catalog>) -> Vec<Problem> {
    let mut out = Vec::new();
    let line_col = |pos: usize| {
        let before = &sql[..pos.min(sql.len())];
        (before.matches('\n').count() + 1, before.len() - before.rfind('\n').map_or(0, |p| p + 1) + 1)
    };
    let mut push =
        |code: &'static str, severity: &'static str, message: String, start: usize, end: usize, fix: Option<Fix>| {
            let (line, col) = line_col(start);
            out.push(Problem { code, severity, message, start, end, line, col, fix });
        };
    for st in split::split(sql, d) {
        let base = st.start;
        let toks = lex(&st.text, d);
        let Some(first) = toks.first() else { continue };
        let head = first.upper();
        let at = |t: &Tok| (base + t.start, base + t.end);
        let (fs, fe) = at(first);
        match head.as_str() {
            "DELETE" | "UPDATE" if !has_top(&toks, "WHERE") && !toks.iter().any(|t| t.upper() == "CURRENT") => push(
                "no-where",
                "warning",
                format!("{head} without WHERE affects every row in the table"),
                fs,
                fe,
                None,
            ),
            "DROP" | "TRUNCATE" => {
                push("destructive", "info", format!("{head} cannot be undone outside a transaction"), fs, fe, None)
            }
            _ => {}
        }
        if head == "INSERT" {
            let top = top_level(&toks);
            if let Some(pos) = top.iter().position(|(_, t)| t.upper() == "INTO") {
                let after_name = top.iter().skip(pos + 1).find(|(_, t)| {
                    !matches!(t.kind, K::Word | K::Quoted) || t.upper() == "VALUES" || t.upper() == "SELECT"
                });
                if let Some((_, t)) = after_name
                    && (t.upper() == "VALUES" || t.upper() == "SELECT")
                    && !toks.iter().any(|x| x.text == "(" && x.start < t.start)
                {
                    push(
                        "insert-no-columns",
                        "warning",
                        "INSERT without a column list breaks when the table's columns change".into(),
                        fs,
                        fe,
                        None,
                    );
                }
            }
        }
        for (i, t) in toks.iter().enumerate() {
            let next = toks.get(i + 1);
            if matches!(t.text.as_str(), "=" | "<>" | "!=") && next.is_some_and(|n| n.upper() == "NULL") {
                let n = next.expect("checked");
                let repl = if t.text == "=" { "IS NULL" } else { "IS NOT NULL" };
                let (s, _) = at(t);
                let (_, e) = at(n);
                let is_set = toks[..i]
                    .iter()
                    .rev()
                    .find(|x| matches!(x.upper().as_str(), "SET" | "WHERE" | "ON" | "AND" | "OR" | "HAVING" | "WHEN"))
                    .is_some_and(|x| x.upper() == "SET");
                if !is_set {
                    push(
                        "null-compare",
                        "warning",
                        format!("`{} NULL` is never true; use {repl}", t.text),
                        s,
                        e,
                        Some(Fix { title: format!("Replace with {repl}"), start: s, end: e, replacement: repl.into() }),
                    );
                }
            }
            if t.upper() == "LIKE"
                && let Some(n) = next
                && n.kind == K::Str
                && !n.text.contains('%')
                && !n.text.contains('_')
            {
                let (s, e) = at(t);
                push(
                    "like-no-wildcard",
                    "info",
                    "LIKE without % or _ works like =".into(),
                    s,
                    e,
                    Some(Fix { title: "Replace with =".into(), start: s, end: e, replacement: "=".into() }),
                );
            }
            if t.upper() == "NOT"
                && next.is_some_and(|n| n.upper() == "IN")
                && toks.get(i + 2).is_some_and(|x| x.text == "(")
                && toks.get(i + 3).is_some_and(|x| x.upper() == "SELECT")
            {
                let (s, e) = at(t);
                push(
                    "not-in-subquery",
                    "info",
                    "NOT IN (SELECT …) returns no rows if the subquery yields a NULL; NOT EXISTS is safer".into(),
                    s,
                    e,
                    None,
                );
            }
            if t.text == "*" && i > 0 && toks[i - 1].upper() == "SELECT" && head == "SELECT" {
                let (s, e) = at(t);
                let fix = cat.and_then(|c| {
                    let refs = table_refs(&toks);
                    if refs.len() != 1 {
                        return None;
                    }
                    find_table(c, refs[0].schema.as_deref(), &refs[0].name)
                        .map(|tb| {
                            tb.columns
                                .iter()
                                .map(|c| d.quote_ident(&c.name).trim_matches(['"', '`']).to_string())
                                .collect::<Vec<_>>()
                                .join(", ")
                        })
                        .map(|cols| Fix { title: "Expand column list".into(), start: s, end: e, replacement: cols })
                });
                push("select-star", "info", "SELECT * fetches every column; list the ones you need".into(), s, e, fix);
            }
        }
        if head == "SELECT" || head == "WITH" {
            let top = top_level(&toks);
            let has_limit = top.iter().any(|(_, t)| t.upper() == "LIMIT");
            let has_order = top.iter().any(|(_, t)| t.upper() == "ORDER");
            if has_limit
                && !has_order
                && let Some((_, t)) = top.iter().find(|(_, t)| t.upper() == "LIMIT")
            {
                let (s, e) = at(t);
                push(
                    "limit-no-order",
                    "info",
                    "LIMIT without ORDER BY returns rows in no particular order".into(),
                    s,
                    e,
                    None,
                );
            }
            if let Some(from) = top.iter().position(|(_, t)| t.upper() == "FROM") {
                let clause_end = top
                    .iter()
                    .skip(from + 1)
                    .position(|(_, t)| {
                        matches!(
                            t.upper().as_str(),
                            "WHERE" | "GROUP" | "ORDER" | "LIMIT" | "HAVING" | "UNION" | "JOIN"
                        )
                    })
                    .map_or(top.len(), |p| p + from + 1);
                let commas = top[from + 1..clause_end].iter().filter(|(_, t)| t.text == ",").count();
                if commas > 0 && !has_top(&toks, "WHERE") {
                    let (s, e) = at(top[from].1);
                    push(
                        "cartesian",
                        "warning",
                        "Tables listed with commas and no WHERE produce a cartesian product".into(),
                        s,
                        e,
                        None,
                    );
                }
            }
        }
        if let Some(c) = cat {
            let ctes = cte_names(&toks);
            let refs = table_refs(&toks);
            for r in &refs {
                if ctes.iter().any(|x| x.eq_ignore_ascii_case(&r.name)) || r.name.starts_with('(') {
                    continue;
                }
                if find_table(c, r.schema.as_deref(), &r.name).is_none()
                    && (r.schema.is_none()
                        || c.schemas
                            .iter()
                            .any(|s| r.schema.as_deref().is_some_and(|x| s.name.eq_ignore_ascii_case(x))))
                {
                    push(
                        "unresolved-table",
                        "warning",
                        format!("Unknown table `{}`", r.name),
                        base + r.start,
                        base + r.end,
                        None,
                    );
                }
            }
            for w in toks.windows(3) {
                if w[1].text != "."
                    || !matches!(w[0].kind, K::Word | K::Quoted)
                    || !matches!(w[2].kind, K::Word | K::Quoted)
                {
                    continue;
                }
                let owner = w[0].ident();
                let col = w[2].ident();
                let Some(r) = refs.iter().find(|r| {
                    r.alias.as_deref().is_some_and(|a| a.eq_ignore_ascii_case(&owner))
                        || (r.alias.is_none() && r.name.eq_ignore_ascii_case(&owner))
                }) else {
                    continue;
                };
                if let Some(tb) = find_table(c, r.schema.as_deref(), &r.name)
                    && !tb.columns.is_empty()
                    && !tb.columns.iter().any(|x| x.name.eq_ignore_ascii_case(&col))
                    && col != "*"
                {
                    let (s, e) = at(&w[2]);
                    push(
                        "unresolved-column",
                        "warning",
                        format!("Table `{}` has no column `{col}`", tb.name),
                        s,
                        e,
                        None,
                    );
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_common_mistakes() {
        let cat = crate::db::complete::tests_catalog();
        let sql = "delete from users;\nselect * from users where email = null;\nselect u.nope from users u, orders o;\nselect * from missing limit 5;\nupdate users set email = null where id = 1";
        let p = inspect(sql, Dialect::Postgres, Some(&cat));
        let codes: Vec<&str> = p.iter().map(|x| x.code).collect();
        assert!(codes.contains(&"no-where"), "{codes:?}");
        assert!(codes.contains(&"null-compare"));
        assert!(codes.contains(&"select-star"));
        assert!(codes.contains(&"cartesian"));
        assert!(codes.contains(&"unresolved-column"));
        assert!(codes.contains(&"unresolved-table"));
        assert!(codes.contains(&"limit-no-order"));
        assert_eq!(p.iter().filter(|x| x.code == "null-compare").count(), 1);
        let nc = p.iter().find(|x| x.code == "null-compare").unwrap();
        assert_eq!(nc.line, 2);
        assert_eq!(nc.fix.as_ref().unwrap().replacement, "IS NULL");
        let star = p.iter().find(|x| x.code == "select-star").unwrap();
        assert_eq!(star.fix.as_ref().unwrap().replacement, "id, email");
        assert!(is_destructive("delete from t", Dialect::Generic).is_some());
        assert!(is_destructive("delete from t where (a = 1)", Dialect::Generic).is_none());
    }
}
