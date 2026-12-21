//! File utilities: hex view, text encodings and converting files between them.

use serde::Serialize;
use std::io::{Read, Seek, SeekFrom};

#[derive(Serialize)]
pub struct HexRow {
    pub offset: u64,
    pub hex: String,
    pub ascii: String,
}

#[derive(Serialize)]
pub struct HexPage {
    pub size: u64,
    pub offset: u64,
    pub rows: Vec<HexRow>,
}

pub fn hex_page(path: &str, offset: u64, len: usize) -> Result<HexPage, String> {
    let mut f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let size = f.metadata().map_err(|e| e.to_string())?.len();
    let offset = (offset.min(size) / 16) * 16;
    f.seek(SeekFrom::Start(offset)).map_err(|e| e.to_string())?;
    let mut buf = vec![0u8; len.clamp(16, 1 << 20)];
    let n = f.read(&mut buf).map_err(|e| e.to_string())?;
    buf.truncate(n);
    let rows = buf
        .chunks(16)
        .enumerate()
        .map(|(i, c)| HexRow {
            offset: offset + (i * 16) as u64,
            hex: c.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" "),
            ascii: c.iter().map(|&b| if (0x20..0x7f).contains(&b) { b as char } else { '.' }).collect(),
        })
        .collect();
    Ok(HexPage { size, offset, rows })
}

pub fn decode(bytes: &[u8], encoding: &str) -> Result<String, String> {
    let enc = encoding.to_ascii_lowercase().replace(['-', '_'], "");
    Ok(match enc.as_str() {
        "utf8" => String::from_utf8_lossy(bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes)).into_owned(),
        "latin1" | "iso88591" => bytes.iter().map(|&b| b as char).collect(),
        "windows1252" | "cp1252" => bytes.iter().map(|&b| cp1252(b)).collect(),
        "utf16le" | "utf16be" | "utf16" => {
            let be = enc == "utf16be" || (enc == "utf16" && bytes.starts_with(&[0xfe, 0xff]));
            let body =
                if bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]) { &bytes[2..] } else { bytes };
            let units: Vec<u16> = body
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| if be { u16::from_be_bytes([c[0], c[1]]) } else { u16::from_le_bytes([c[0], c[1]]) })
                .collect();
            String::from_utf16_lossy(&units)
        }
        _ => return Err(format!("unsupported encoding {encoding}")),
    })
}

pub fn encode(text: &str, encoding: &str) -> Result<Vec<u8>, String> {
    let enc = encoding.to_ascii_lowercase().replace(['-', '_'], "");
    Ok(match enc.as_str() {
        "utf8" => text.as_bytes().to_vec(),
        "utf8bom" => [&[0xef, 0xbb, 0xbf][..], text.as_bytes()].concat(),
        "latin1" | "iso88591" | "windows1252" | "cp1252" => text
            .chars()
            .map(|c| {
                let u = c as u32;
                if u < 256 {
                    Ok(u as u8)
                } else {
                    (0x80u8..=0x9f).find(|&b| cp1252(b) == c).ok_or(format!("`{c}` cannot be written as {encoding}"))
                }
            })
            .collect::<Result<Vec<u8>, String>>()?,
        "utf16le" => {
            [&[0xff, 0xfe][..], &text.encode_utf16().flat_map(|u| u.to_le_bytes()).collect::<Vec<u8>>()].concat()
        }
        "utf16be" => {
            [&[0xfe, 0xff][..], &text.encode_utf16().flat_map(|u| u.to_be_bytes()).collect::<Vec<u8>>()].concat()
        }
        _ => return Err(format!("unsupported encoding {encoding}")),
    })
}

fn cp1252(b: u8) -> char {
    const HI: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž', '\u{8f}', '\u{90}', '‘',
        '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}', 'ž', 'Ÿ',
    ];
    if (0x80..0xa0).contains(&b) { HI[(b - 0x80) as usize] } else { b as char }
}

#[derive(Serialize)]
pub struct FileInfo {
    pub size: u64,
    pub lines: usize,
    pub words: usize,
    pub chars: usize,
    pub encoding: String,
    pub line_ending: String,
    pub bom: bool,
    pub binary: bool,
    pub modified: u64,
}

pub fn guess_encoding(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(&[0xef, 0xbb, 0xbf]) {
        "utf-8-bom"
    } else if bytes.starts_with(&[0xff, 0xfe]) {
        "utf-16le"
    } else if bytes.starts_with(&[0xfe, 0xff]) {
        "utf-16be"
    } else if std::str::from_utf8(bytes).is_ok() {
        "utf-8"
    } else {
        "windows-1252"
    }
}

pub fn file_info(path: &str) -> Result<FileInfo, String> {
    let m = std::fs::metadata(path).map_err(|e| e.to_string())?;
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let binary = bytes.iter().take(8192).any(|&b| b == 0)
        && !bytes.starts_with(&[0xff, 0xfe])
        && !bytes.starts_with(&[0xfe, 0xff]);
    let enc = guess_encoding(&bytes);
    let text = if binary {
        String::new()
    } else {
        decode(&bytes, if enc == "utf-8-bom" { "utf-8" } else { enc }).unwrap_or_default()
    };
    let crlf = text.matches("\r\n").count();
    let lf = text.matches('\n').count() - crlf;
    let cr = text.matches('\r').count() - crlf;
    let line_ending = match (crlf > 0, lf > 0, cr > 0) {
        (true, false, false) => "CRLF",
        (false, true, false) => "LF",
        (false, false, true) => "CR",
        (false, false, false) => "none",
        _ => "mixed",
    };
    Ok(FileInfo {
        size: m.len(),
        lines: if text.is_empty() { 0 } else { text.lines().count() },
        words: text.split_whitespace().count(),
        chars: text.chars().count(),
        encoding: enc.into(),
        line_ending: line_ending.into(),
        bom: enc == "utf-8-bom" || enc.starts_with("utf-16"),
        binary,
        modified: m
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0),
    })
}

pub fn convert_file(path: &str, from: &str, to: &str, line_ending: Option<&str>) -> Result<(), String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let mut text = decode(&bytes, from)?;
    if let Some(le) = line_ending {
        let norm = text.replace("\r\n", "\n").replace('\r', "\n");
        text = match le {
            "CRLF" => norm.replace('\n', "\r\n"),
            "CR" => norm.replace('\n', "\r"),
            _ => norm,
        };
    }
    std::fs::write(path, encode(&text, to)?).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_encodings() {
        for enc in ["utf-8", "utf-16le", "utf-16be", "windows-1252"] {
            let b = encode("Grüße €", enc).unwrap();
            assert_eq!(decode(&b, if enc == "utf-8" { "utf-8" } else { enc }).unwrap(), "Grüße €", "{enc}");
        }
        assert!(encode("日本", "latin1").is_err());
        assert_eq!(guess_encoding(&encode("x", "utf-16le").unwrap()), "utf-16le");
    }
}
