//! Settings: editor, terminal, layout, language, security and theme settings, with their defaults and the user's file.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct EditorSettings {
    pub tab_size: Option<usize>,
    pub insert_spaces: Option<bool>,
    pub auto_close_pairs: bool,
    pub auto_indent: bool,
    pub suggest_on_type: bool,
    pub word_suggestions: bool,
    pub hover: bool,
    pub live_problems: bool,
    pub line_numbers: bool,
    pub highlight_error_lines: bool,
    pub trim_trailing_whitespace_on_save: bool,
    pub format_on_save: bool,
    pub font_family: String,
    pub minimap: bool,
    pub word_wrap: bool,
    pub sticky_scroll: bool,
    pub bracket_pair_colorization: bool,
    pub render_whitespace: String,
    pub cursor_style: String,
    pub indent_guides: bool,
    pub git_gutter: bool,
    pub inline_blame: bool,
    pub usage_counts: bool,
    pub inlay_hints: bool,
    pub semantic_highlighting: bool,
    pub key_mode: String,
    pub line_height: f32,
    pub font_ligatures: bool,
}

impl Default for EditorSettings {
    fn default() -> Self {
        Self {
            tab_size: None,
            insert_spaces: None,
            auto_close_pairs: true,
            auto_indent: true,
            suggest_on_type: true,
            word_suggestions: true,
            hover: true,
            live_problems: true,
            line_numbers: true,
            highlight_error_lines: true,
            trim_trailing_whitespace_on_save: false,
            format_on_save: false,
            font_family: "'Cascade Mono', 'Fira Code', 'Cascadia Code', Consolas, 'DejaVu Sans Mono', monospace".into(),
            minimap: true,
            word_wrap: false,
            sticky_scroll: true,
            bracket_pair_colorization: true,
            render_whitespace: "selection".into(),
            cursor_style: "line".into(),
            indent_guides: true,
            git_gutter: true,
            inline_blame: true,
            usage_counts: true,
            inlay_hints: true,
            semantic_highlighting: true,
            key_mode: "default".into(),
            line_height: 1.5,
            font_ligatures: true,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct TerminalSettings {
    pub shell: String,
    pub args: Vec<String>,
    pub env: HashMap<String, String>,
    pub start_dir: String,
    pub shell_integration: bool,
    pub copy_on_select: bool,
    pub scrollback: u32,
    pub confirm_multiline_paste: bool,
    pub restore_sessions: bool,
    pub notify_after_seconds: u32,
    pub font_size: f32,
}

impl Default for TerminalSettings {
    fn default() -> Self {
        Self {
            shell: String::new(),
            args: Vec::new(),
            env: HashMap::new(),
            start_dir: String::new(),
            shell_integration: true,
            copy_on_select: false,
            scrollback: 10_000,
            confirm_multiline_paste: true,
            restore_sessions: true,
            notify_after_seconds: 10,
            font_size: 0.0,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct LayoutSettings {
    pub files_panel: bool,
    pub side_panel: bool,
    pub bottom_panel: bool,
    pub files_width: f32,
    pub side_width: f32,
    pub bottom_height: f32,
    pub markdown_preview: bool,
}

impl Default for LayoutSettings {
    fn default() -> Self {
        Self {
            files_panel: true,
            side_panel: true,
            bottom_panel: true,
            files_width: 250.0,
            side_width: 340.0,
            bottom_height: 240.0,
            markdown_preview: true,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LanguageSettings {
    pub tab_size: Option<usize>,
    pub insert_spaces: Option<bool>,
    pub run: Option<String>,
    pub build: Option<String>,
    pub format: Option<String>,
    pub debug: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ArchRule {
    pub from: String,
    pub deny: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Task {
    pub name: String,
    pub command: String,
    #[serde(default)]
    pub key: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct SecuritySettings {
    pub strict_sandbox: bool,
    pub allow_network: bool,
}

impl Default for SecuritySettings {
    fn default() -> Self {
        Self { strict_sandbox: false, allow_network: true }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub theme: String,
    pub font_size: f32,
    pub ui_scale: f32,
    pub editor: EditorSettings,
    pub layout: LayoutSettings,
    pub exclude: Vec<String>,
    pub languages: HashMap<String, LanguageSettings>,
    pub tasks: Vec<Task>,
    pub security: SecuritySettings,
    pub index_project: bool,
    pub allow_user_scripts: bool,
    pub cross_target: String,
    pub keymap: String,
    pub auto_tools: bool,
    pub terminal: TerminalSettings,
    pub disabled_inspections: Vec<String>,
    pub architecture_rules: Vec<ArchRule>,
    pub structural_templates: Vec<serde_json::Value>,
    pub python_interpreter: String,
    pub mouse_bindings: std::collections::BTreeMap<String, String>,
    pub context_menu: Vec<String>,
    pub toolbar: Vec<String>,
    pub lsp: LspSettings,
    pub ui_language: String,
    pub extensions: std::collections::BTreeMap<String, serde_json::Value>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct LspSettings {
    pub enabled: bool,
    pub project_local: bool,
    pub servers: HashMap<String, Vec<String>>,
    pub disabled: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: "Cascade IDE Dark".into(),
            font_size: 14.0,
            ui_scale: 1.0,
            editor: EditorSettings::default(),
            layout: LayoutSettings::default(),
            exclude: Vec::new(),
            languages: HashMap::new(),
            tasks: Vec::new(),
            security: SecuritySettings::default(),
            index_project: true,
            allow_user_scripts: false,
            cross_target: String::new(),
            keymap: "jetbrains".into(),
            auto_tools: true,
            terminal: TerminalSettings::default(),
            disabled_inspections: Vec::new(),
            architecture_rules: Vec::new(),
            structural_templates: Vec::new(),
            python_interpreter: String::new(),
            extensions: Default::default(),
            mouse_bindings: [("Mouse4", "nav.back"), ("Mouse5", "nav.forward")]
                .into_iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            context_menu: Vec::new(),
            toolbar: Vec::new(),
            lsp: LspSettings { enabled: true, ..Default::default() },
            ui_language: "auto".into(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct ThemeColors {
    pub background: String,
    pub panel: String,
    pub editor: String,
    pub text: String,
    pub weak_text: String,
    pub accent: String,
    pub selection: String,
    pub error: String,
    pub warning: String,
    pub info: String,
    pub error_line: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Theme {
    pub name: String,
    pub dark: bool,
    pub syntax: String,
    pub colors: ThemeColors,
    pub tokens: HashMap<String, String>,
}

impl Default for ThemeColors {
    fn default() -> Self {
        dark_theme().colors
    }
}

impl Default for Theme {
    fn default() -> Self {
        dark_theme()
    }
}

fn dark_theme() -> Theme {
    Theme {
        name: "Cascade IDE Dark".into(),
        dark: true,
        syntax: "vs-dark".into(),
        colors: ThemeColors {
            background: "#141414".into(),
            panel: "#1a1a1a".into(),
            editor: "#171717".into(),
            text: "#ececea".into(),
            weak_text: "#8b8b87".into(),
            accent: "#e6e6e4".into(),
            selection: "#3a3a38".into(),
            error: "#f2777a".into(),
            warning: "#e9b85c".into(),
            info: "#b9b9b5".into(),
            error_line: "#3a2224".into(),
        },
        tokens: HashMap::new(),
    }
}

fn light_theme() -> Theme {
    Theme {
        name: "Cascade IDE Light".into(),
        dark: false,
        syntax: "vs".into(),
        colors: ThemeColors {
            background: "#f7f7f5".into(),
            panel: "#efefec".into(),
            editor: "#ffffff".into(),
            text: "#1b1b1a".into(),
            weak_text: "#6f6f6a".into(),
            accent: "#1b1b1a".into(),
            selection: "#dededa".into(),
            error: "#cf222e".into(),
            warning: "#9a6700".into(),
            info: "#55554f".into(),
            error_line: "#ffe3e3".into(),
        },
        tokens: HashMap::new(),
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Binding {
    pub key: String,
    pub command: String,
}

pub const DEFAULT_BINDINGS: &[(&str, &str)] = &[
    ("Ctrl+Tab", "nav.switcher"),
    ("Ctrl+Shift+Backspace", "nav.lastEdit"),
    ("Alt+Slash", "editor.cyclicExpandWord"),
    ("Ctrl+S", "file.save"),
    ("Ctrl+Alt+S", "file.saveAll"),
    ("Ctrl+W", "file.close"),
    ("Ctrl+N", "file.new"),
    ("Ctrl+Shift+P", "view.commandPalette"),
    ("F1", "view.commandPalette"),
    ("Ctrl+P", "workspace.goToFile"),
    ("Ctrl+T", "workspace.goToSymbol"),
    ("Ctrl+B", "build.build"),
    ("F5", "build.run"),
    ("Ctrl+F5", "build.test"),
    ("Ctrl+Shift+F10", "run.context"),
    ("Alt+Shift+F10", "run.configurations"),
    ("Alt+Enter", "code.quickFix"),
    ("Shift+F5", "debug.start"),
    ("F9", "debug.toggleBreakpoint"),
    ("Ctrl+Space", "editor.triggerSuggest"),
    ("F12", "editor.goToDefinition"),
    ("Shift+F12", "editor.findUsages"),
    ("Alt+F7", "editor.findUsages"),
    ("F2", "editor.rename"),
    ("Shift+F6", "editor.rename"),
    ("Ctrl+Slash", "editor.toggleComment"),
    ("Ctrl+Shift+O", "editor.outline"),
    ("Ctrl+Comma", "settings.open"),
    ("Ctrl+Shift+E", "view.toggleFiles"),
    ("Ctrl+J", "view.toggleBottom"),
    ("Ctrl+Alt+B", "view.toggleSide"),
    ("Ctrl+=", "view.zoomIn"),
    ("Ctrl+-", "view.zoomOut"),
    ("Ctrl+Shift+V", "view.preview"),
    ("Ctrl+Shift+G", "view.git"),
    ("Ctrl+`", "view.terminal"),
    ("Ctrl+\\", "editor.splitRight"),
    ("Ctrl+1", "editor.focusGroup1"),
    ("Ctrl+2", "editor.focusGroup2"),
    ("Ctrl+3", "editor.focusGroup3"),
    ("Ctrl+G", "editor.goToLine"),
    ("Ctrl+Shift+T", "file.reopenClosed"),
    ("Ctrl+Shift+F", "search.findInFiles"),
    ("Ctrl+Shift+H", "search.replaceInFiles"),
    ("Ctrl+Shift+R", "refactor.menu"),
    ("Ctrl+.", "code.quickFix"),
    ("Alt+Insert", "code.generate"),
    ("Ctrl+Alt+V", "refactor.extractVariable"),
    ("Ctrl+Alt+M", "refactor.extractMethod"),
    ("Ctrl+Alt+N", "refactor.inlineVariable"),
    ("Alt+Delete", "refactor.safeDelete"),
    ("Alt+Shift+F10", "tools.run"),
    ("Ctrl+K Ctrl+T", "keymap.select"),
    ("Ctrl+Alt+O", "code.optimizeImports"),
    ("Ctrl+Alt+H", "hierarchy.calls"),
    ("Ctrl+Alt+Shift+H", "hierarchy.types"),
    ("Ctrl Ctrl", "terminal.runAnything"),
    ("Ctrl+Shift+`", "terminal.new"),
];

pub use cascade_ide_extension::config_dir;

pub fn strip_jsonc(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut in_str = false;
    while let Some(c) = chars.next() {
        if in_str {
            out.push(c);
            if c == '\\' {
                if let Some(n) = chars.next() {
                    out.push(n);
                }
            } else if c == '"' {
                in_str = false;
            }
            continue;
        }
        match (c, chars.peek()) {
            ('"', _) => {
                in_str = true;
                out.push(c);
            }
            ('/', Some('/')) => {
                for n in chars.by_ref() {
                    if n == '\n' {
                        out.push('\n');
                        break;
                    }
                }
            }
            ('/', Some('*')) => {
                chars.next();
                let mut prev = ' ';
                for n in chars.by_ref() {
                    if prev == '*' && n == '/' {
                        break;
                    }
                    prev = n;
                }
            }
            _ => out.push(c),
        }
    }
    let re = regex::Regex::new(r",(\s*[}\]])").expect("valid");
    re.replace_all(&out, "$1").into_owned()
}

pub fn read_jsonc(path: &Path) -> Result<Option<Value>, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&strip_jsonc(&text)).map(Some).map_err(|e| format!("{}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

fn merge(base: &mut Value, over: Value) {
    match (base, over) {
        (Value::Object(b), Value::Object(o)) => {
            for (k, v) in o {
                merge(b.entry(k).or_insert(Value::Null), v);
            }
        }
        (b, o) => *b = o,
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Config {
    pub settings: Settings,
    pub theme: Theme,
    pub themes: Vec<Theme>,
    pub bindings: Vec<Binding>,
    pub errors: Vec<String>,
    pub config_dir: PathBuf,
}

impl Config {
    pub fn load(project: Option<&Path>) -> Config {
        let dir = config_dir();
        let mut errors = Vec::new();
        let mut value = serde_json::to_value(Settings::default()).unwrap_or(Value::Null);
        let mut sources = vec![dir.join("settings.json")];
        if let Some(p) = project {
            sources.push(p.join(".cascade-ide/settings.json"));
        }
        for src in sources {
            match read_jsonc(&src) {
                Ok(Some(v)) => merge(&mut value, v),
                Ok(None) => {}
                Err(e) => errors.push(e),
            }
        }
        let settings: Settings = serde_json::from_value(value).unwrap_or_else(|e| {
            errors.push(format!("settings: {e}"));
            Settings::default()
        });

        let mut themes = vec![dark_theme(), light_theme()];
        if let Ok(entries) = std::fs::read_dir(dir.join("themes")) {
            for e in entries.flatten().filter(|e| e.path().extension().is_some_and(|x| x == "json")) {
                match read_jsonc(&e.path()).map(|v| v.map(serde_json::from_value::<Theme>)) {
                    Ok(Some(Ok(t))) => themes.push(t),
                    Ok(Some(Err(err))) => errors.push(format!("{}: {err}", e.path().display())),
                    Ok(None) => {}
                    Err(err) => errors.push(err),
                }
            }
        }
        let mut vscode = Vec::new();
        if cascade_ide_extension::vscode::enabled() {
            vscode = cascade_ide_extension::vscode::discover(project.unwrap_or(Path::new(".")));
            for ext in &vscode {
                for t in &ext.themes {
                    if let Some(v) = cascade_ide_extension::vscode::theme_json(&t.label, t.dark, &t.path)
                        && let Ok(theme) = serde_json::from_value::<Theme>(v)
                    {
                        themes.push(theme);
                    }
                }
            }
        }
        let theme = themes
            .iter()
            .find(|t| t.name.eq_ignore_ascii_case(&settings.theme))
            .or_else(|| (settings.theme.eq_ignore_ascii_case("light")).then(|| &themes[1]))
            .cloned()
            .unwrap_or_else(dark_theme);

        let mut raw: Vec<(String, String)> = crate::features::keymaps::preset(&settings.keymap)
            .unwrap_or(DEFAULT_BINDINGS)
            .iter()
            .map(|(k, c)| (k.to_string(), c.to_string()))
            .collect();
        match read_jsonc(&dir.join("keybindings.json")) {
            Ok(Some(v)) => match serde_json::from_value::<Vec<Binding>>(v) {
                Ok(user) => {
                    for b in user {
                        let removal = b.command.strip_prefix('-').map(str::to_string);
                        match removal {
                            Some(cmd) => raw.retain(|(k, c)| !(c == &cmd && k.eq_ignore_ascii_case(&b.key))),
                            None => {
                                raw.retain(|(k, _)| !k.eq_ignore_ascii_case(&b.key));
                                raw.push((b.key, b.command));
                            }
                        }
                    }
                }
                Err(e) => errors.push(format!("keybindings.json: {e}")),
            },
            Ok(None) => {}
            Err(e) => errors.push(e),
        }
        for (key, command) in cascade_ide_extension::vscode::bindings(&vscode) {
            raw.retain(|(k, _)| !k.eq_ignore_ascii_case(&key));
            raw.push((key, command));
        }
        for t in &settings.tasks {
            if let Some(k) = &t.key {
                raw.push((k.clone(), format!("task:{}", t.name)));
            }
        }
        let bindings = raw.into_iter().map(|(key, command)| Binding { key, command }).collect();
        Config { settings, theme, themes, bindings, errors, config_dir: dir }
    }

    #[cfg(test)]
    pub fn key_for(&self, command: &str) -> Option<&str> {
        self.bindings.iter().rev().find(|b| b.command == command).map(|b| b.key.as_str())
    }
}

pub const SETTINGS_TEMPLATE: &str = r##"{
  "theme": "Cascade IDE Dark",
  "font_size": 14,
  "ui_scale": 1.0,
  "keymap": "jetbrains",
  "auto_tools": true,
  "terminal": {
    "shell": "",
    "env": {},
    "shell_integration": true,
    "copy_on_select": false,
    "confirm_multiline_paste": true,
    "restore_sessions": true,
    "notify_after_seconds": 10
  },
  "editor": {
    "tab_size": null,
    "insert_spaces": null,
    "auto_close_pairs": true,
    "auto_indent": true,
    "suggest_on_type": true,
    "word_suggestions": true,
    "hover": true,
    "live_problems": true,
    "line_numbers": true,
    "highlight_error_lines": true,
    "trim_trailing_whitespace_on_save": false,
    "format_on_save": false,
    "font_family": "'Cascade Mono', 'Fira Code', Consolas, monospace",
    "minimap": true,
    "word_wrap": false,
    "sticky_scroll": true,
    "bracket_pair_colorization": true,
    "render_whitespace": "selection",
    "cursor_style": "line",
    "indent_guides": true,
    "git_gutter": true,
    "inline_blame": true,
    "usage_counts": true,
    "semantic_highlighting": true,
    "inlay_hints": true,
    "key_mode": "default",
    "line_height": 1.5,
    "font_ligatures": true
  },
  "layout": {
    "files_panel": true,
    "side_panel": true,
    "bottom_panel": true,
    "files_width": 250,
    "side_width": 340,
    "bottom_height": 240,
    "markdown_preview": true
  },
  "exclude": [],
  "languages": {
    "python": { "tab_size": 4, "format": "black -q {file}" },
    "javascript": { "tab_size": 2 }
  },
  "tasks": [
    { "name": "Hello", "command": "echo hello from a Cascade IDE task", "key": "Ctrl+Alt+H" }
  ],
  "security": { "strict_sandbox": false, "allow_network": true },
  "index_project": true,
  "allow_user_scripts": false,
  "mouse_bindings": { "Mouse4": "nav.back", "Mouse5": "nav.forward" },
  "context_menu": [],
  "toolbar": [],
  "lsp": { "enabled": true, "project_local": false, "servers": {}, "disabled": [] },
  "ui_language": "auto"
}
"##;

pub fn ensure_file(path: &Path, content: &str) -> std::io::Result<()> {
    if !path.exists() {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, content)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jsonc_and_merge() {
        let v: Value =
            serde_json::from_str(&strip_jsonc("{\n // c\n \"a\": \"x//y\", /* b */ \"b\": [1,2,],\n}")).unwrap();
        assert_eq!(v["a"], "x//y");
        let mut base = serde_json::json!({"editor": {"hover": true, "auto_indent": true}});
        merge(&mut base, serde_json::json!({"editor": {"hover": false}}));
        assert_eq!(base["editor"]["hover"], false);
        assert_eq!(base["editor"]["auto_indent"], true);
    }

    #[test]
    fn template_parses() {
        let s: Settings = serde_json::from_str(&strip_jsonc(SETTINGS_TEMPLATE)).unwrap();
        assert_eq!(s.languages["python"].tab_size, Some(4));
    }

    #[test]
    fn user_config_is_applied() {
        let dir = std::env::temp_dir().join(format!("cascade-ide-cfg-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("themes")).unwrap();
        std::fs::write(dir.join("settings.json"), "{ \"theme\": \"Mine\", \"font_size\": 18 }").unwrap();
        std::fs::write(
            dir.join("themes/mine.json"),
            "{ \"name\": \"Mine\", \"dark\": true, \"colors\": { \"accent\": \"#ff0000\" } }",
        )
        .unwrap();
        std::fs::write(dir.join("keybindings.json"), "[ { \"key\": \"Ctrl+S\", \"command\": \"build.run\" } ]")
            .unwrap();
        unsafe { std::env::set_var("CASCADE_IDE_CONFIG_DIR", &dir) };
        let c = Config::load(None);
        unsafe { std::env::remove_var("CASCADE_IDE_CONFIG_DIR") };
        assert!(c.errors.is_empty(), "{:?}", c.errors);
        assert_eq!(c.settings.font_size, 18.0);
        assert_eq!(c.theme.name, "Mine");
        assert_eq!(c.theme.colors.accent, "#ff0000");
        assert_eq!(c.key_for("build.run"), Some("Ctrl+S"));
        assert!(c.key_for("file.save").is_none());
        std::fs::remove_dir_all(&dir).ok();
    }
}
