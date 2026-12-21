//! This file loads VS Code extensions so that Cascade IDE can use their contributions. It reads each extension's `package.json` (allowing comments and trailing commas), works out its identifier, and collects what it contributes: commands, keybindings, languages, snippets, themes and grammars. It can also unpack a `.vsix` package into the extensions folder. The module has an on/off switch.
//!
//!
//! - `Command`, `Keybinding`, `Language`, `Snippets`, `Theme`, `Grammar`: the contributed items, one struct each.
//! - `VsCodeExtension`: one loaded extension with its identifier, folder and contributions.
//! - `strip_jsonc` and `parse_jsonc`: remove comments and trailing commas, then parse the JSON.
//! - `read(dir)`: loads one extension folder.
//! - `discover_in`, `discover`, `discover_user`: find extensions in the project and user folders. `merge` removes duplicates across folders.
//! - `install_vsix(vsix, base)`: unpacks a `.vsix` archive into the extensions folder.
//! - `snippets` and `theme_colors`: read snippet and theme files.
//! - `set_enabled` and `enabled`: a process-wide switch that turns the VS Code layer on or off.

use serde_json::Value;
use std::path::{Component, Path, PathBuf};

#[derive(Clone, Debug)]
pub struct Command {
    pub id: String,
    pub title: String,
}

#[derive(Clone, Debug)]
pub struct Keybinding {
    pub key: String,
    pub command: String,
    pub when: String,
}

#[derive(Clone, Debug)]
pub struct Language {
    pub id: String,
    pub extensions: Vec<String>,
    pub filenames: Vec<String>,
    pub configuration: Option<PathBuf>,
}

#[derive(Clone, Debug)]
pub struct Snippets {
    pub language: String,
    pub path: PathBuf,
}

#[derive(Clone, Debug)]
pub struct Theme {
    pub label: String,
    pub dark: bool,
    pub path: PathBuf,
}

#[derive(Clone, Debug)]
pub struct Grammar {
    pub language: String,
    pub scope: String,
    pub path: PathBuf,
}

#[derive(Clone, Debug)]
pub struct VsCodeExtension {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub dir: PathBuf,
    pub main: Option<String>,
    pub commands: Vec<Command>,
    pub keybindings: Vec<Keybinding>,
    pub languages: Vec<Language>,
    pub snippets: Vec<Snippets>,
    pub themes: Vec<Theme>,
    pub grammars: Vec<Grammar>,
    pub needs_host: Vec<String>,
}

pub fn strip_jsonc(text: &str) -> String {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    let mut in_string = false;
    while i < chars.len() {
        let c = chars[i];
        if in_string {
            out.push(c);
            if c == '\\' && i + 1 < chars.len() {
                out.push(chars[i + 1]);
                i += 1;
            } else if c == '"' {
                in_string = false;
            }
            i += 1;
            continue;
        }
        match c {
            '"' => {
                in_string = true;
                out.push(c);
            }
            '/' if chars.get(i + 1) == Some(&'/') => {
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
                continue;
            }
            '/' if chars.get(i + 1) == Some(&'*') => {
                i += 2;
                while i + 1 < chars.len() && !(chars[i] == '*' && chars[i + 1] == '/') {
                    i += 1;
                }
                i += 2;
                continue;
            }
            ',' => {
                let mut j = i + 1;
                loop {
                    while j < chars.len() && chars[j].is_whitespace() {
                        j += 1;
                    }
                    if chars.get(j) == Some(&'/') && chars.get(j + 1) == Some(&'/') {
                        while j < chars.len() && chars[j] != '\n' {
                            j += 1;
                        }
                    } else if chars.get(j) == Some(&'/') && chars.get(j + 1) == Some(&'*') {
                        j += 2;
                        while j + 1 < chars.len() && !(chars[j] == '*' && chars[j + 1] == '/') {
                            j += 1;
                        }
                        j += 2;
                    } else {
                        break;
                    }
                }
                if !matches!(chars.get(j), Some('}') | Some(']')) {
                    out.push(c);
                }
            }
            _ => out.push(c),
        }
        i += 1;
    }
    out
}

pub fn parse_jsonc(text: &str) -> Result<Value, String> {
    serde_json::from_str(&strip_jsonc(text)).map_err(|e| e.to_string())
}

fn text(v: &Value, key: &str) -> String {
    v.get(key).and_then(Value::as_str).unwrap_or_default().to_string()
}

fn strings(v: &Value, key: &str) -> Vec<String> {
    v.get(key)
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|s| s.as_str().map(String::from)).collect())
        .unwrap_or_default()
}

fn inside(dir: &Path, rel: &str) -> Option<PathBuf> {
    let rel = Path::new(rel);
    if rel.is_absolute() || rel.components().any(|c| matches!(c, Component::ParentDir | Component::Prefix(_))) {
        return None;
    }
    Some(dir.join(rel))
}

fn list<'a>(contributes: &'a Value, key: &str) -> &'a [Value] {
    contributes.get(key).and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default()
}

pub fn read(dir: &Path) -> Result<VsCodeExtension, String> {
    let body = std::fs::read_to_string(dir.join("package.json")).map_err(|e| format!("package.json: {e}"))?;
    let pkg = parse_jsonc(&body).map_err(|e| format!("package.json: {e}"))?;
    let name = text(&pkg, "name");
    if name.is_empty() {
        return Err("package.json has no name".into());
    }
    let publisher = text(&pkg, "publisher");
    let id = if publisher.is_empty() { name.clone() } else { format!("{publisher}.{name}") };
    let empty = Value::Null;
    let contributes = pkg.get("contributes").unwrap_or(&empty);
    let mut ext = VsCodeExtension {
        id,
        name: pkg
            .get("displayName")
            .and_then(Value::as_str)
            .filter(|s| !s.starts_with('%'))
            .unwrap_or(&name)
            .to_string(),
        version: text(&pkg, "version"),
        description: text(&pkg, "description"),
        dir: dir.to_path_buf(),
        main: pkg.get("main").or_else(|| pkg.get("browser")).and_then(Value::as_str).map(String::from),
        commands: Vec::new(),
        keybindings: Vec::new(),
        languages: Vec::new(),
        snippets: Vec::new(),
        themes: Vec::new(),
        grammars: Vec::new(),
        needs_host: Vec::new(),
    };
    for c in list(contributes, "commands") {
        let (id, title) = (text(c, "command"), text(c, "title"));
        if !id.is_empty() {
            ext.commands.push(Command { id, title });
        }
    }
    for k in list(contributes, "keybindings") {
        let key = if cfg!(target_os = "macos") && k.get("mac").is_some() {
            text(k, "mac")
        } else if cfg!(windows) && k.get("win").is_some() {
            text(k, "win")
        } else if cfg!(target_os = "linux") && k.get("linux").is_some() {
            text(k, "linux")
        } else {
            text(k, "key")
        };
        let command = text(k, "command");
        if !key.is_empty() && !command.is_empty() {
            ext.keybindings.push(Keybinding { key, command, when: text(k, "when") });
        }
    }
    for l in list(contributes, "languages") {
        let id = text(l, "id");
        if id.is_empty() {
            continue;
        }
        ext.languages.push(Language {
            id,
            extensions: strings(l, "extensions"),
            filenames: strings(l, "filenames"),
            configuration: l.get("configuration").and_then(Value::as_str).and_then(|p| inside(dir, p)),
        });
    }
    for s in list(contributes, "snippets") {
        if let Some(path) = s.get("path").and_then(Value::as_str).and_then(|p| inside(dir, p)) {
            ext.snippets.push(Snippets { language: text(s, "language"), path });
        }
    }
    for t in list(contributes, "themes") {
        if let Some(path) = t.get("path").and_then(Value::as_str).and_then(|p| inside(dir, p)) {
            let label = if text(t, "label").is_empty() { text(t, "id") } else { text(t, "label") };
            let ui = text(t, "uiTheme");
            ext.themes.push(Theme { label, dark: ui != "vs" && ui != "hc-light", path });
        }
    }
    for g in list(contributes, "grammars") {
        if let Some(path) = g.get("path").and_then(Value::as_str).and_then(|p| inside(dir, p)) {
            ext.grammars.push(Grammar { language: text(g, "language"), scope: text(g, "scopeName"), path });
        }
    }
    if ext.main.is_some() {
        ext.needs_host.push("main".into());
    }
    for key in ["debuggers", "views", "viewsContainers", "customEditors", "webviews", "taskDefinitions", "menus"] {
        if contributes.get(key).is_some() {
            ext.needs_host.push(key.into());
        }
    }
    Ok(ext)
}

pub fn discover_in(base: &Path) -> Vec<VsCodeExtension> {
    let Ok(entries) = std::fs::read_dir(base) else {
        return Vec::new();
    };
    let mut out: Vec<VsCodeExtension> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.join("package.json").is_file())
        .filter_map(|p| read(&p).ok())
        .collect();
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

fn user_bases() -> Vec<PathBuf> {
    let mut bases = vec![crate::config_dir().join("vscode-extensions")];
    if let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) {
        bases.push(PathBuf::from(home).join(".vscode/extensions"));
    }
    bases
}

fn merge(bases: Vec<PathBuf>) -> Vec<VsCodeExtension> {
    let mut out: Vec<VsCodeExtension> = Vec::new();
    for base in bases {
        for ext in discover_in(&base) {
            if !out.iter().any(|e| e.id == ext.id) {
                out.push(ext);
            }
        }
    }
    out
}

pub fn discover(root: &Path) -> Vec<VsCodeExtension> {
    let mut bases = vec![root.join(".cascade-ide/vscode-extensions")];
    bases.extend(user_bases());
    merge(bases)
}

pub fn discover_user() -> Vec<VsCodeExtension> {
    merge(user_bases())
}

pub fn install_vsix(vsix: &Path, base: &Path) -> Result<PathBuf, String> {
    let mut archive = extras_zip::zip::Archive::open(vsix).map_err(|e| e.to_string())?;
    let manifest = archive.read_named("extension/package.json", 4 << 20).map_err(|e| e.to_string())?;
    let pkg = parse_jsonc(&String::from_utf8_lossy(&manifest))?;
    let (name, publisher, version) = (text(&pkg, "name"), text(&pkg, "publisher"), text(&pkg, "version"));
    if name.is_empty() {
        return Err("the package has no name".into());
    }
    let folder = [publisher, name, version].iter().filter(|s| !s.is_empty()).cloned().collect::<Vec<_>>().join("-");
    if folder.contains(['/', '\\', ':']) || folder.starts_with('.') {
        return Err("the package name is not a safe folder name".into());
    }
    let target = base.join(&folder);
    if target.exists() {
        std::fs::remove_dir_all(&target).map_err(|e| e.to_string())?;
    }
    let entries = archive.entries.clone();
    for entry in entries {
        let Some(rel) = entry.name.strip_prefix("extension/") else {
            continue;
        };
        if rel.is_empty() || rel.ends_with('/') {
            continue;
        }
        let Some(dest) = inside(&target, rel) else {
            return Err(format!("{} points outside the extension folder", entry.name));
        };
        let bytes = archive.read(&entry, 256 << 20).map_err(|e| e.to_string())?;
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        std::fs::write(&dest, bytes).map_err(|e| e.to_string())?;
    }
    Ok(target)
}

pub fn snippets(path: &Path) -> Vec<(String, Vec<String>, String)> {
    let Ok(body) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(Value::Object(map)) = parse_jsonc(&body) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (name, v) in map {
        let prefixes = match v.get("prefix") {
            Some(Value::String(s)) => vec![s.clone()],
            Some(Value::Array(a)) => a.iter().filter_map(|s| s.as_str().map(String::from)).collect(),
            _ => continue,
        };
        let body = match v.get("body") {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Array(a)) => a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join("\n"),
            _ => continue,
        };
        out.push((name, prefixes, body));
    }
    out
}

pub fn theme_colors(path: &Path) -> Vec<(String, String)> {
    let Ok(body) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(v) = parse_jsonc(&body) else {
        return Vec::new();
    };
    v.get("colors")
        .and_then(Value::as_object)
        .map(|m| m.iter().filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string()))).collect())
        .unwrap_or_default()
}

static ENABLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn set_enabled(on: bool) {
    ENABLED.store(on, std::sync::atomic::Ordering::Relaxed);
}

pub fn enabled() -> bool {
    ENABLED.load(std::sync::atomic::Ordering::Relaxed)
}

pub fn ide_key(key: &str) -> String {
    key.split_whitespace()
        .map(|chord| {
            chord
                .split('+')
                .map(|p| match p.to_ascii_lowercase().as_str() {
                    "ctrl" | "cmd" | "meta" | "win" | "super" => "Ctrl".to_string(),
                    "alt" | "option" => "Alt".to_string(),
                    "shift" => "Shift".to_string(),
                    other => {
                        let mut c = other.chars();
                        c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
                    }
                })
                .collect::<Vec<_>>()
                .join("+")
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn ide_command(command: &str) -> Option<&'static str> {
    Some(match command {
        "workbench.action.files.save" => "file.save",
        "workbench.action.files.saveAll" => "file.saveAll",
        "workbench.action.closeActiveEditor" => "file.close",
        "workbench.action.closeAllEditors" => "file.closeAll",
        "workbench.action.files.newUntitledFile" => "file.new",
        "workbench.action.reopenClosedEditor" => "file.reopenClosed",
        "workbench.action.showCommands" => "view.commandPalette",
        "workbench.action.quickOpen" => "workspace.goToFile",
        "workbench.action.gotoSymbol" => "editor.outline",
        "workbench.action.showAllSymbols" => "workspace.goToSymbol",
        "workbench.action.gotoLine" => "editor.goToLine",
        "workbench.action.toggleSidebarVisibility" => "view.toggleSide",
        "workbench.action.togglePanel" => "view.toggleBottom",
        "workbench.action.terminal.toggleTerminal" => "view.terminal",
        "workbench.action.terminal.new" => "terminal.new",
        "workbench.view.explorer" => "view.explorer",
        "workbench.view.scm" => "view.git",
        "workbench.view.extensions" => "view.extensions",
        "workbench.actions.view.problems" => "view.problems",
        "workbench.action.splitEditor" => "editor.splitRight",
        "workbench.action.navigateBack" => "nav.back",
        "workbench.action.navigateForward" => "nav.forward",
        "workbench.action.navigateToLastEditLocation" => "nav.lastEdit",
        "editor.action.formatDocument" => "editor.format",
        "editor.action.commentLine" => "editor.toggleComment",
        "editor.action.triggerSuggest" => "editor.triggerSuggest",
        "editor.action.revealDefinition" => "editor.goToDefinition",
        "editor.action.joinLines" => "editor.joinLines",
        "editor.action.triggerParameterHints" => "editor.parameterInfo",
        "editor.action.peekDefinition" => "editor.quickDefinition",
        "workbench.action.debug.start" => "debug.start",
        "workbench.action.debug.stop" => "debug.stop",
        "workbench.action.debug.stepOver" => "debug.stepOver",
        "workbench.action.debug.stepInto" => "debug.stepInto",
        "workbench.action.debug.stepOut" => "debug.stepOut",
        "editor.debug.action.toggleBreakpoint" => "debug.toggleBreakpoint",
        "workbench.action.zoomIn" => "view.zoomIn",
        "workbench.action.zoomOut" => "view.zoomOut",
        _ => return None,
    })
}

pub fn bindings(extensions: &[VsCodeExtension]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for ext in extensions {
        for k in &ext.keybindings {
            if k.command.starts_with('-') || !k.when.is_empty() {
                continue;
            }
            let command = ide_command(&k.command).map(String::from).unwrap_or_else(|| k.command.clone());
            out.push((ide_key(&k.key), command));
        }
    }
    out
}

fn color(map: &std::collections::HashMap<String, String>, keys: &[&str]) -> Option<Value> {
    keys.iter().find_map(|k| map.get(*k)).map(|v| Value::String(v.clone()))
}

fn token_scope(scope: &str) -> Option<&'static str> {
    let s = scope.trim();
    let has = |p: &str| s == p || s.starts_with(&format!("{p}."));
    Some(if has("comment") {
        "comment"
    } else if has("string") {
        "string"
    } else if has("constant.numeric") {
        "number"
    } else if has("keyword.operator") {
        "operator"
    } else if has("keyword") || has("storage") {
        "keyword"
    } else if has("entity.name.function") || has("support.function") {
        "function"
    } else if has("entity.name.type") || has("entity.name.class") || has("support.type") || has("support.class") {
        "type"
    } else if has("entity.name.tag") {
        "tag"
    } else if has("entity.other.attribute-name") {
        "attribute"
    } else if has("variable.other.property") || has("support.type.property-name") {
        "property"
    } else {
        return None;
    })
}

pub fn theme_json(label: &str, dark: bool, path: &Path) -> Option<Value> {
    let body = std::fs::read_to_string(path).ok()?;
    let doc = parse_jsonc(&body).ok()?;
    let map: std::collections::HashMap<String, String> = doc
        .get("colors")
        .and_then(Value::as_object)
        .map(|m| m.iter().filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string()))).collect())
        .unwrap_or_default();
    let mut colors = serde_json::Map::new();
    let pairs: [(&str, &[&str]); 11] = [
        ("background", &["activityBar.background", "editorGroupHeader.tabsBackground", "editor.background"]),
        ("panel", &["sideBar.background", "panel.background", "editorWidget.background"]),
        ("editor", &["editor.background"]),
        ("text", &["editor.foreground", "foreground"]),
        ("weak_text", &["descriptionForeground", "editorLineNumber.foreground", "sideBar.foreground"]),
        ("accent", &["focusBorder", "button.background", "textLink.foreground", "activityBarBadge.background"]),
        ("selection", &["editor.selectionBackground", "list.activeSelectionBackground"]),
        ("error", &["editorError.foreground", "errorForeground"]),
        ("warning", &["editorWarning.foreground"]),
        ("info", &["editorInfo.foreground"]),
        ("error_line", &["editorError.background", "inputValidation.errorBackground"]),
    ];
    for (name, keys) in pairs {
        if let Some(v) = color(&map, keys) {
            colors.insert(name.into(), v);
        }
    }
    let mut tokens = serde_json::Map::new();
    for rule in doc.get("tokenColors").and_then(Value::as_array).into_iter().flatten() {
        let Some(fg) = rule.pointer("/settings/foreground").and_then(Value::as_str) else {
            continue;
        };
        let scopes: Vec<String> = match rule.get("scope") {
            Some(Value::String(s)) => s.split(',').map(String::from).collect(),
            Some(Value::Array(a)) => a.iter().filter_map(|s| s.as_str().map(String::from)).collect(),
            _ => continue,
        };
        for scope in scopes {
            if let Some(token) = token_scope(&scope) {
                tokens.entry(token).or_insert_with(|| Value::String(fg.to_string()));
            }
        }
    }
    Some(serde_json::json!({
        "name": label,
        "dark": dark,
        "syntax": if dark { "vs-dark" } else { "vs" },
        "colors": colors,
        "tokens": tokens,
    }))
}
