//! Splitting SQL scripts into statements (dollar quotes, comments and strings respected) and finding the statement
//! under the cursor and its parameters.

use super::Dialect;
use serde::Serialize;

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Statement {
    pub text: String,
    pub start: usize,
    pub end: usize,
    pub line: usize,
}

fn dollar_tag(b: &[u8], i: usize) -> Option<usize> {
    if b[i] != b'$' {
        return None;
    }
    let mut j = i + 1;
    while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'_') {
        j += 1;
    }
    if j < b.len() && b[j] == b'$' && !(j > i + 1 && b[i + 1].is_ascii_digit()) { Some(j + 1) } else { None }
}

pub fn skip_noise(sql: &str) -> &str {
    let b = sql.as_bytes();
    let mut i = 0;
    loop {
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        if sql[i..].starts_with("--") {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
        } else if sql[i..].starts_with("/*") {
            match sql[i + 2..].find("*/") {
                Some(p) => i += p + 4,
                None => return "",
            }
        } else {
            return &sql[i..];
        }
    }
}

pub fn first_keyword(sql: &str) -> String {
    let rest = skip_noise(sql).trim_start_matches('(');
    rest.chars().take_while(|c| c.is_ascii_alphabetic()).collect::<String>().to_ascii_uppercase()
}

pub fn words(sql: &str) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    for_each_code(sql, Dialect::Generic, |i, s| {
        let b = s.as_bytes();
        let mut j = 0;
        while j < b.len() {
            if b[j].is_ascii_alphabetic() || b[j] == b'_' {
                let st = j;
                while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'_') {
                    j += 1;
                }
                out.push((i + st, s[st..j].to_ascii_uppercase()));
            } else {
                j += 1;
            }
        }
    });
    out
}

pub fn contains_keyword(sql: &str, kws: &[&str]) -> bool {
    words(sql).iter().any(|(_, w)| kws.contains(&w.as_str()))
}

pub fn for_each_code(sql: &str, dialect: Dialect, mut f: impl FnMut(usize, &str)) {
    let b = sql.as_bytes();
    let mut i = 0;
    let mut start = 0;
    while i < b.len() {
        let c = b[i];
        let skip_to = if c == b'\'' || c == b'"' || c == b'`' {
            let q = c;
            let mut j = i + 1;
            while j < b.len() {
                if b[j] == b'\\' && dialect == Dialect::Mysql {
                    j += 2;
                    continue;
                }
                if b[j] == q {
                    if j + 1 < b.len() && b[j + 1] == q {
                        j += 2;
                        continue;
                    }
                    break;
                }
                j += 1;
            }
            Some((j + 1).min(b.len()))
        } else if c == b'-' && b.get(i + 1) == Some(&b'-') || c == b'#' && dialect == Dialect::Mysql {
            let mut j = i;
            while j < b.len() && b[j] != b'\n' {
                j += 1;
            }
            Some(j)
        } else if c == b'/' && b.get(i + 1) == Some(&b'*') {
            Some(sql[i + 2..].find("*/").map_or(b.len(), |p| i + 2 + p + 2))
        } else if c == b'$' && dialect != Dialect::Mysql {
            dollar_tag(b, i).map(|after| {
                let tag = &sql[i..after];
                sql[after..].find(tag).map_or(b.len(), |p| after + p + tag.len())
            })
        } else {
            None
        };
        match skip_to {
            Some(j) => {
                if i > start {
                    f(start, &sql[start..i]);
                }
                i = j;
                start = j;
            }
            None => i += 1,
        }
    }
    if start < b.len() {
        f(start, &sql[start..]);
    }
}

pub fn split(sql: &str, dialect: Dialect) -> Vec<Statement> {
    let b = sql.as_bytes();
    let mut out = Vec::new();
    let mut delim = ";".to_string();
    let mut i = 0;
    let mut start = 0;
    let mut block_depth = 0i32;
    let mut line = 1;
    let mut start_line = 1;
    let push = |out: &mut Vec<Statement>, s: usize, e: usize, line: usize| {
        let text = sql[s..e].trim();
        if !skip_noise(text).is_empty() {
            let lead = sql[s..e].len() - sql[s..e].trim_start().len();
            let skipped = sql[s..s + lead].matches('\n').count();
            out.push(Statement {
                text: text.to_string(),
                start: s + lead,
                end: s + lead + text.len(),
                line: line + skipped,
            });
        }
    };
    while i < b.len() {
        let c = b[i];
        if c == b'\n' {
            line += 1;
        }
        if dialect == Dialect::Mysql && (i == 0 || b[i - 1] == b'\n') {
            let rest = &sql[i..];
            let lower = rest.get(..10).unwrap_or(rest).to_ascii_lowercase();
            if lower.starts_with("delimiter ") {
                let end = rest.find('\n').map_or(b.len(), |p| i + p);
                push(&mut out, start, i, start_line);
                delim = sql[i + 10..end].trim().to_string();
                if delim.is_empty() {
                    delim = ";".into();
                }
                i = end;
                start = end;
                start_line = line;
                continue;
            }
        }
        let skip = if c == b'\'' || c == b'"' || c == b'`' || (c == b'[' && dialect == Dialect::Sqlite) {
            let q = if c == b'[' { b']' } else { c };
            let mut j = i + 1;
            while j < b.len() {
                if b[j] == b'\\' && dialect == Dialect::Mysql && q != b'`' {
                    j += 2;
                    continue;
                }
                if b[j] == q {
                    if j + 1 < b.len() && b[j + 1] == q && q != b']' {
                        j += 2;
                        continue;
                    }
                    break;
                }
                j += 1;
            }
            Some((j + 1).min(b.len()))
        } else if c == b'-' && b.get(i + 1) == Some(&b'-') || c == b'#' && dialect == Dialect::Mysql {
            let mut j = i;
            while j < b.len() && b[j] != b'\n' {
                j += 1;
            }
            Some(j)
        } else if c == b'/' && b.get(i + 1) == Some(&b'*') {
            Some(sql[i + 2..].find("*/").map_or(b.len(), |p| i + 2 + p + 2))
        } else if c == b'$' && dialect != Dialect::Mysql {
            dollar_tag(b, i).map(|after| {
                let tag = &sql[i..after];
                sql[after..].find(tag).map_or(b.len(), |p| after + p + tag.len())
            })
        } else {
            None
        };
        if let Some(j) = skip {
            line += sql[i + 1..j].matches('\n').count();
            i = j;
            continue;
        }
        if c.is_ascii_alphabetic() && (i == 0 || !(b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_')) {
            let mut j = i;
            while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'_') {
                j += 1;
            }
            let w = sql[i..j].to_ascii_uppercase();
            let stmt_head = first_keyword(&sql[start..]);
            if stmt_head == "CREATE" && delim == ";" {
                match w.as_str() {
                    "BEGIN" if !is_transaction_begin(&sql[j..]) => block_depth += 1,
                    "CASE" if block_depth > 0 => block_depth += 1,
                    "END" if block_depth > 0 => block_depth -= 1,
                    _ => {}
                }
            }
            i = j;
            continue;
        }
        if sql[i..].starts_with(delim.as_str()) && block_depth == 0 {
            push(&mut out, start, i, start_line);
            i += delim.len();
            start = i;
            start_line = line;
            continue;
        }
        i += 1;
    }
    push(&mut out, start, b.len(), start_line);
    out
}

fn is_transaction_begin(after: &str) -> bool {
    let t = after.trim_start();
    t.is_empty()
        || t.starts_with(';')
        || t.to_ascii_uppercase().starts_with("TRANSACTION")
        || t.to_ascii_uppercase().starts_with("WORK")
}

pub fn statement_at(sql: &str, dialect: Dialect, offset: usize) -> Option<Statement> {
    let list = split(sql, dialect);
    list.iter()
        .find(|s| offset >= s.start && offset <= s.end + 1)
        .or_else(|| list.iter().rev().find(|s| s.end <= offset))
        .cloned()
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Param {
    pub name: String,
    pub start: usize,
    pub end: usize,
}

pub fn parameters(sql: &str, dialect: Dialect) -> Vec<Param> {
    let mut out = Vec::new();
    let mut positional = 0;
    for_each_code(sql, dialect, |off, s| {
        let b = s.as_bytes();
        let mut j = 0;
        while j < b.len() {
            let c = b[j];
            if c == b':' && b.get(j + 1) == Some(&b':') {
                j += 2;
                continue;
            }
            if (c == b':' || c == b'@' && dialect != Dialect::Mysql)
                && b.get(j + 1).is_some_and(|x| x.is_ascii_alphabetic() || *x == b'_')
                && (j == 0 || !(b[j - 1].is_ascii_alphanumeric() || b[j - 1] == b':'))
            {
                let st = j;
                j += 1;
                while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'_') {
                    j += 1;
                }
                out.push(Param { name: s[st + 1..j].to_string(), start: off + st, end: off + j });
                continue;
            }
            if c == b'?' {
                positional += 1;
                out.push(Param { name: positional.to_string(), start: off + j, end: off + j + 1 });
            }
            if c == b'$' && dialect == Dialect::Postgres && b.get(j + 1).is_some_and(u8::is_ascii_digit) {
                let st = j;
                j += 1;
                while j < b.len() && b[j].is_ascii_digit() {
                    j += 1;
                }
                out.push(Param { name: s[st + 1..j].to_string(), start: off + st, end: off + j });
                continue;
            }
            j += 1;
        }
    });
    out
}

pub fn bind(
    sql: &str,
    dialect: Dialect,
    values: &std::collections::HashMap<String, super::Cell>,
) -> Result<String, String> {
    let params = parameters(sql, dialect);
    let mut out = String::with_capacity(sql.len());
    let mut last = 0;
    for p in params {
        let v = values.get(&p.name).ok_or_else(|| format!("no value for parameter `{}`", p.name))?;
        out.push_str(&sql[last..p.start]);
        out.push_str(&dialect.literal(v));
        last = p.end;
    }
    out.push_str(&sql[last..]);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Cell;

    #[test]
    fn splits_with_strings_comments_and_blocks() {
        let sql = "select 'a;b' as x; -- c;\n/* d; */ insert into t values (1);\nCREATE TRIGGER tr AFTER INSERT ON t BEGIN UPDATE t SET a = 1; END;\nselect $$x;y$$;";
        let s = split(sql, Dialect::Sqlite);
        assert_eq!(s.len(), 4, "{s:#?}");
        assert_eq!(s[0].text, "select 'a;b' as x");
        assert!(s[1].text.ends_with("values (1)"));
        assert!(s[2].text.contains("END"));
        assert_eq!(s[2].line, 3);
        let pg = split("select $$x;y$$; select 2", Dialect::Postgres);
        assert_eq!(pg.len(), 2);
    }

    #[test]
    fn mysql_delimiter() {
        let sql = "DELIMITER //\nCREATE PROCEDURE p() BEGIN SELECT 1; SELECT 2; END //\nDELIMITER ;\nSELECT 3;";
        let s = split(sql, Dialect::Mysql);
        assert_eq!(s.len(), 2, "{s:#?}");
        assert!(s[0].text.starts_with("CREATE PROCEDURE") && s[0].text.ends_with("END"));
        assert_eq!(s[1].text, "SELECT 3");
    }

    #[test]
    fn params_and_binding() {
        let sql = "select * from t where a = :name and b = ? and c::text = 'x :no' and d = :name";
        let p = parameters(sql, Dialect::Postgres);
        assert_eq!(p.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), vec!["name", "1", "name"]);
        let mut v = std::collections::HashMap::new();
        v.insert("name".into(), Cell::Text("O'Hara".into()));
        v.insert("1".into(), Cell::Int(5));
        let out = bind(sql, Dialect::Postgres, &v).unwrap();
        assert!(out.contains("a = 'O''Hara' and b = 5"));
        assert!(out.contains("'x :no'"));
        let my = bind(
            "select ?",
            Dialect::Mysql,
            &[("1".to_string(), Cell::Text("a\\' or 1=1 --".into()))].into_iter().collect(),
        )
        .unwrap();
        assert_eq!(my, "select 'a\\\\'' or 1=1 --'");
    }

    #[test]
    fn keywords() {
        assert_eq!(first_keyword("  -- x\n /* y */ select 1"), "SELECT");
        assert!(contains_keyword("delete from t where x = 'where'", &["WHERE"]));
        assert!(!contains_keyword("delete from t -- where", &["WHERE"]));
        assert!(!contains_keyword("delete from t where_col = 1", &["WHERE"]));
    }
}
