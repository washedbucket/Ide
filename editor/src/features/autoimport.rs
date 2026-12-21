//! Automatic imports: where an import belongs in a file and the import line that brings in a symbol from another file.

use crate::lang::analyze::Symbol;
use crate::lang::{Language, SymKind};
use std::path::Path;

pub struct Import {
    pub at: usize,
    pub text: String,
    pub label: String,
}

fn last_import_end(text: &str, is_import: impl Fn(&str) -> bool) -> Option<usize> {
    let mut end = None;
    let mut off = 0;
    let mut in_multi = false;
    for line in text.split_inclusive('\n') {
        let t = line.trim_start();
        if in_multi {
            if t.contains(')') || t.contains('}') || t.trim_end().ends_with(';') {
                in_multi = false;
                end = Some(off + line.len());
            }
        } else if is_import(t) {
            let open = t.matches(['(', '{']).count();
            let close = t.matches([')', '}']).count();
            if open > close {
                in_multi = true;
            } else {
                end = Some(off + line.len());
            }
        } else if !(t.is_empty()
            || t.starts_with("//")
            || t.starts_with('#')
            || t.starts_with("/*")
            || t.starts_with('*')
            || t.starts_with("\"use ")
            || t.starts_with("'use "))
            && end.is_some()
        {
            break;
        }
        off += line.len();
    }
    end
}

fn header_end(text: &str) -> usize {
    let mut off = 0;
    for line in text.split_inclusive('\n') {
        let t = line.trim_start();
        if t.starts_with("#!")
            || t.starts_with("//!")
            || t.starts_with("#![")
            || t.starts_with("\"use ")
            || t.starts_with("'use ")
            || t.starts_with("# -*-")
            || (t.starts_with("\"\"\"") && off == 0)
        {
            off += line.len();
            continue;
        }
        break;
    }
    off
}

fn exported(lang: &str, s: &Symbol) -> bool {
    let sig = s.signature.trim_start();
    match lang {
        "rust" => sig.starts_with("pub"),
        "javascript" | "javascriptreact" | "typescript" | "typescriptreact" => sig.starts_with("export"),
        "python" => !s.name.starts_with('_'),
        "java" | "kotlin" => {
            matches!(s.kind, SymKind::Class | SymKind::Interface | SymKind::Enum | SymKind::Struct)
                && !sig.contains("private ")
        }
        _ => false,
    }
}

pub fn import_for(
    lang: &Language,
    text: &str,
    file: &Path,
    def: &Path,
    def_text: Option<&str>,
    s: &Symbol,
    root: &Path,
) -> Option<Import> {
    if file == def || s.depth > 0 || !exported(&lang.id, s) {
        return None;
    }
    let name = &s.name;
    let id = lang.id.as_str();
    match id {
        "javascript" | "javascriptreact" | "typescript" | "typescriptreact" => {
            let dir = file.parent()?;
            let mut rel = pathdiff(dir, &def.with_extension(""))?;
            if rel.ends_with("/index") {
                rel.truncate(rel.len() - 6);
            }
            if !rel.starts_with('.') {
                rel = format!("./{rel}");
            }
            let default_export = s.signature.contains("export default");
            let existing =
                regex::Regex::new(&format!(r#"import\s*\{{([^}}]*)\}}\s*from\s*['"]{}['"]"#, regex::escape(&rel)))
                    .ok()?;
            if let Some(c) = existing.captures(text) {
                if c[1].split(',').any(|x| x.trim() == name) {
                    return None;
                }
                let m = c.get(1)?;
                let inner = m.as_str().trim_end();
                let sep = if inner.trim().is_empty() { " " } else { ", " };
                return Some(Import {
                    at: m.start() + inner.len(),
                    text: format!("{sep}{name}{}", if inner.trim().is_empty() { " " } else { "" }),
                    label: format!("import {{ {name} }} from '{rel}'"),
                });
            }
            let quote = if text.contains("from \"") { '"' } else { '\'' };
            let semi = if text.contains("';\n")
                || text.contains("\";\n")
                || !text.contains("from '") && !text.contains("from \"")
            {
                ";"
            } else {
                ""
            };
            let line = if default_export {
                format!("import {name} from {quote}{rel}{quote}{semi}\n")
            } else {
                format!("import {{ {name} }} from {quote}{rel}{quote}{semi}\n")
            };
            let at = last_import_end(text, |t| t.starts_with("import ") || t.starts_with("import{"))
                .unwrap_or_else(|| header_end(text));
            Some(Import { at, label: line.trim().to_string(), text: line })
        }
        "python" => {
            let rel = def.strip_prefix(root).ok()?;
            let mut parts: Vec<String> =
                rel.with_extension("").components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
            if parts.first().is_some_and(|p| p == "src" || p == "lib") && parts.len() > 1 {
                parts.remove(0);
            }
            if parts.last().is_some_and(|p| p == "__init__") {
                parts.pop();
            }
            let module = parts.join(".");
            if module.is_empty() {
                return None;
            }
            let existing =
                regex::Regex::new(&format!(r"(?m)^from\s+{}\s+import\s+(.+)$", regex::escape(&module))).ok()?;
            if let Some(c) = existing.captures(text) {
                let m = c.get(1)?;
                if m.as_str().split(',').any(|x| x.trim().trim_matches(['(', ')']) == name)
                    || m.as_str().trim().starts_with('(')
                {
                    return None;
                }
                return Some(Import {
                    at: m.end(),
                    text: format!(", {name}"),
                    label: format!("from {module} import {name}"),
                });
            }
            let line = format!("from {module} import {name}\n");
            let at = last_import_end(text, |t| t.starts_with("import ") || t.starts_with("from "))
                .unwrap_or_else(|| header_end(text));
            Some(Import { at, label: line.trim().to_string(), text: line })
        }
        "rust" => {
            let module = super::moves::rust_mod_path(root, def)?;
            let path = format!("crate::{module}::{name}");
            if text.contains(&path)
                || regex::Regex::new(&format!(
                    r"use\s+crate::{}::\{{[^}}]*\b{}\b",
                    regex::escape(&module),
                    regex::escape(name)
                ))
                .ok()?
                .is_match(text)
            {
                return None;
            }
            let line = format!("use {path};\n");
            let at = last_import_end(text, |t| t.starts_with("use ") || t.starts_with("pub use "))
                .unwrap_or_else(|| header_end(text));
            Some(Import { at, label: line.trim().to_string(), text: line })
        }
        "java" | "kotlin" => {
            let dt = def_text?;
            let pkg = regex::Regex::new(r"(?m)^\s*package\s+([\w.]+)").ok()?.captures(dt)?[1].to_string();
            let own = regex::Regex::new(r"(?m)^\s*package\s+([\w.]+)")
                .ok()?
                .captures(text)
                .map(|c| c[1].to_string())
                .unwrap_or_default();
            if pkg == own {
                return None;
            }
            let fq = format!("{pkg}.{name}");
            if text.contains(&format!("import {fq}")) || text.contains(&format!("import {pkg}.*")) {
                return None;
            }
            let line = format!("import {fq}{}\n", if id == "java" { ";" } else { "" });
            let at = last_import_end(text, |t| t.starts_with("import "))
                .or_else(|| last_import_end(text, |t| t.starts_with("package ")))
                .unwrap_or(0);
            let text_line = if last_import_end(text, |t| t.starts_with("import ")).is_none() {
                format!("\n{line}")
            } else {
                line.clone()
            };
            Some(Import { at, label: line.trim().to_string(), text: text_line })
        }
        _ => None,
    }
}

fn pathdiff(from_dir: &Path, to: &Path) -> Option<String> {
    let a: Vec<_> = from_dir.components().collect();
    let b: Vec<_> = to.components().collect();
    let common = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let mut parts: Vec<String> = std::iter::repeat_n("..".to_string(), a.len() - common).collect();
    parts.extend(b[common..].iter().map(|c| c.as_os_str().to_string_lossy().into_owned()));
    Some(parts.join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lang::analyze::analyze;
    use crate::lang::for_path;

    fn sym(path: &str, src: &str, name: &str) -> Symbol {
        analyze(for_path(Path::new(path)).unwrap(), src).symbols.into_iter().find(|s| s.name == name).unwrap()
    }

    #[test]
    fn builds_imports() {
        let root = Path::new("/p");
        let ts = for_path(Path::new("a.ts")).unwrap();
        let s = sym("u.ts", "export function helper() {}\n", "helper");
        let text = "import { a } from './x';\n\nhelper\n";
        let i = import_for(ts, text, &root.join("src/app.ts"), &root.join("src/util/u.ts"), None, &s, root).unwrap();
        assert_eq!((i.at, i.text.as_str()), (25, "import { helper } from './util/u';\n"));
        let text2 = "import { other } from './util/u';\n";
        let i = import_for(ts, text2, &root.join("src/app.ts"), &root.join("src/util/u.ts"), None, &s, root).unwrap();
        assert_eq!(
            format!("{}{}{}", &text2[..i.at], i.text, &text2[i.at..]),
            "import { other, helper } from './util/u';\n"
        );
        let py = for_path(Path::new("a.py")).unwrap();
        let ps = sym("h.py", "def go():\n    pass\n", "go");
        let i =
            import_for(py, "import os\n\nx = 1\n", &root.join("main.py"), &root.join("src/pkg/h.py"), None, &ps, root)
                .unwrap();
        assert_eq!((i.at, i.text.as_str()), (10, "from pkg.h import go\n"));
        let jv = for_path(Path::new("A.java")).unwrap();
        let js = sym("B.java", "package com.b;\npublic class Bee {}\n", "Bee");
        let i = import_for(
            jv,
            "package com.a;\n\nclass A {}\n",
            &root.join("A.java"),
            &root.join("B.java"),
            Some("package com.b;\npublic class Bee {}\n"),
            &js,
            root,
        )
        .unwrap();
        assert_eq!(i.text, "\nimport com.b.Bee;\n");
        assert!(
            import_for(
                ts,
                text,
                &root.join("src/app.ts"),
                &root.join("src/util/u.ts"),
                None,
                &sym("u.ts", "function hidden() {}\n", "hidden"),
                root
            )
            .is_none()
        );
    }
}
