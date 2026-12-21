//! HTTP endpoints declared in Python, JavaScript, Go and PHP projects, found by their route definitions.

use regex::Regex;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

fn re(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pattern).expect("valid regex"))
}

fn line_of(text: &str, at: usize) -> usize {
    text[..at].matches('\n').count() + 1
}

fn join(a: &str, b: &str) -> String {
    let p = format!("/{}/{}", a.trim_matches('/'), b.trim_matches('/'));
    let mut out = String::new();
    for c in p.chars() {
        if !(c == '/' && out.ends_with('/')) {
            out.push(c);
        }
    }
    if out.len() > 1 { out.trim_end_matches('/').to_string() } else { out }
}

fn files(root: &Path) -> Vec<PathBuf> {
    crate::walkdir::WalkDir::new(root)
        .max_depth(14)
        .into_iter()
        .filter_entry(|e| {
            !matches!(
                e.file_name().to_str().unwrap_or(""),
                "node_modules"
                    | ".git"
                    | "target"
                    | "build"
                    | "dist"
                    | "out"
                    | ".next"
                    | "venv"
                    | ".venv"
                    | "__pycache__"
                    | "vendor"
                    | ".gradle"
                    | ".idea"
            )
        })
        .flatten()
        .filter(|e| {
            e.file_type().is_file()
                && e.path()
                    .extension()
                    .and_then(|x| x.to_str())
                    .is_some_and(|x| matches!(x, "py" | "js" | "mjs" | "cjs" | "ts" | "tsx" | "jsx" | "go" | "php"))
        })
        .take(20000)
        .map(|e| e.into_path())
        .collect()
}

fn next_def(after: &str, pattern: &Regex) -> String {
    pattern.captures(after).and_then(|c| c.get(1)).map(|m| m.as_str().to_string()).unwrap_or_default()
}

fn python(rel: &str, text: &str, out: &mut Vec<Value>) {
    static DEC: OnceLock<Regex> = OnceLock::new();
    static PREFIX: OnceLock<Regex> = OnceLock::new();
    static DEF: OnceLock<Regex> = OnceLock::new();
    static METHODS: OnceLock<Regex> = OnceLock::new();
    static DJANGO: OnceLock<Regex> = OnceLock::new();
    let mut prefixes: HashMap<String, String> = HashMap::new();
    for c in re(&PREFIX, r#"(?m)^\s*(\w+)\s*=\s*(?:APIRouter|Blueprint)\(([^)]*)\)"#).captures_iter(text) {
        static P: OnceLock<Regex> = OnceLock::new();
        if let Some(p) = re(&P, r#"(?:url_)?prefix\s*=\s*["']([^"']*)["']"#).captures(&c[2]) {
            prefixes.insert(c[1].to_string(), p[1].to_string());
        }
    }
    let flask = text.contains("flask") || text.contains("Flask") || text.contains("Blueprint");
    for c in re(&DEC, r#"(?m)^[ \t]*@(\w+)\.(get|post|put|delete|patch|options|head|route|api_route|websocket)\(\s*["']([^"']*)["']([^\n]*)"#).captures_iter(text) {
        let start = c.get(0).map_or(0, |m| m.start());
        let verb = &c[2];
        let methods: Vec<String> = match verb {
            "route" | "api_route" => re(&METHODS, r#"["'](GET|POST|PUT|DELETE|PATCH|OPTIONS|HEAD)["']"#).captures_iter(&c[4]).map(|m| m[1].to_string()).collect(),
            "websocket" => vec!["WS".into()],
            v => vec![v.to_uppercase()],
        };
        let methods = if methods.is_empty() { vec![if verb == "route" { "GET".to_string() } else { "ANY".to_string() }] } else { methods };
        let handler = next_def(&text[c.get(0).map_or(0, |m| m.end())..], re(&DEF, r"(?:async\s+)?def\s+(\w+)"));
        let path = join(prefixes.get(&c[1]).map_or("", |s| s.as_str()), &c[3]);
        let framework = if flask && verb == "route" || text.contains("Blueprint") { "Flask" } else { "FastAPI" };
        for m in methods {
            out.push(json!({ "method": m, "path": path, "handler": handler, "framework": framework, "file": rel, "line": line_of(text, start) }));
        }
    }
    if rel.ends_with("urls.py") {
        for c in re(&DJANGO, r#"\b(?:re_)?path\(\s*r?["']([^"']*)["']\s*,\s*([\w.]+)"#).captures_iter(text) {
            let start = c.get(0).map_or(0, |m| m.start());
            out.push(json!({ "method": "ANY", "path": join("", &c[1]), "handler": &c[2], "framework": "Django", "file": rel, "line": line_of(text, start) }));
        }
    }
}

fn javascript(root: &Path, file: &Path, rel: &str, text: &str, out: &mut Vec<Value>) {
    static EXPRESS: OnceLock<Regex> = OnceLock::new();
    static NEST_CTRL: OnceLock<Regex> = OnceLock::new();
    static NEST: OnceLock<Regex> = OnceLock::new();
    static NEST_DEF: OnceLock<Regex> = OnceLock::new();
    static NEXT: OnceLock<Regex> = OnceLock::new();
    if text.contains("express")
        || text.contains("Router(")
        || text.contains("fastify")
        || text.contains("Hono")
        || text.contains("koa")
    {
        for c in re(&EXPRESS, r#"\b(app|router|server|api|routes|\w+Router)\.(get|post|put|delete|patch|all|options|head)\(\s*['"`]([^'"`]+)['"`]\s*,\s*([\w.]*)"#).captures_iter(text) {
            let start = c.get(0).map_or(0, |m| m.start());
            out.push(json!({ "method": if &c[2] == "all" { "ANY".to_string() } else { c[2].to_uppercase() }, "path": join("", &c[3]), "handler": &c[4], "framework": "Express", "file": rel, "line": line_of(text, start) }));
        }
    }
    if text.contains("@Controller") {
        let prefix = re(&NEST_CTRL, r#"@Controller\(\s*(?:['"`]([^'"`]*)['"`])?"#)
            .captures(text)
            .and_then(|c| c.get(1))
            .map_or(String::new(), |m| m.as_str().to_string());
        for c in re(&NEST, r#"@(Get|Post|Put|Delete|Patch|All|Options|Head)\(\s*(?:['"`]([^'"`]*)['"`])?\s*\)"#)
            .captures_iter(text)
        {
            let start = c.get(0).map_or(0, |m| m.start());
            let handler = next_def(&text[c.get(0).map_or(0, |m| m.end())..], re(&NEST_DEF, r"(?:async\s+)?(\w+)\s*\("));
            out.push(json!({ "method": if &c[1] == "All" { "ANY".to_string() } else { c[1].to_uppercase() }, "path": join(&prefix, c.get(2).map_or("", |m| m.as_str())), "handler": handler, "framework": "NestJS", "file": rel, "line": line_of(text, start) }));
        }
    }
    let rel_path = file.strip_prefix(root).unwrap_or(file).to_string_lossy().replace('\\', "/");
    let stem = file.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    if stem == "route"
        && let Some(i) = rel_path.find("app/")
    {
        let dir = Path::new(&rel_path[i + 3..]).parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        let path: Vec<String> = dir
            .split('/')
            .filter(|s| !(s.is_empty() || s.starts_with('(') && s.ends_with(')')))
            .map(|s| {
                if s.starts_with('[') {
                    format!(":{}", s.trim_matches(|c| c == '[' || c == ']' || c == '.'))
                } else {
                    s.to_string()
                }
            })
            .collect();
        for c in
            re(&NEXT, r"(?m)^export\s+(?:async\s+)?(?:function|const)\s+(GET|POST|PUT|DELETE|PATCH|HEAD|OPTIONS)\b")
                .captures_iter(text)
        {
            let start = c.get(0).map_or(0, |m| m.start());
            out.push(json!({ "method": &c[1], "path": join("", &path.join("/")), "handler": &c[1], "framework": "Next.js", "file": rel, "line": line_of(text, start) }));
        }
    }
    if let Some(i) = rel_path.find("pages/api/") {
        let route = rel_path[i + 6..].rsplit_once('.').map_or(rel_path[i + 6..].to_string(), |(a, _)| a.to_string());
        let route = route.trim_end_matches("/index").replace('[', ":").replace(']', "");
        out.push(json!({ "method": "ANY", "path": join("", &route), "handler": "default", "framework": "Next.js", "file": rel, "line": 1 }));
    }
}

fn go(rel: &str, text: &str, out: &mut Vec<Value>) {
    static STD: OnceLock<Regex> = OnceLock::new();
    static ROUTER: OnceLock<Regex> = OnceLock::new();
    for c in re(&STD, r#"\.(?:HandleFunc|Handle)\(\s*"(?:(GET|POST|PUT|DELETE|PATCH)\s+)?([^"]+)"\s*,\s*([\w.]+)"#)
        .captures_iter(text)
    {
        let start = c.get(0).map_or(0, |m| m.start());
        out.push(json!({ "method": c.get(1).map_or("ANY", |m| m.as_str()), "path": &c[2], "handler": &c[3], "framework": "net/http", "file": rel, "line": line_of(text, start) }));
    }
    for c in
        re(&ROUTER, r#"\b\w+\.(GET|POST|PUT|DELETE|PATCH|Get|Post|Put|Delete|Patch|Any)\(\s*"([^"]+)"\s*,\s*([\w.]+)"#)
            .captures_iter(text)
    {
        let start = c.get(0).map_or(0, |m| m.start());
        let framework = if text.contains("gin-gonic") {
            "Gin"
        } else if text.contains("labstack/echo") {
            "Echo"
        } else if text.contains("go-chi") {
            "chi"
        } else if text.contains("gofiber") {
            "Fiber"
        } else {
            "Go"
        };
        out.push(json!({ "method": if &c[1] == "Any" { "ANY".to_string() } else { c[1].to_uppercase() }, "path": &c[2], "handler": &c[3], "framework": framework, "file": rel, "line": line_of(text, start) }));
    }
}

fn php(rel: &str, text: &str, out: &mut Vec<Value>) {
    static LARAVEL: OnceLock<Regex> = OnceLock::new();
    for c in re(&LARAVEL, r#"Route::(get|post|put|delete|patch|any|match)\(\s*['"]([^'"]*)['"]\s*,\s*([^;\n]*)"#)
        .captures_iter(text)
    {
        let start = c.get(0).map_or(0, |m| m.start());
        out.push(json!({ "method": if &c[1] == "any" || &c[1] == "match" { "ANY".to_string() } else { c[1].to_uppercase() }, "path": join("", &c[2]), "handler": c[3].trim().trim_end_matches(')').trim(), "framework": "Laravel", "file": rel, "line": line_of(text, start) }));
    }
}

pub fn scan(root: &Path) -> Vec<Value> {
    let mut out = Vec::new();
    for f in files(root) {
        let Ok(text) = std::fs::read_to_string(&f) else { continue };
        if text.len() > 2_000_000 {
            continue;
        }
        let rel = f.to_string_lossy().into_owned();
        match f.extension().and_then(|x| x.to_str()).unwrap_or("") {
            "py" => python(&rel, &text, &mut out),
            "go" => go(&rel, &text, &mut out),
            "php" => php(&rel, &text, &mut out),
            _ => javascript(root, &f, &rel, &text, &mut out),
        }
    }
    for mut e in super::jvm::spring_and_mains(root).0 {
        e["framework"] = json!("Spring");
        out.push(e);
    }
    out.sort_by(|a, b| {
        a["path"].as_str().cmp(&b["path"].as_str()).then(a["method"].as_str().cmp(&b["method"].as_str()))
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_endpoints_across_frameworks() {
        let dir = std::env::temp_dir().join(format!("cascade-ide-ep-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("app/api/users/[id]")).unwrap();
        std::fs::create_dir_all(dir.join("shop")).unwrap();
        std::fs::write(dir.join("main.py"), "from fastapi import APIRouter\nrouter = APIRouter(prefix=\"/api\")\n\n@router.get(\"/items/{id}\")\nasync def read_item(id: int):\n    return id\n").unwrap();
        std::fs::write(dir.join("web.py"), "from flask import Flask\napp = Flask(__name__)\n\n@app.route(\"/login\", methods=[\"GET\", \"POST\"])\ndef login():\n    pass\n").unwrap();
        std::fs::write(dir.join("shop/urls.py"), "urlpatterns = [path(\"orders/<int:pk>/\", views.order_detail)]\n")
            .unwrap();
        std::fs::write(
            dir.join("server.js"),
            "const express = require('express');\nconst app = express();\napp.post('/api/cart', addToCart);\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("app/api/users/[id]/route.ts"),
            "export async function GET(req) {}\nexport async function DELETE(req) {}\n",
        )
        .unwrap();
        std::fs::write(dir.join("users.controller.ts"), "@Controller('users')\nexport class UsersController {\n  @Get(':id')\n  findOne(@Param('id') id: string) {}\n}\n").unwrap();
        std::fs::write(dir.join("main.go"), "package main\nimport \"github.com/gin-gonic/gin\"\nfunc main() {\n  r := gin.Default()\n  r.GET(\"/ping\", ping)\n  http.HandleFunc(\"POST /hooks\", hook)\n}\n").unwrap();
        std::fs::write(dir.join("routes.php"), "<?php\nRoute::get('/posts', [PostController::class, 'index']);\n")
            .unwrap();
        let eps = scan(&dir);
        let has =
            |m: &str, p: &str, f: &str| eps.iter().any(|e| e["method"] == m && e["path"] == p && e["framework"] == f);
        assert!(has("GET", "/api/items/{id}", "FastAPI"), "{eps:?}");
        assert!(has("POST", "/login", "Flask") && has("GET", "/login", "Flask"), "{eps:?}");
        assert!(has("ANY", "/orders/<int:pk>", "Django"), "{eps:?}");
        assert!(has("POST", "/api/cart", "Express"), "{eps:?}");
        assert!(has("GET", "/api/users/:id", "Next.js") && has("DELETE", "/api/users/:id", "Next.js"), "{eps:?}");
        assert!(has("GET", "/users/:id", "NestJS"), "{eps:?}");
        assert!(has("GET", "/ping", "Gin") && has("POST", "/hooks", "net/http"), "{eps:?}");
        assert!(has("GET", "/posts", "Laravel"), "{eps:?}");
        let read = eps.iter().find(|e| e["framework"] == "FastAPI").unwrap();
        assert_eq!(read["handler"], "read_item");
        assert_eq!(read["line"], 4);
        std::fs::remove_dir_all(&dir).ok();
    }
}
