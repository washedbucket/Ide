//! Schema comparison: the SQL that turns one database's tables, columns, foreign keys and indexes into another's
//! (SQLite tables rebuilt where ALTER cannot), and a Mermaid diagram of a schema.

use super::{ColumnInfo, Dialect, ForeignKey, Index, Schema, Table};

fn column_def(c: &ColumnInfo, d: Dialect, inline_pk: bool) -> String {
    let mut s = format!("{} {}", d.quote_ident(&c.name), if c.data_type.is_empty() { "TEXT" } else { &c.data_type });
    if inline_pk {
        s.push_str(" PRIMARY KEY");
        if c.auto_increment && d == Dialect::Sqlite && c.data_type.eq_ignore_ascii_case("integer") {
            s.push_str(" AUTOINCREMENT");
        }
    }
    if !c.nullable && !inline_pk {
        s.push_str(" NOT NULL");
    }
    if c.auto_increment && d == Dialect::Mysql {
        s.push_str(" AUTO_INCREMENT");
    }
    if let Some(def) = &c.default {
        s.push_str(&format!(" DEFAULT {def}"));
    }
    if d == Dialect::Mysql && !c.comment.is_empty() {
        s.push_str(&format!(" COMMENT {}", d.string_literal(&c.comment)));
    }
    s
}

fn fk_def(f: &ForeignKey, d: Dialect, schema: &str) -> String {
    let cols = |v: &[String]| v.iter().map(|c| d.quote_ident(c)).collect::<Vec<_>>().join(", ");
    let ref_schema = if f.ref_schema.is_empty() || f.ref_schema == schema { None } else { Some(f.ref_schema.as_str()) };
    let mut s = format!(
        "CONSTRAINT {} FOREIGN KEY ({}) REFERENCES {} ({})",
        d.quote_ident(&f.name),
        cols(&f.columns),
        d.qualified(if d == Dialect::Sqlite { None } else { ref_schema }, &f.ref_table),
        cols(&f.ref_columns)
    );
    for (what, action) in [("DELETE", &f.on_delete), ("UPDATE", &f.on_update)] {
        let a = action.to_ascii_uppercase();
        if !a.is_empty() && a != "NO ACTION" && a != "RESTRICT" {
            s.push_str(&format!(" ON {what} {a}"));
        }
    }
    s
}

fn index_sql(ix: &Index, table: &str, schema: &str, d: Dialect) -> String {
    let cols = ix
        .columns
        .iter()
        .map(|c| if c.starts_with('(') { c.clone() } else { d.quote_ident(c) })
        .collect::<Vec<_>>()
        .join(", ");
    let target = d.qualified(Some(schema), table);
    let name = if d == Dialect::Sqlite && schema != "main" && !schema.is_empty() {
        d.qualified(Some(schema), &ix.name)
    } else {
        d.quote_ident(&ix.name)
    };
    let target = if d == Dialect::Sqlite { d.quote_ident(table) } else { target };
    format!("CREATE {}INDEX {name} ON {target} ({cols});", if ix.unique { "UNIQUE " } else { "" })
}

pub fn create_sql(t: &Table, schema: &str, d: Dialect) -> String {
    if t.kind.contains("view") {
        if d == Dialect::Sqlite && !t.definition.is_empty() {
            return format!("{};", t.definition.trim_end_matches(';'));
        }
        let kw = if t.kind == "materialized view" { "MATERIALIZED VIEW" } else { "VIEW" };
        return format!(
            "CREATE {kw} {} AS\n{};",
            d.qualified(Some(schema), &t.name),
            t.definition.trim().trim_end_matches(';')
        );
    }
    let pk = t.primary_key();
    let single_pk =
        pk.len() == 1 && d == Dialect::Sqlite && t.columns.iter().any(|c| c.primary_key && c.auto_increment);
    let mut lines: Vec<String> =
        t.columns.iter().map(|c| format!("    {}", column_def(c, d, single_pk && c.primary_key))).collect();
    if !pk.is_empty() && !single_pk {
        lines.push(format!("    PRIMARY KEY ({})", pk.iter().map(|c| d.quote_ident(c)).collect::<Vec<_>>().join(", ")));
    }
    for f in &t.foreign_keys {
        lines.push(format!("    {}", fk_def(f, d, schema)));
    }
    let mut out = format!("CREATE TABLE {} (\n{}\n)", d.qualified(Some(schema), &t.name), lines.join(",\n"));
    if d == Dialect::Mysql && !t.comment.is_empty() {
        out.push_str(&format!(" COMMENT = {}", d.string_literal(&t.comment)));
    }
    out.push(';');
    for ix in
        t.indexes.iter().filter(|i| !(i.primary || d == Dialect::Sqlite && i.name.starts_with("sqlite_autoindex")))
    {
        out.push('\n');
        out.push_str(&index_sql(ix, &t.name, schema, d));
    }
    if d == Dialect::Postgres {
        if !t.comment.is_empty() {
            out.push_str(&format!(
                "\nCOMMENT ON TABLE {} IS {};",
                d.qualified(Some(schema), &t.name),
                d.string_literal(&t.comment)
            ));
        }
        for c in t.columns.iter().filter(|c| !c.comment.is_empty()) {
            out.push_str(&format!(
                "\nCOMMENT ON COLUMN {}.{} IS {};",
                d.qualified(Some(schema), &t.name),
                d.quote_ident(&c.name),
                d.string_literal(&c.comment)
            ));
        }
    }
    for tr in &t.triggers {
        if !tr.definition.is_empty() {
            out.push('\n');
            out.push_str(tr.definition.trim_end_matches(';'));
            out.push(';');
        }
    }
    out
}

fn same_column(a: &ColumnInfo, b: &ColumnInfo) -> bool {
    a.data_type.eq_ignore_ascii_case(&b.data_type) && a.nullable == b.nullable && a.default == b.default
}

fn sqlite_rebuild(from: &Table, to: &Table, schema: &str) -> Vec<String> {
    let d = Dialect::Sqlite;
    let tmp = format!("{}__cascadeIde_new", to.name);
    let mut staged = to.clone();
    staged.name = tmp.clone();
    staged.indexes.clear();
    staged.triggers.clear();
    let common: Vec<String> = to
        .columns
        .iter()
        .filter(|c| from.columns.iter().any(|f| f.name == c.name))
        .map(|c| d.quote_ident(&c.name))
        .collect();
    let mut out = vec!["PRAGMA foreign_keys = OFF;".to_string(), create_sql(&staged, schema, d)];
    if !common.is_empty() {
        out.push(format!(
            "INSERT INTO {} ({cols}) SELECT {cols} FROM {};",
            d.quote_ident(&tmp),
            d.quote_ident(&from.name),
            cols = common.join(", ")
        ));
    }
    out.push(format!("DROP TABLE {};", d.quote_ident(&from.name)));
    out.push(format!("ALTER TABLE {} RENAME TO {};", d.quote_ident(&tmp), d.quote_ident(&to.name)));
    for ix in to.indexes.iter().filter(|i| !i.primary && !i.name.starts_with("sqlite_autoindex")) {
        out.push(index_sql(ix, &to.name, schema, d));
    }
    for tr in &to.triggers {
        out.push(format!("{};", tr.definition.trim_end_matches(';')));
    }
    out.push("PRAGMA foreign_keys = ON;".into());
    out
}

pub fn diff_schemas(current: &Schema, desired: &Schema, d: Dialect) -> Vec<String> {
    let schema = desired.name.as_str();
    let q = |name: &str| d.qualified(Some(schema), name);
    let mut out = Vec::new();
    let mut creates = Vec::new();
    for t in &desired.tables {
        let Some(cur) = current.tables.iter().find(|c| c.name == t.name) else {
            creates.push(create_sql(t, schema, d));
            continue;
        };
        if t.kind.contains("view") || cur.kind.contains("view") {
            if cur.definition.trim() != t.definition.trim() || cur.kind != t.kind {
                let kw = if cur.kind == "materialized view" {
                    "MATERIALIZED VIEW"
                } else if cur.kind.contains("view") {
                    "VIEW"
                } else {
                    "TABLE"
                };
                out.push(format!("DROP {kw} {};", q(&cur.name)));
                out.push(create_sql(t, schema, d));
            }
            continue;
        }
        let added: Vec<&ColumnInfo> =
            t.columns.iter().filter(|c| !cur.columns.iter().any(|x| x.name == c.name)).collect();
        let removed: Vec<&ColumnInfo> =
            cur.columns.iter().filter(|c| !t.columns.iter().any(|x| x.name == c.name)).collect();
        let changed: Vec<(&ColumnInfo, &ColumnInfo)> = t
            .columns
            .iter()
            .filter_map(|c| {
                cur.columns.iter().find(|x| x.name == c.name).filter(|x| !same_column(x, c)).map(|x| (x, c))
            })
            .collect();
        let fk_added: Vec<&ForeignKey> = t
            .foreign_keys
            .iter()
            .filter(|f| {
                !cur.foreign_keys
                    .iter()
                    .any(|x| x.columns == f.columns && x.ref_table == f.ref_table && x.ref_columns == f.ref_columns)
            })
            .collect();
        let fk_removed: Vec<&ForeignKey> = cur
            .foreign_keys
            .iter()
            .filter(|f| {
                !t.foreign_keys
                    .iter()
                    .any(|x| x.columns == f.columns && x.ref_table == f.ref_table && x.ref_columns == f.ref_columns)
            })
            .collect();
        let pk_changed = cur.primary_key() != t.primary_key();
        if d == Dialect::Sqlite {
            let simple = changed.is_empty()
                && fk_added.is_empty()
                && fk_removed.is_empty()
                && !pk_changed
                && added.iter().all(|c| c.nullable || c.default.is_some())
                && added.iter().all(|c| !c.primary_key);
            if !simple
                || !removed.is_empty()
                    && removed.iter().any(|c| c.primary_key || cur.indexes.iter().any(|i| i.columns.contains(&c.name)))
            {
                out.extend(sqlite_rebuild(cur, t, schema));
                continue;
            }
            for c in &added {
                out.push(format!("ALTER TABLE {} ADD COLUMN {};", q(&t.name), column_def(c, d, false)));
            }
            for c in &removed {
                out.push(format!("ALTER TABLE {} DROP COLUMN {};", q(&t.name), d.quote_ident(&c.name)));
            }
        } else {
            for f in &fk_removed {
                out.push(match d {
                    Dialect::Mysql => {
                        format!("ALTER TABLE {} DROP FOREIGN KEY {};", q(&t.name), d.quote_ident(&f.name))
                    }
                    _ => format!("ALTER TABLE {} DROP CONSTRAINT {};", q(&t.name), d.quote_ident(&f.name)),
                });
            }
            for c in &added {
                out.push(format!("ALTER TABLE {} ADD COLUMN {};", q(&t.name), column_def(c, d, false)));
            }
            for (old, new) in &changed {
                let col = d.quote_ident(&new.name);
                if d == Dialect::Mysql {
                    out.push(format!("ALTER TABLE {} MODIFY COLUMN {};", q(&t.name), column_def(new, d, false)));
                    continue;
                }
                if !old.data_type.eq_ignore_ascii_case(&new.data_type) {
                    out.push(format!(
                        "ALTER TABLE {} ALTER COLUMN {col} TYPE {} USING {col}::{};",
                        q(&t.name),
                        new.data_type,
                        new.data_type
                    ));
                }
                if old.nullable != new.nullable {
                    out.push(format!(
                        "ALTER TABLE {} ALTER COLUMN {col} {} NOT NULL;",
                        q(&t.name),
                        if new.nullable { "DROP" } else { "SET" }
                    ));
                }
                if old.default != new.default {
                    out.push(match &new.default {
                        Some(v) => format!("ALTER TABLE {} ALTER COLUMN {col} SET DEFAULT {v};", q(&t.name)),
                        None => format!("ALTER TABLE {} ALTER COLUMN {col} DROP DEFAULT;", q(&t.name)),
                    });
                }
            }
            for c in &removed {
                out.push(format!("ALTER TABLE {} DROP COLUMN {};", q(&t.name), d.quote_ident(&c.name)));
            }
            if pk_changed {
                if !cur.primary_key().is_empty() {
                    out.push(match d {
                        Dialect::Mysql => format!("ALTER TABLE {} DROP PRIMARY KEY;", q(&t.name)),
                        _ => format!(
                            "ALTER TABLE {} DROP CONSTRAINT {};",
                            q(&t.name),
                            d.quote_ident(
                                &cur.indexes
                                    .iter()
                                    .find(|i| i.primary)
                                    .map(|i| i.name.clone())
                                    .unwrap_or_else(|| format!("{}_pkey", t.name))
                            )
                        ),
                    });
                }
                let pk = t.primary_key();
                if !pk.is_empty() {
                    out.push(format!(
                        "ALTER TABLE {} ADD PRIMARY KEY ({});",
                        q(&t.name),
                        pk.iter().map(|c| d.quote_ident(c)).collect::<Vec<_>>().join(", ")
                    ));
                }
            }
            for f in &fk_added {
                out.push(format!("ALTER TABLE {} ADD {};", q(&t.name), fk_def(f, d, schema)));
            }
        }
        for ix in cur.indexes.iter().filter(|i| {
            !i.primary && !t.indexes.iter().any(|x| x.name == i.name && x.columns == i.columns && x.unique == i.unique)
        }) {
            if d == Dialect::Sqlite && ix.name.starts_with("sqlite_autoindex") {
                continue;
            }
            out.push(match d {
                Dialect::Mysql => format!("DROP INDEX {} ON {};", d.quote_ident(&ix.name), q(&t.name)),
                Dialect::Sqlite => format!("DROP INDEX {};", d.quote_ident(&ix.name)),
                _ => format!("DROP INDEX {};", q(&ix.name)),
            });
        }
        for ix in t.indexes.iter().filter(|i| {
            !i.primary
                && !cur.indexes.iter().any(|x| x.name == i.name && x.columns == i.columns && x.unique == i.unique)
        }) {
            if d == Dialect::Sqlite && ix.name.starts_with("sqlite_autoindex") {
                continue;
            }
            out.push(index_sql(ix, &t.name, schema, d));
        }
    }
    let mut drops = Vec::new();
    for t in current.tables.iter().filter(|c| !desired.tables.iter().any(|x| x.name == c.name)) {
        let kw = if t.kind == "materialized view" {
            "MATERIALIZED VIEW"
        } else if t.kind.contains("view") {
            "VIEW"
        } else {
            "TABLE"
        };
        drops.push(format!("DROP {kw} {};", q(&t.name)));
    }
    let mut all = creates;
    all.extend(out);
    all.extend(drops);
    all
}

pub fn mermaid(schema: &Schema) -> String {
    let safe =
        |s: &str| s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' }).collect::<String>();
    let mut out = String::from("erDiagram\n");
    for t in schema.tables.iter().filter(|t| !t.kind.contains("keyspace")) {
        out.push_str(&format!("    {} {{\n", safe(&t.name)));
        for c in &t.columns {
            let is_fk = t.foreign_keys.iter().any(|f| f.columns.contains(&c.name));
            let key = match (c.primary_key, is_fk) {
                (true, true) => " PK, FK",
                (true, false) => " PK",
                (false, true) => " FK",
                _ => "",
            };
            let ty = safe(c.data_type.split('(').next().unwrap_or("text"));
            out.push_str(&format!(
                "        {} {}{key}\n",
                if ty.is_empty() { "text".into() } else { ty },
                safe(&c.name)
            ));
        }
        out.push_str("    }\n");
    }
    for t in &schema.tables {
        for f in &t.foreign_keys {
            let optional = f.columns.iter().any(|c| t.columns.iter().any(|x| &x.name == c && x.nullable));
            out.push_str(&format!(
                "    {} {}--o{{ {} : \"{}\"\n",
                safe(&f.ref_table),
                if optional { "|o" } else { "||" },
                safe(&t.name),
                f.columns.join(", ")
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn col(name: &str, ty: &str, pk: bool) -> ColumnInfo {
        ColumnInfo {
            name: name.into(),
            data_type: ty.into(),
            nullable: !pk,
            primary_key: pk,
            pk_position: pk as u32,
            ..Default::default()
        }
    }

    #[test]
    fn creates_and_diffs() {
        let a = Table {
            name: "users".into(),
            kind: "table".into(),
            columns: vec![col("id", "integer", true), col("name", "text", false)],
            ..Default::default()
        };
        let mut b = a.clone();
        b.columns.push(col("email", "varchar(200)", false));
        b.columns[1].nullable = false;
        b.indexes.push(Index {
            name: "users_email".into(),
            columns: vec!["email".into()],
            unique: true,
            primary: false,
        });
        let cur = Schema { name: "public".into(), tables: vec![a.clone()], ..Default::default() };
        let want = Schema {
            name: "public".into(),
            tables: vec![
                b.clone(),
                Table {
                    name: "t2".into(),
                    kind: "table".into(),
                    columns: vec![col("x", "int", false)],
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let pg = diff_schemas(&cur, &want, Dialect::Postgres).join("\n");
        assert!(pg.contains("CREATE TABLE \"public\".\"t2\""), "{pg}");
        assert!(pg.contains("ADD COLUMN \"email\" varchar(200)"), "{pg}");
        assert!(pg.contains("ALTER COLUMN \"name\" SET NOT NULL"), "{pg}");
        assert!(pg.contains("CREATE UNIQUE INDEX \"users_email\""), "{pg}");
        let sq = diff_schemas(
            &Schema { name: "main".into(), ..cur.clone() },
            &Schema { name: "main".into(), tables: vec![b.clone()], ..Default::default() },
            Dialect::Sqlite,
        )
        .join("\n");
        assert!(sq.contains("__cascadeIde_new") && sq.contains("RENAME TO"), "{sq}");
        let my = diff_schemas(
            &cur,
            &Schema { name: "public".into(), tables: vec![b], ..Default::default() },
            Dialect::Mysql,
        )
        .join("\n");
        assert!(my.contains("MODIFY COLUMN `name` text NOT NULL"), "{my}");
        assert!(create_sql(&a, "public", Dialect::Postgres).contains("PRIMARY KEY (\"id\")"));
        let erd = mermaid(&cur);
        assert!(erd.contains("users {") && erd.contains("integer id PK"));
    }
}
