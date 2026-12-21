//! SQL formatting: keywords, clauses and comma lists laid out on lines with consistent indentation.

use super::Dialect;

#[derive(Clone, Copy, PartialEq, Debug)]
enum T {
    Word,
    Str,
    Num,
    Comment,
    LineComment,
    Punct,
    Space,
}

fn tokens(sql: &str, d: Dialect) -> Vec<(T, String)> {
    let b = sql.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        let start = i;
        let kind = if c.is_ascii_whitespace() {
            while i < b.len() && b[i].is_ascii_whitespace() {
                i += 1;
            }
            T::Space
        } else if c == b'-' && b.get(i + 1) == Some(&b'-') || c == b'#' && d == Dialect::Mysql {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
            T::LineComment
        } else if c == b'/' && b.get(i + 1) == Some(&b'*') {
            i = sql[i + 2..].find("*/").map_or(b.len(), |p| i + 2 + p + 2);
            T::Comment
        } else if c == b'\'' || c == b'"' || c == b'`' {
            let mut j = i + 1;
            while j < b.len() {
                if b[j] == b'\\' && d == Dialect::Mysql {
                    j += 2;
                    continue;
                }
                if b[j] == c {
                    if b.get(j + 1) == Some(&c) {
                        j += 2;
                        continue;
                    }
                    break;
                }
                j += 1;
            }
            i = (j + 1).min(b.len());
            T::Str
        } else if c == b'$' && d == Dialect::Postgres && sql[i..].starts_with("$$") {
            i = sql[i + 2..].find("$$").map_or(b.len(), |p| i + 2 + p + 2);
            T::Str
        } else if c.is_ascii_digit() {
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'.') {
                i += 1;
            }
            T::Num
        } else if c.is_ascii_alphabetic() || c == b'_' || c >= 0x80 {
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_' || b[i] == b'$' || b[i] >= 0x80) {
                i += 1;
            }
            T::Word
        } else {
            let two = sql.get(i..i + 2).unwrap_or("");
            i += if ["<=", ">=", "<>", "!=", "::", "||", "->", "=>"].contains(&two) { 2 } else { 1 };
            if two == "->" && b.get(i) == Some(&b'>') {
                i += 1;
            }
            T::Punct
        };
        out.push((kind, sql[start..i].to_string()));
    }
    out
}

const KEYWORDS: &[&str] = &[
    "ADD",
    "ALL",
    "ALTER",
    "AND",
    "ANY",
    "AS",
    "ASC",
    "BEGIN",
    "BETWEEN",
    "BY",
    "CASCADE",
    "CASE",
    "CAST",
    "CHECK",
    "COLUMN",
    "COMMIT",
    "CONFLICT",
    "CONSTRAINT",
    "CREATE",
    "CROSS",
    "DATABASE",
    "DEFAULT",
    "DELETE",
    "DESC",
    "DISTINCT",
    "DO",
    "DROP",
    "ELSE",
    "END",
    "EXCEPT",
    "EXISTS",
    "EXPLAIN",
    "FALSE",
    "FETCH",
    "FOR",
    "FOREIGN",
    "FROM",
    "FULL",
    "FUNCTION",
    "GRANT",
    "GROUP",
    "HAVING",
    "IF",
    "ILIKE",
    "IN",
    "INDEX",
    "INNER",
    "INSERT",
    "INTERSECT",
    "INTO",
    "IS",
    "JOIN",
    "KEY",
    "LATERAL",
    "LEFT",
    "LIKE",
    "LIMIT",
    "NATURAL",
    "NOT",
    "NOTHING",
    "NULL",
    "OFFSET",
    "ON",
    "OR",
    "ORDER",
    "OUTER",
    "OVER",
    "PARTITION",
    "PRIMARY",
    "PROCEDURE",
    "RECURSIVE",
    "REFERENCES",
    "REPLACE",
    "RETURNING",
    "RIGHT",
    "ROLLBACK",
    "ROWS",
    "SCHEMA",
    "SELECT",
    "SET",
    "TABLE",
    "THEN",
    "TO",
    "TOP",
    "TRIGGER",
    "TRUE",
    "TRUNCATE",
    "UNION",
    "UNIQUE",
    "UPDATE",
    "USING",
    "VALUES",
    "VIEW",
    "WHEN",
    "WHERE",
    "WINDOW",
    "WITH",
    "COUNT",
    "SUM",
    "AVG",
    "MIN",
    "MAX",
    "COALESCE",
    "NULLIF",
    "INTERVAL",
    "PRECEDING",
    "FOLLOWING",
    "UNBOUNDED",
    "CURRENT",
    "ROW",
    "FILTER",
    "WITHIN",
    "ASC",
    "NULLS",
    "FIRST",
    "LAST",
];

const FUNCTIONS: &[&str] =
    &["COUNT", "SUM", "AVG", "MIN", "MAX", "COALESCE", "NULLIF", "CAST", "REPLACE", "LEFT", "RIGHT", "ROW"];

const CLAUSES: &[&str] = &[
    "SELECT",
    "FROM",
    "WHERE",
    "GROUP",
    "ORDER",
    "HAVING",
    "LIMIT",
    "OFFSET",
    "UNION",
    "EXCEPT",
    "INTERSECT",
    "VALUES",
    "SET",
    "RETURNING",
    "WITH",
    "INSERT",
    "UPDATE",
    "DELETE",
    "WINDOW",
    "FETCH",
];
const JOIN_HEAD: &[&str] = &["JOIN", "LEFT", "RIGHT", "INNER", "FULL", "CROSS", "NATURAL"];

pub struct Options {
    pub upper: bool,
    pub indent: usize,
}

impl Default for Options {
    fn default() -> Self {
        Options { upper: true, indent: 4 }
    }
}

pub fn format(sql: &str, d: Dialect, o: &Options) -> String {
    let toks: Vec<(T, String)> = tokens(sql, d).into_iter().filter(|t| t.0 != T::Space).collect();
    let mut out = String::new();
    let pad = |n: usize| " ".repeat(n * o.indent);
    let mut depth = 0usize;
    let mut parens: Vec<(bool, usize, String)> = Vec::new();
    let mut clause = String::new();
    let mut prev_word = String::new();
    let mut prev: Option<(T, String)> = None;
    let mut line_start = true;
    let mut i = 0;
    while i < toks.len() {
        let (kind, text) = &toks[i];
        let upper = text.to_ascii_uppercase();
        let is_kw = *kind == T::Word && KEYWORDS.contains(&upper.as_str()) && prev.as_ref().is_none_or(|p| p.1 != ".");
        let word = if is_kw && o.upper { upper.clone() } else { text.clone() };
        let next_upper = toks.get(i + 1).map(|t| t.1.to_ascii_uppercase()).unwrap_or_default();
        let mut newline_before: Option<usize> = None;
        if *kind == T::Word && is_kw {
            let is_clause = CLAUSES.contains(&upper.as_str())
                && !(upper == "UPDATE" && prev_word == "DO")
                && !(upper == "SET" && prev_word == "UPDATE" && clause == "CONFLICT");
            let join_start = JOIN_HEAD.contains(&upper.as_str())
                && !JOIN_HEAD.contains(&prev_word.as_str())
                && (upper == "JOIN"
                    || next_upper == "JOIN"
                    || next_upper == "OUTER"
                    || next_upper == "LEFT"
                    || next_upper == "RIGHT");
            if (is_clause || join_start)
                && !out.is_empty()
                && !(upper == "SELECT" && matches!(prev_word.as_str(), "ALL" | "UNION" | "EXCEPT" | "INTERSECT"))
            {
                let base = parens.last().map_or(0, |p| p.1);
                newline_before = Some(base);
                if prev.as_ref().is_some_and(|p| p.1 == "(") {
                    newline_before = None;
                }
            }
            if matches!(upper.as_str(), "AND" | "OR")
                && matches!(clause.as_str(), "WHERE" | "HAVING" | "ON")
                && parens.last().is_none_or(|p| p.0)
            {
                newline_before = Some(depth + 1);
            }
            if upper == "ON" && clause == "JOIN" {
                newline_before = Some(depth + 1);
            }
            if is_clause || join_start {
                clause = if join_start {
                    "JOIN".into()
                } else if upper == "DO" {
                    clause.clone()
                } else {
                    upper.clone()
                };
            }
            if upper == "ON" && clause == "JOIN" && prev_word != "CONFLICT" {
                clause = "ON".into();
            }
            if upper == "CONFLICT" {
                clause = "CONFLICT".into();
            }
        }
        if let Some(level) = newline_before {
            while out.ends_with(' ') {
                out.pop();
            }
            if !out.is_empty() && !out.ends_with('\n') {
                out.push('\n');
            }
            out.push_str(&pad(level));
            line_start = true;
        }
        match (*kind, text.as_str()) {
            (T::Punct, "(") => {
                let sub = matches!(next_upper.as_str(), "SELECT" | "WITH" | "VALUES");
                let spaced = prev.as_ref().is_some_and(|p| {
                    p.1 == ","
                        || p.0 == T::Word
                            && KEYWORDS.contains(&p.1.to_ascii_uppercase().as_str())
                            && !FUNCTIONS.contains(&p.1.to_ascii_uppercase().as_str())
                });
                if !spaced && prev.as_ref().is_some_and(|p| p.0 == T::Word) {
                    while out.ends_with(' ') {
                        out.pop();
                    }
                } else if !line_start && !out.ends_with(' ') && !out.ends_with('(') && spaced {
                    out.push(' ');
                }
                out.push('(');
                parens.push((sub, if sub { depth + 1 } else { depth }, clause.clone()));
                if sub {
                    depth += 1;
                    out.push('\n');
                    out.push_str(&pad(depth));
                    line_start = true;
                } else {
                    line_start = false;
                }
            }
            (T::Punct, ")") => {
                let (sub, _, saved) = parens.pop().unwrap_or((false, depth, String::new()));
                while out.ends_with(' ') {
                    out.pop();
                }
                if sub {
                    depth = depth.saturating_sub(1);
                    out.push('\n');
                    out.push_str(&pad(depth));
                }
                out.push(')');
                clause = saved;
                line_start = false;
            }
            (T::Punct, ",") => {
                while out.ends_with(' ') {
                    out.pop();
                }
                out.push(',');
                let top = parens.last().is_none_or(|p| p.0);
                if top && matches!(clause.as_str(), "SELECT" | "SET" | "GROUP" | "ORDER" | "RETURNING" | "WITH") {
                    out.push('\n');
                    out.push_str(&pad(depth + 1));
                    line_start = true;
                } else {
                    out.push(' ');
                    line_start = false;
                }
            }
            (T::Punct, ";") => {
                while out.ends_with(' ') {
                    out.pop();
                }
                out.push_str(";\n\n");
                depth = 0;
                parens.clear();
                clause.clear();
                line_start = true;
            }
            (T::Punct, ".") | (T::Punct, "::") => {
                while out.ends_with(' ') {
                    out.pop();
                }
                out.push_str(text);
                line_start = false;
                prev = Some((*kind, text.clone()));
                i += 1;
                if let Some(n) = toks.get(i) {
                    out.push_str(&n.1);
                    prev = Some(n.clone());
                    prev_word = n.1.to_ascii_uppercase();
                    i += 1;
                }
                continue;
            }
            (T::LineComment, _) => {
                if !line_start && !out.ends_with(' ') {
                    out.push(' ');
                }
                out.push_str(text.trim_end());
                out.push('\n');
                out.push_str(&pad(depth + usize::from(!clause.is_empty())));
                line_start = true;
            }
            _ => {
                if !line_start && !out.ends_with(' ') && !out.ends_with('(') && !out.ends_with('\n') {
                    out.push(' ');
                }
                if line_start && out.ends_with('\n') {
                    out.push_str(&pad(depth));
                }
                out.push_str(&word);
                let list_clause = matches!(upper.as_str(), "SELECT" | "SET" | "RETURNING")
                    || (upper == "BY" && matches!(prev_word.as_str(), "GROUP" | "ORDER"));
                if list_clause && is_kw && next_upper != "DISTINCT" && next_upper != "ALL" {
                    let top = parens.last().is_none_or(|p| p.0);
                    if top && count_top_commas(&toks[i + 1..]) > 0 {
                        out.push('\n');
                        out.push_str(&pad(depth + 1));
                        line_start = true;
                        prev = Some((*kind, text.clone()));
                        prev_word = upper;
                        i += 1;
                        continue;
                    }
                }
                out.push(' ');
                line_start = false;
            }
        }
        if *kind == T::Word {
            prev_word = upper;
        }
        prev = Some((*kind, text.clone()));
        i += 1;
    }
    let mut s: String = out.lines().map(str::trim_end).collect::<Vec<_>>().join("\n");
    while s.ends_with('\n') {
        s.pop();
    }
    s.push('\n');
    s
}

fn count_top_commas(rest: &[(T, String)]) -> usize {
    let mut depth = 0i32;
    let mut n = 0;
    for (k, t) in rest {
        match t.as_str() {
            "(" => depth += 1,
            ")" => {
                depth -= 1;
                if depth < 0 {
                    break;
                }
            }
            "," if depth == 0 => n += 1,
            ";" => break,
            _ if depth == 0 && *k == T::Word => {
                let u = t.to_ascii_uppercase();
                if CLAUSES.contains(&u.as_str()) || u == "JOIN" {
                    break;
                }
            }
            _ => {}
        }
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_queries() {
        let f = format(
            "select a.id, b.name, count(*) from a left join b on a.id = b.a_id and b.x > 1 where a.k in (select k from c where z = 'x, y') and a.y is not null group by a.id, b.name order by 3 desc limit 10",
            Dialect::Postgres,
            &Options::default(),
        );
        assert!(f.starts_with("SELECT\n    a.id,\n    b.name,\n    COUNT(*)\nFROM a\nLEFT JOIN b\n    ON a.id = b.a_id\n    AND b.x > 1\nWHERE a.k IN (\n    SELECT k\n    FROM c\n    WHERE z = 'x, y'\n)\n    AND a.y IS NOT NULL\nGROUP BY\n    a.id,\n    b.name\nORDER BY 3 DESC\nLIMIT 10"), "{f}");
        let g = format("update t set a = 1, b = 'q' where id = 2; select 1", Dialect::Generic, &Options::default());
        assert!(g.contains("UPDATE t\nSET\n    a = 1,\n    b = 'q'\nWHERE id = 2;\n\nSELECT 1"), "{g}");
        let keep = format(
            "select \"select\" from t -- from here\nwhere x = 1",
            Dialect::Generic,
            &Options { upper: false, indent: 2 },
        );
        assert!(keep.contains("\"select\"") && keep.contains("-- from here"), "{keep}");
    }
}
