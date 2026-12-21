//! EditorConfig: the settings for a file from the `.editorconfig` files above it.

use std::collections::HashMap;
use std::path::Path;

fn glob_to_regex(glob: &str) -> String {
    let mut out = String::new();
    let chars: Vec<char> = glob.chars().collect();
    let mut i = 0;
    let mut brace = 0;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '*' if chars.get(i + 1) == Some(&'*') => {
                out.push_str(".*");
                i += 1;
            }
            '*' => out.push_str("[^/]*"),
            '?' => out.push_str("[^/]"),
            '{' => {
                brace += 1;
                out.push_str("(?:");
            }
            '}' if brace > 0 => {
                brace -= 1;
                out.push(')');
            }
            ',' if brace > 0 => out.push('|'),
            '[' => {
                let end = chars[i..].iter().position(|&x| x == ']').map(|p| i + p);
                match end {
                    Some(e) => {
                        let inner: String = chars[i + 1..e].iter().collect();
                        out.push('[');
                        out.push_str(&inner.replacen('!', "^", 1).replace('\\', "\\\\"));
                        out.push(']');
                        i = e;
                    }
                    None => out.push_str("\\["),
                }
            }
            c => out.push_str(&regex::escape(&c.to_string())),
        }
        i += 1;
    }
    out
}

fn matches(section: &str, rel: &str) -> bool {
    let pat = if section.contains('/') { section.trim_start_matches('/').to_string() } else { format!("**/{section}") };
    let re = format!("^(?:{})$", glob_to_regex(&pat).replacen(".*/", "(?:.*/)?", 1));
    regex::Regex::new(&re).is_ok_and(|r| r.is_match(rel))
}

pub fn props(path: &Path) -> HashMap<String, String> {
    let mut chain = Vec::new();
    let mut dir = path.parent();
    while let Some(d) = dir {
        let f = d.join(".editorconfig");
        if let Ok(text) = std::fs::read_to_string(&f) {
            let root = text.lines().any(|l| l.trim().replace(' ', "").eq_ignore_ascii_case("root=true"));
            chain.push((d.to_path_buf(), text));
            if root {
                break;
            }
        }
        dir = d.parent();
    }
    let mut out = HashMap::new();
    for (d, text) in chain.into_iter().rev() {
        let rel = path.strip_prefix(&d).map(|p| p.to_string_lossy().replace('\\', "/")).unwrap_or_default();
        let mut active = false;
        for line in text.lines() {
            let l = line.trim();
            if l.is_empty() || l.starts_with('#') || l.starts_with(';') {
                continue;
            }
            if l.starts_with('[') && l.ends_with(']') {
                active = matches(&l[1..l.len() - 1], &rel);
                continue;
            }
            if active && let Some((k, v)) = l.split_once('=') {
                out.insert(k.trim().to_ascii_lowercase(), v.trim().to_ascii_lowercase());
            }
        }
    }
    if out.get("indent_size").is_some_and(|v| v == "tab")
        && let Some(tw) = out.get("tab_width").cloned()
    {
        out.insert("indent_size".into(), tw);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_sections() {
        let dir = std::env::temp_dir().join(format!("cascade-ide-ec-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("src/lib")).unwrap();
        std::fs::write(dir.join(".editorconfig"), "root = true\n[*]\nindent_style = space\nindent_size = 4\ninsert_final_newline = true\ntrim_trailing_whitespace = true\n[*.{js,ts}]\nindent_size = 2\n[Makefile]\nindent_style = tab\n[src/lib/**.py]\nindent_size = 8\n").unwrap();
        assert_eq!(props(&dir.join("a.ts"))["indent_size"], "2");
        assert_eq!(props(&dir.join("x/y.js"))["indent_size"], "2");
        assert_eq!(props(&dir.join("Makefile"))["indent_style"], "tab");
        assert_eq!(props(&dir.join("src/lib/m.py"))["indent_size"], "8");
        assert_eq!(props(&dir.join("main.rs"))["indent_size"], "4");
        std::fs::remove_dir_all(&dir).ok();
    }
}
