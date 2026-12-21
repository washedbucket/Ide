//! Rearranging members of a type into a conventional order.

use crate::lang::analyze::analyze;
use crate::lang::{Language, SymKind};

fn rank(kind: SymKind, name: &str, class: &str) -> u8 {
    match kind {
        SymKind::Constant => 0,
        SymKind::Field | SymKind::Variable => 1,
        SymKind::EnumMember => 1,
        SymKind::Method | SymKind::Function
            if matches!(name, "__init__" | "constructor" | "new" | "init" | "__new__") || name == class =>
        {
            2
        }
        SymKind::Method | SymKind::Function if name.starts_with("__") && name.ends_with("__") => 3,
        SymKind::Method | SymKind::Function => 4,
        _ => 5,
    }
}

pub fn rearrange(lang: &Language, text: &str, line: u32) -> Result<String, String> {
    let a = analyze(lang, text);
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let classes: Vec<usize> = a
        .symbols
        .iter()
        .enumerate()
        .filter(|(_, s)| {
            matches!(
                s.kind,
                SymKind::Class | SymKind::Struct | SymKind::Interface | SymKind::Enum | SymKind::Impl | SymKind::Trait
            )
        })
        .map(|(i, _)| i)
        .collect();
    let ci = classes
        .iter()
        .copied()
        .filter(|&i| a.symbols[i].line <= line && a.symbols[i].end_line >= line)
        .max_by_key(|&i| a.symbols[i].line)
        .or_else(|| classes.first().copied())
        .ok_or("put the cursor inside a class")?;
    let class = &a.symbols[ci];
    let mut kids: Vec<usize> =
        a.symbols.iter().enumerate().filter(|(_, s)| s.container == Some(ci)).map(|(i, _)| i).collect();
    kids.sort_by_key(|&i| a.symbols[i].line);
    let spans: Vec<(u32, u32)> = kids.iter().map(|&i| (a.symbols[i].line, a.symbols[i].end_line)).collect();
    kids.retain(|&i| {
        let s = &a.symbols[i];
        !spans.iter().any(|&(l, e)| l < s.line && e >= s.end_line.max(s.line))
    });
    let is_comment = |t: &str| t.starts_with("//") || t.starts_with('#') || t.starts_with("/*") || t.starts_with('*');
    if kids.len() < 2 {
        return Ok(text.to_string());
    }
    let mut blocks: Vec<(u8, usize, usize)> = Vec::new();
    let mut prev_end = class.line as usize;
    for (n, &k) in kids.iter().enumerate() {
        let s = &a.symbols[k];
        let mut start = s.line as usize;
        while start > prev_end + 1 {
            let t = lines[start - 2].trim();
            if is_comment(t) || t.starts_with('@') {
                start -= 1;
            } else {
                break;
            }
        }
        let mut end = (s.end_line as usize).max(s.line as usize).min(class.end_line as usize);
        while end > s.line as usize && (lines[end - 1].trim().is_empty() || is_comment(lines[end - 1].trim())) {
            end -= 1;
        }
        if start <= prev_end || end >= class.end_line as usize && n + 1 < kids.len() {
            return Err("members overlap; nothing was changed".into());
        }
        blocks.push((rank(s.kind, &s.name, &class.name), start, end));
        prev_end = end;
    }
    for w in blocks.windows(2) {
        let gap = &lines[w[0].2..w[1].1 - 1];
        if gap.iter().any(|l| !l.trim().is_empty()) {
            return Err("code between members would be lost; nothing was changed".into());
        }
    }
    let mut sorted = blocks.clone();
    sorted.sort_by_key(|b| b.0);
    if sorted == blocks {
        return Ok(text.to_string());
    }
    let first = blocks[0].1;
    let last = blocks[blocks.len() - 1].2;
    let mut out = String::new();
    for l in &lines[..first - 1] {
        out.push_str(l);
    }
    for (i, b) in sorted.iter().enumerate() {
        if i > 0 {
            let compact = b.0 <= 1 && sorted[i - 1].0 == b.0 && b.1 == b.2;
            if !compact {
                out.push('\n');
            }
        }
        for l in &lines[b.1 - 1..b.2] {
            out.push_str(l);
        }
        if !out.ends_with('\n') {
            out.push('\n');
        }
    }
    for l in &lines[last..] {
        out.push_str(l);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lang::for_path;
    use std::path::Path;

    #[test]
    fn orders_fields_constructor_methods() {
        let src = "class A:\n    def run(self):\n        pass\n\n    # build it\n    def __init__(self):\n        self.x = 1\n\n    def __repr__(self):\n        return 'A'\n";
        let l = for_path(Path::new("a.py")).unwrap();
        let out = rearrange(l, src, 2).unwrap();
        assert_eq!(
            out,
            "class A:\n    # build it\n    def __init__(self):\n        self.x = 1\n\n    def __repr__(self):\n        return 'A'\n\n    def run(self):\n        pass\n"
        );
    }
}
