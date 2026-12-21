//! Data tools without a server: Excel workbooks written and read (a minimal ZIP and XML writer), table creation and
//! inserts from rows, connection imports from DBeaver and Navicat, and passphrase-encrypted connection exports.

use super::driver::Driver;
use super::source::DataSource;
use super::{Cell, ColumnInfo, Dialect, Kind, QueryResult, Table};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

fn crc32(data: &[u8]) -> u32 {
    let mut table = [0u32; 256];
    for (i, t) in table.iter_mut().enumerate() {
        let mut c = i as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
        }
        *t = c;
    }
    let mut crc = 0xFFFF_FFFFu32;
    for b in data {
        crc = table[((crc ^ u32::from(*b)) & 0xFF) as usize] ^ (crc >> 8);
    }
    !crc
}

fn zip(files: &[(&str, Vec<u8>)]) -> Vec<u8> {
    use extras::flate::{Compression, write::DeflateEncoder};
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data) in files {
        let crc = crc32(data);
        let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
        let _ = enc.write_all(data);
        let comp = enc.finish().unwrap_or_default();
        let offset = out.len() as u32;
        let header = |sig: u32, central: bool| {
            let mut h = Vec::new();
            h.extend_from_slice(&sig.to_le_bytes());
            if central {
                h.extend_from_slice(&20u16.to_le_bytes());
            }
            h.extend_from_slice(&20u16.to_le_bytes());
            h.extend_from_slice(&0u16.to_le_bytes());
            h.extend_from_slice(&8u16.to_le_bytes());
            h.extend_from_slice(&0u16.to_le_bytes());
            h.extend_from_slice(&0x21u16.to_le_bytes());
            h.extend_from_slice(&crc.to_le_bytes());
            h.extend_from_slice(&(comp.len() as u32).to_le_bytes());
            h.extend_from_slice(&(data.len() as u32).to_le_bytes());
            h.extend_from_slice(&(name.len() as u16).to_le_bytes());
            h.extend_from_slice(&0u16.to_le_bytes());
            if central {
                h.extend_from_slice(&0u16.to_le_bytes());
                h.extend_from_slice(&0u16.to_le_bytes());
                h.extend_from_slice(&0u16.to_le_bytes());
                h.extend_from_slice(&0u32.to_le_bytes());
                h.extend_from_slice(&offset.to_le_bytes());
            }
            h.extend_from_slice(name.as_bytes());
            h
        };
        out.extend(header(0x0403_4b50, false));
        out.extend(&comp);
        central.extend(header(0x0201_4b50, true));
    }
    let cd_offset = out.len() as u32;
    out.extend(&central);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&[0, 0, 0, 0]);
    out.extend_from_slice(&(files.len() as u16).to_le_bytes());
    out.extend_from_slice(&(files.len() as u16).to_le_bytes());
    out.extend_from_slice(&(central.len() as u32).to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

fn unzip(bytes: &[u8]) -> Result<HashMap<String, Vec<u8>>, String> {
    let eocd = (0..bytes.len().saturating_sub(21))
        .rev()
        .find(|&i| bytes[i..i + 4] == [0x50, 0x4b, 0x05, 0x06])
        .ok_or("not a zip file")?;
    let u16at = |i: usize| u16::from_le_bytes([bytes[i], bytes[i + 1]]) as usize;
    let u32at = |i: usize| u32::from_le_bytes([bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]) as usize;
    let count = u16at(eocd + 10);
    let mut p = u32at(eocd + 16);
    let mut out = HashMap::new();
    for _ in 0..count {
        if p + 46 > bytes.len() || bytes[p..p + 4] != [0x50, 0x4b, 0x01, 0x02] {
            return Err("corrupt zip directory".into());
        }
        let method = u16at(p + 10);
        let csize = u32at(p + 20);
        let usize_ = u32at(p + 24);
        let nlen = u16at(p + 28);
        let elen = u16at(p + 30);
        let clen = u16at(p + 32);
        let local = u32at(p + 42);
        let name = String::from_utf8_lossy(&bytes[p + 46..p + 46 + nlen]).into_owned();
        p += 46 + nlen + elen + clen;
        if local + 30 > bytes.len() || usize_ > 512 * 1024 * 1024 {
            continue;
        }
        let start = local + 30 + u16at(local + 26) + u16at(local + 28);
        let Some(data) = bytes.get(start..start + csize) else { continue };
        let content = match method {
            0 => data.to_vec(),
            8 => {
                let mut v = Vec::with_capacity(usize_);
                extras::flate::read::DeflateDecoder::new(data)
                    .take(512 * 1024 * 1024)
                    .read_to_end(&mut v)
                    .map_err(|e| e.to_string())?;
                v
            }
            _ => continue,
        };
        out.insert(name, content);
    }
    Ok(out)
}

fn xml_escape(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t' | '\r'))
        .collect::<String>()
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn xml_unescape(s: &str) -> String {
    let mut out = s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'");
    while let Some(i) = out.find("&#") {
        let Some(j) = out[i..].find(';') else { break };
        let code = &out[i + 2..i + j];
        let ch = if let Some(h) = code.strip_prefix('x') { u32::from_str_radix(h, 16).ok() } else { code.parse().ok() }
            .and_then(char::from_u32)
            .unwrap_or('?');
        out.replace_range(i..i + j + 1, &ch.to_string());
    }
    out.replace("&amp;", "&")
}

fn col_name(mut i: usize) -> String {
    let mut s = String::new();
    loop {
        s.insert(0, (b'A' + (i % 26) as u8) as char);
        if i < 26 {
            break;
        }
        i = i / 26 - 1;
    }
    s
}

pub fn xlsx_write(r: &QueryResult, sheet: &str) -> Vec<u8> {
    let mut rows = String::new();
    let mut put_row = |n: usize, cells: Vec<String>| {
        rows.push_str(&format!("<row r=\"{n}\">"));
        rows.extend(cells);
        rows.push_str("</row>");
    };
    put_row(
        1,
        r.columns
            .iter()
            .enumerate()
            .map(|(i, c)| {
                format!("<c r=\"{}1\" t=\"inlineStr\" s=\"1\"><is><t>{}</t></is></c>", col_name(i), xml_escape(&c.name))
            })
            .collect(),
    );
    for (ri, row) in r.rows.iter().enumerate() {
        let n = ri + 2;
        put_row(
            n,
            row.iter()
                .enumerate()
                .map(|(i, c)| {
                    let at = format!("{}{n}", col_name(i));
                    match c {
                        Cell::Null => String::new(),
                        Cell::Int(v) => format!("<c r=\"{at}\"><v>{v}</v></c>"),
                        Cell::Float(v) if v.is_finite() => format!("<c r=\"{at}\"><v>{v}</v></c>"),
                        Cell::Bool(b) => format!("<c r=\"{at}\" t=\"b\"><v>{}</v></c>", u8::from(*b)),
                        other => format!(
                            "<c r=\"{at}\" t=\"inlineStr\"><is><t xml:space=\"preserve\">{}</t></is></c>",
                            xml_escape(&other.as_text())
                        ),
                    }
                })
                .collect(),
        );
    }
    let sheet_name: String =
        xml_escape(&sheet.chars().filter(|c| !"[]:*?/\\".contains(*c)).take(31).collect::<String>());
    let sheet_name = if sheet_name.is_empty() { "Sheet1".to_string() } else { sheet_name };
    let files: Vec<(&str, Vec<u8>)> = vec![
        ("[Content_Types].xml", br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/><Override PartName="/xl/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"/></Types>"#.to_vec()),
        ("_rels/.rels", br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#.to_vec()),
        ("xl/workbook.xml", format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="{sheet_name}" sheetId="1" r:id="rId1"/></sheets></workbook>"#).into_bytes()),
        ("xl/_rels/workbook.xml.rels", br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/></Relationships>"#.to_vec()),
        ("xl/styles.xml", br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><fonts count="2"><font><sz val="11"/><name val="Calibri"/></font><font><b/><sz val="11"/><name val="Calibri"/></font></fonts><fills count="1"><fill><patternFill patternType="none"/></fill></fills><borders count="1"><border/></borders><cellStyleXfs count="1"><xf/></cellStyleXfs><cellXfs count="2"><xf/><xf fontId="1" applyFont="1"/></cellXfs></styleSheet>"#.to_vec()),
        ("xl/worksheets/sheet1.xml", format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetViews><sheetView workbookViewId="0"><pane ySplit="1" topLeftCell="A2" activePane="bottomLeft" state="frozen"/></sheetView></sheetViews><sheetData>{rows}</sheetData></worksheet>"#).into_bytes()),
    ];
    zip(&files)
}

pub fn xlsx_read(bytes: &[u8]) -> Result<Vec<Vec<String>>, String> {
    let files = unzip(bytes)?;
    let shared: Vec<String> = files
        .get("xl/sharedStrings.xml")
        .map(|b| {
            let x = String::from_utf8_lossy(b);
            let si = regex::Regex::new(r"(?s)<si>(.*?)</si>").unwrap();
            let t = regex::Regex::new(r"(?s)<t(?:\s[^>]*)?>(.*?)</t>").unwrap();
            si.captures_iter(&x)
                .map(|c| t.captures_iter(&c[1]).map(|m| xml_unescape(&m[1])).collect::<String>())
                .collect()
        })
        .unwrap_or_default();
    let sheet = files
        .iter()
        .filter(|(k, _)| k.starts_with("xl/worksheets/") && k.ends_with(".xml"))
        .min_by_key(|(k, _)| (k.len(), (*k).clone()))
        .map(|(_, v)| v)
        .ok_or("the workbook has no worksheets")?;
    let x = String::from_utf8_lossy(sheet);
    let row_re = regex::Regex::new(r"(?s)<row[^>]*?(?:/>|>(.*?)</row>)").unwrap();
    let cell_re = regex::Regex::new(r#"(?s)<c\s([^>]*?)(?:/>|>(.*?)</c>)"#).unwrap();
    let attr = |a: &str, k: &str| {
        regex::Regex::new(&format!(r#"\b{k}="([^"]*)""#)).ok().and_then(|r| r.captures(a).map(|c| c[1].to_string()))
    };
    let v_re = regex::Regex::new(r"(?s)<v>(.*?)</v>").unwrap();
    let t_re = regex::Regex::new(r"(?s)<t(?:\s[^>]*)?>(.*?)</t>").unwrap();
    let mut out = Vec::new();
    for r in row_re.captures_iter(&x) {
        let mut row: Vec<String> = Vec::new();
        let body = r.get(1).map_or("", |m| m.as_str());
        for c in cell_re.captures_iter(body) {
            let attrs = &c[1];
            let inner = c.get(2).map_or("", |m| m.as_str());
            let idx = attr(attrs, "r")
                .map(|reference| {
                    reference
                        .chars()
                        .take_while(|ch| ch.is_ascii_alphabetic())
                        .fold(0usize, |acc, ch| acc * 26 + (ch.to_ascii_uppercase() as usize - 'A' as usize + 1))
                        - 1
                })
                .unwrap_or(row.len());
            let ty = attr(attrs, "t").unwrap_or_default();
            let raw = v_re.captures(inner).map(|m| xml_unescape(&m[1])).unwrap_or_default();
            let val = match ty.as_str() {
                "s" => raw.parse::<usize>().ok().and_then(|i| shared.get(i).cloned()).unwrap_or_default(),
                "inlineStr" => t_re.captures_iter(inner).map(|m| xml_unescape(&m[1])).collect(),
                "b" => (if raw == "1" { "true" } else { "false" }).to_string(),
                _ => raw,
            };
            if row.len() <= idx {
                row.resize(idx + 1, String::new());
            }
            row[idx] = val;
        }
        out.push(row);
    }
    while out.last().is_some_and(|r| r.iter().all(String::is_empty)) {
        out.pop();
    }
    Ok(out)
}

fn portable_type(c: &ColumnInfo, to: Dialect) -> String {
    let t = c.data_type.to_ascii_lowercase();
    let base = t.split(['(', ' ']).next().unwrap_or("");
    let keep_len = |fallback: &str| -> String {
        if let Some(i) = t.find('(') {
            format!("{}{}", fallback, &c.data_type[i..c.data_type.find(')').map_or(c.data_type.len(), |j| j + 1)])
        } else {
            fallback.to_string()
        }
    };
    match base {
        "int" | "integer" | "int4" | "mediumint" | "int32" | "uint16" | "serial" => "INTEGER".into(),
        "bigint" | "int8" | "int64" | "uint32" | "uint64" | "bigserial" => "BIGINT".into(),
        "smallint" | "int2" | "tinyint" | "int16" | "int8_t" | "uint8" => {
            if to == Dialect::Mysql && t.starts_with("tinyint(1)") { "TINYINT(1)".into() } else { "SMALLINT".into() }
        }
        "real" | "float4" | "float" | "float32" => "REAL".into(),
        "double" | "float8" | "float64" => {
            if to == Dialect::Postgres {
                "DOUBLE PRECISION".into()
            } else {
                "DOUBLE".into()
            }
        }
        "numeric" | "decimal" | "number" => keep_len("NUMERIC"),
        "bool" | "boolean" => {
            if to == Dialect::Sqlite {
                "INTEGER".into()
            } else {
                "BOOLEAN".into()
            }
        }
        "date" => "DATE".into(),
        "timestamp" | "timestamptz" | "datetime" | "datetime64" => {
            if to == Dialect::Mysql {
                "DATETIME".into()
            } else {
                "TIMESTAMP".into()
            }
        }
        "time" => "TIME".into(),
        "uuid" => {
            if to == Dialect::Postgres {
                "UUID".into()
            } else {
                "VARCHAR(36)".into()
            }
        }
        "json" | "jsonb" => match to {
            Dialect::Postgres => "JSONB".into(),
            Dialect::Mysql => "JSON".into(),
            _ => "TEXT".into(),
        },
        "bytea" | "blob" | "binary" | "varbinary" | "longblob" => {
            if to == Dialect::Postgres {
                "BYTEA".into()
            } else {
                "BLOB".into()
            }
        }
        "varchar" | "character" | "char" | "nvarchar" | "string" | "fixedstring"
            if to == Dialect::Mysql || t.contains('(') =>
        {
            keep_len("VARCHAR")
        }
        _ => {
            if to == Dialect::Mysql && c.primary_key {
                "VARCHAR(255)".into()
            } else {
                "TEXT".into()
            }
        }
    }
}

pub fn create_table_sql(t: &Table, schema: Option<&str>, name: &str, to: Dialect) -> String {
    let cols: Vec<String> = t
        .columns
        .iter()
        .map(|c| {
            format!("{} {}{}", to.quote_ident(&c.name), portable_type(c, to), if c.nullable { "" } else { " NOT NULL" })
        })
        .collect();
    let mut pk: Vec<&ColumnInfo> = t.columns.iter().filter(|c| c.primary_key).collect();
    pk.sort_by_key(|c| c.pk_position);
    let pk = if pk.is_empty() {
        String::new()
    } else {
        format!(", PRIMARY KEY ({})", pk.iter().map(|c| to.quote_ident(&c.name)).collect::<Vec<_>>().join(", "))
    };
    format!("CREATE TABLE {} ({}{pk})", to.qualified(schema, name), cols.join(", "))
}

fn insert_sql(target: &str, cols: &[String], rows: &[Vec<Cell>], d: Dialect) -> String {
    let values: Vec<String> =
        rows.iter().map(|r| format!("({})", r.iter().map(|c| d.literal(c)).collect::<Vec<_>>().join(", "))).collect();
    format!("INSERT INTO {target} ({}) VALUES {}", cols.join(", "), values.join(", "))
}

pub fn find_table(d: &mut dyn Driver, schema: &str, name: &str) -> Result<Table, String> {
    d.catalog(schema)?
        .schemas
        .into_iter()
        .flat_map(|s| s.tables)
        .find(|t| t.name == name)
        .ok_or_else(|| format!("table {schema}.{name} not found"))
}

pub fn read_page(
    d: &mut dyn Driver,
    dialect: Dialect,
    schema: &str,
    table: &str,
    order: &str,
    limit: usize,
    offset: usize,
) -> Result<QueryResult, String> {
    let sql = super::data::page_query(dialect, schema, table, "", order, limit, offset)?;
    d.execute(&sql, limit)
}

pub fn order_clause(t: &Table, d: Dialect) -> String {
    let mut pk: Vec<&ColumnInfo> = t.columns.iter().filter(|c| c.primary_key).collect();
    pk.sort_by_key(|c| c.pk_position);
    if pk.is_empty() {
        t.columns.first().map(|c| d.quote_ident(&c.name)).unwrap_or_default()
    } else {
        pk.iter().map(|c| d.quote_ident(&c.name)).collect::<Vec<_>>().join(", ")
    }
}

pub fn key_columns(t: &Table, chosen: &[String]) -> Vec<String> {
    if !chosen.is_empty() {
        return chosen.to_vec();
    }
    let mut pk: Vec<&ColumnInfo> = t.columns.iter().filter(|c| c.primary_key).collect();
    pk.sort_by_key(|c| c.pk_position);
    pk.iter().map(|c| c.name.clone()).collect()
}

fn key_of(row: &[Cell], idx: &[usize]) -> String {
    idx.iter().map(|&i| row.get(i).map(Cell::as_text).unwrap_or_default()).collect::<Vec<_>>().join("\u{1f}")
}

#[derive(Serialize, Default)]
pub struct CompareResult {
    pub only_source: usize,
    pub only_target: usize,
    pub changed: usize,
    pub same: usize,
    pub script: String,
    pub samples: Vec<Value>,
    pub truncated: bool,
}

#[allow(clippy::too_many_arguments)]
pub fn compare_rows(
    src_cols: &[String],
    src: &[Vec<Cell>],
    dst_cols: &[String],
    dst: &[Vec<Cell>],
    keys: &[String],
    target: &str,
    d: Dialect,
    delete_extra: bool,
) -> Result<CompareResult, String> {
    let pos =
        |cols: &[String], k: &str| cols.iter().position(|c| c == k).ok_or_else(|| format!("key column {k} is missing"));
    let sk: Vec<usize> = keys.iter().map(|k| pos(src_cols, k)).collect::<Result<_, _>>()?;
    let dk: Vec<usize> = keys.iter().map(|k| pos(dst_cols, k)).collect::<Result<_, _>>()?;
    let common: Vec<(String, usize, usize)> = src_cols
        .iter()
        .enumerate()
        .filter_map(|(i, c)| dst_cols.iter().position(|x| x == c).map(|j| (c.clone(), i, j)))
        .collect();
    let dmap: HashMap<String, &Vec<Cell>> = dst.iter().map(|r| (key_of(r, &dk), r)).collect();
    let mut seen = std::collections::HashSet::new();
    let mut out = CompareResult::default();
    let mut stmts = Vec::new();
    let where_key = |row: &[Cell]| {
        keys.iter()
            .zip(&sk)
            .map(|(k, &i)| format!("{} = {}", d.quote_ident(k), d.literal(&row[i])))
            .collect::<Vec<_>>()
            .join(" AND ")
    };
    let all_cols: Vec<String> = common.iter().map(|(c, _, _)| d.quote_ident(c)).collect();
    for r in src {
        let k = key_of(r, &sk);
        seen.insert(k.clone());
        match dmap.get(&k) {
            None => {
                out.only_source += 1;
                stmts.push(insert_sql(target, &all_cols, &[common.iter().map(|(_, i, _)| r[*i].clone()).collect()], d));
                if out.samples.len() < 50 {
                    out.samples.push(json!({ "kind": "missing", "key": k.replace('\u{1f}', ", ") }));
                }
            }
            Some(other) => {
                let diffs: Vec<&(String, usize, usize)> =
                    common.iter().filter(|(_, i, j)| r[*i].as_text() != other[*j].as_text()).collect();
                if diffs.is_empty() {
                    out.same += 1;
                } else {
                    out.changed += 1;
                    stmts.push(format!(
                        "UPDATE {target} SET {} WHERE {}",
                        diffs
                            .iter()
                            .map(|(c, i, _)| format!("{} = {}", d.quote_ident(c), d.literal(&r[*i])))
                            .collect::<Vec<_>>()
                            .join(", "),
                        where_key(r)
                    ));
                    if out.samples.len() < 50 {
                        out.samples.push(json!({ "kind": "changed", "key": k.replace('\u{1f}', ", "), "columns": diffs.iter().map(|(c, i, j)| json!({ "column": c, "source": r[*i].as_text(), "target": other[*j].as_text() })).collect::<Vec<_>>() }));
                    }
                }
            }
        }
    }
    for r in dst {
        let k = key_of(r, &dk);
        if !seen.contains(&k) {
            out.only_target += 1;
            if delete_extra {
                stmts.push(format!(
                    "DELETE FROM {target} WHERE {}",
                    keys.iter()
                        .zip(&dk)
                        .map(|(kc, &i)| format!("{} = {}", d.quote_ident(kc), d.literal(&r[i])))
                        .collect::<Vec<_>>()
                        .join(" AND ")
                ));
            }
            if out.samples.len() < 50 {
                out.samples.push(json!({ "kind": "extra", "key": k.replace('\u{1f}', ", ") }));
            }
        }
    }
    out.script = stmts.iter().map(|s| format!("{s};\n")).collect();
    Ok(out)
}

pub fn transfer_batches(cols: &[String], rows: &[Vec<Cell>], target: &str, d: Dialect) -> Vec<String> {
    let qcols: Vec<String> = cols.iter().map(|c| d.quote_ident(c)).collect();
    rows.chunks(500).map(|chunk| insert_sql(target, &qcols, chunk, d)).collect()
}

fn kind_from(name: &str) -> Option<Kind> {
    let n = name.to_ascii_lowercase();
    Some(
        if n.contains("postgres")
            || n.contains("cockroach")
            || n.contains("redshift")
            || n.contains("greenplum")
            || n.contains("yugabyte")
            || n.contains("timescale")
        {
            Kind::Postgres
        } else if n.contains("mysql")
            || n.contains("maria")
            || n.contains("tidb")
            || n.contains("doris")
            || n.contains("starrocks")
            || n.contains("oceanbase")
        {
            Kind::Mysql
        } else if n.contains("sqlite") {
            Kind::Sqlite
        } else if n.contains("duckdb") {
            Kind::Duckdb
        } else if n.contains("clickhouse") {
            Kind::Clickhouse
        } else if n.contains("mongo") {
            Kind::Mongo
        } else if n.contains("redis") {
            Kind::Redis
        } else if n.contains("elastic") || n.contains("opensearch") {
            Kind::Elastic
        } else {
            return None;
        },
    )
}

pub fn dbeaver_paths() -> Vec<PathBuf> {
    let home =
        std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from).unwrap_or_default();
    let appdata = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_default();
    [
        home.join(".local/share/DBeaverData/workspace6/General/.dbeaver/data-sources.json"),
        home.join("Library/DBeaverData/workspace6/General/.dbeaver/data-sources.json"),
        appdata.join("DBeaverData/workspace6/General/.dbeaver/data-sources.json"),
    ]
    .into_iter()
    .filter(|p| p.is_file())
    .collect()
}

pub fn import_connections(path: &Path) -> Result<Vec<DataSource>, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut out = Vec::new();
    if text.trim_start().starts_with('{') {
        let v: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
        for (id, c) in v["connections"].as_object().into_iter().flatten() {
            let cfg = &c["configuration"];
            let kind = kind_from(c["provider"].as_str().unwrap_or(""))
                .or_else(|| kind_from(c["driver"].as_str().unwrap_or("")));
            let Some(kind) = kind else { continue };
            let mut s = DataSource {
                id: super::source::new_id(c["name"].as_str().unwrap_or(id)),
                name: c["name"].as_str().unwrap_or(id).to_string(),
                kind,
                host: cfg["host"].as_str().unwrap_or("localhost").to_string(),
                port: cfg["port"]
                    .as_str()
                    .and_then(|p| p.parse().ok())
                    .or_else(|| cfg["port"].as_u64().map(|p| p as u16))
                    .unwrap_or(0),
                user: cfg["user"].as_str().unwrap_or("").to_string(),
                database: cfg["database"].as_str().unwrap_or("").to_string(),
                ..Default::default()
            };
            if kind.file_based() {
                s.file = cfg["database"]
                    .as_str()
                    .or(cfg["url"].as_str().and_then(|u| u.rsplit(':').next()))
                    .unwrap_or("")
                    .to_string();
                s.database.clear();
            }
            if let Some(color) = c["color"].as_str() {
                s.color = color.to_string();
            }
            if c["read-only"].as_bool() == Some(true) {
                s.read_only = true;
            }
            out.push(s);
        }
        return Ok(out);
    }
    let conn_re = regex::Regex::new(r"(?s)<Connection\s([^>]*?)/?>").unwrap();
    let attr = |a: &str, k: &str| {
        regex::Regex::new(&format!(r#"\b{k}="([^"]*)""#)).ok().and_then(|r| r.captures(a).map(|c| xml_unescape(&c[1])))
    };
    for c in conn_re.captures_iter(&text) {
        let a = &c[1];
        let Some(kind) = attr(a, "ConnType").and_then(|t| kind_from(&t)) else { continue };
        let name = attr(a, "ConnectionName").or_else(|| attr(a, "ConnName")).unwrap_or_else(|| "imported".into());
        let mut s = DataSource {
            id: super::source::new_id(&name),
            name,
            kind,
            host: attr(a, "Host").unwrap_or_else(|| "localhost".into()),
            port: attr(a, "Port").and_then(|p| p.parse().ok()).unwrap_or(0),
            user: attr(a, "UserName").unwrap_or_default(),
            database: attr(a, "Database").or_else(|| attr(a, "InitialDatabase")).unwrap_or_default(),
            ..Default::default()
        };
        if kind.file_based() {
            s.file = attr(a, "DatabaseFileName").unwrap_or_default();
        }
        out.push(s);
    }
    if out.is_empty() {
        return Err("no supported connections found (DBeaver data-sources.json or Navicat .ncx)".into());
    }
    Ok(out)
}

const MAGIC: &[u8] = b"CODEXA-DS1";

fn derive(pass: &str, salt: &[u8]) -> [u8; 32] {
    let mut key = [0u8; 32];
    extras::sha2::pbkdf2_hmac_sha256(pass.as_bytes(), salt, 310_000, &mut key);
    key
}

pub fn encrypt(plain: &[u8], pass: &str) -> Result<Vec<u8>, String> {
    if pass.chars().count() < 8 {
        return Err("use a passphrase of at least 8 characters".into());
    }
    // 24 bytes of salt and a 12-byte nonce, then ChaCha20-Poly1305's ciphertext and tag (extras's own).
    let mut salt = [0u8; 24];
    let mut nonce = [0u8; extras::chacha::NONCE];
    extras::random::fill(&mut salt).map_err(|e| e.to_string())?;
    extras::random::fill(&mut nonce).map_err(|e| e.to_string())?;
    let mut ct = plain.to_vec();
    let tag = extras::chacha::seal_in_place(&derive(pass, &salt), &nonce, &[], &mut ct);
    let mut out = MAGIC.to_vec();
    out.extend_from_slice(&salt);
    out.extend_from_slice(&nonce);
    out.extend(ct);
    out.extend_from_slice(&tag);
    Ok(out)
}

pub fn decrypt(data: &[u8], pass: &str) -> Result<Vec<u8>, String> {
    let rest = data.strip_prefix(MAGIC).ok_or("not a Cascade IDE connection export")?;
    if rest.len() < 24 + 12 + 16 {
        return Err("the file is truncated".into());
    }
    let (salt, rest) = rest.split_at(24);
    let (nonce, sealed) = rest.split_at(12);
    let (ct, tag) = sealed.split_at(sealed.len() - 16);
    let nonce: &[u8; 12] = nonce.try_into().map_err(|_| "the file is truncated")?;
    let mut plain = ct.to_vec();
    if extras::chacha::open_in_place(&derive(pass, salt), nonce, &[], &mut plain, tag) {
        Ok(plain)
    } else {
        Err("wrong passphrase or damaged file".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::super::Column;
    use super::*;

    #[test]
    fn xlsx_roundtrip() {
        let r = QueryResult {
            columns: vec![
                Column { name: "id".into(), type_name: String::new() },
                Column { name: "name & co".into(), type_name: String::new() },
            ],
            rows: vec![vec![Cell::Int(1), Cell::Text("a<b>".into())], vec![Cell::Float(2.5), Cell::Null]],
            ..Default::default()
        };
        let bytes = xlsx_write(&r, "Data");
        assert_eq!(&bytes[..2], b"PK");
        let back = xlsx_read(&bytes).unwrap();
        assert_eq!(back[0], vec!["id", "name & co"]);
        assert_eq!(back[1], vec!["1", "a<b>"]);
        assert_eq!(back[2][0], "2.5");
        assert_eq!(col_name(27), "AB");
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn compare_and_sync() {
        let cols = vec!["id".to_string(), "v".to_string()];
        let src = vec![vec![Cell::Int(1), Cell::Text("a".into())], vec![Cell::Int(2), Cell::Text("b".into())]];
        let dst = vec![vec![Cell::Int(2), Cell::Text("x".into())], vec![Cell::Int(3), Cell::Text("c".into())]];
        let r = compare_rows(&cols, &src, &cols, &dst, &["id".into()], "\"t\"", Dialect::Postgres, true).unwrap();
        assert_eq!((r.only_source, r.changed, r.only_target, r.same), (1, 1, 1, 0));
        assert!(r.script.contains("INSERT INTO \"t\" (\"id\", \"v\") VALUES (1, 'a');"));
        assert!(r.script.contains("UPDATE \"t\" SET \"v\" = 'b' WHERE \"id\" = 2;"));
        assert!(r.script.contains("DELETE FROM \"t\" WHERE \"id\" = 3;"));
    }

    #[test]
    fn imports_dbeaver_and_navicat() {
        let dir = std::env::temp_dir().join(format!("cascade-ide-imp-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("ds.json"), r#"{"connections":{"pg-1":{"provider":"postgresql","name":"Prod","read-only":true,"configuration":{"host":"db","port":"5433","database":"app","user":"u"}},"x":{"provider":"oracle","name":"skip","configuration":{}}}}"#).unwrap();
        let v = import_connections(&dir.join("ds.json")).unwrap();
        assert_eq!(v.len(), 1);
        assert_eq!((v[0].kind, v[0].port, v[0].read_only, v[0].database.as_str()), (Kind::Postgres, 5433, true, "app"));
        std::fs::write(dir.join("c.ncx"), r#"<Connections><Connection ConnectionName="My" ConnType="MYSQL" Host="h" Port="3307" UserName="root" /></Connections>"#).unwrap();
        let v = import_connections(&dir.join("c.ncx")).unwrap();
        assert_eq!((v[0].kind, v[0].port, v[0].host.as_str()), (Kind::Mysql, 3307, "h"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn encrypts() {
        let e = encrypt(b"secret config", "correct horse").unwrap();
        assert_eq!(decrypt(&e, "correct horse").unwrap(), b"secret config");
        assert!(decrypt(&e, "wrong pass!").is_err());
        assert!(encrypt(b"x", "short").is_err());
    }

    #[test]
    fn portable_create() {
        let t = Table {
            columns: vec![
                ColumnInfo {
                    name: "id".into(),
                    data_type: "int8".into(),
                    primary_key: true,
                    pk_position: 1,
                    ..Default::default()
                },
                ColumnInfo { name: "n".into(), data_type: "varchar(20)".into(), nullable: true, ..Default::default() },
            ],
            ..Default::default()
        };
        assert_eq!(
            create_table_sql(&t, None, "t", Dialect::Mysql),
            "CREATE TABLE `t` (`id` BIGINT NOT NULL, `n` VARCHAR(20), PRIMARY KEY (`id`))"
        );
    }
}
