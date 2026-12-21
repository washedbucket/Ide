//! This file reads two things from a JetBrains IDE configuration: the keymap, so that shortcuts can be shown or reused, and the live templates (snippets). It works on the XML files directly with small helper functions and does not need an XML library. It is part of the extension layer, which imports other editors' settings into Cascade IDE.
//!
//!
//! - `Shortcut`: one keymap entry, the action and its keystrokes.
//! - `Template`: one live template, its abbreviation, text and description.
//! - `unescape`, `attribute` and `tags`: XML helpers that decode entities, read an attribute value and walk the elements with a given tag name.
//! - `keymap(path)`: reads a keymap file and returns its shortcuts.
//! - `live_templates(path)`: reads a template file and returns its templates.
//! - `keystroke_to_key(stroke)`: converts a JetBrains keystroke string into the key notation used by the editor.

use std::path::Path;

#[derive(Clone, Debug)]
pub struct Shortcut {
    pub action: String,
    pub keystrokes: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct Template {
    pub abbreviation: String,
    pub body: String,
    pub description: String,
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let Some(end) = rest.find(';') else { break };
        let entity = &rest[1..end];
        match entity {
            "amp" => out.push('&'),
            "lt" => out.push('<'),
            "gt" => out.push('>'),
            "quot" => out.push('"'),
            "apos" => out.push('\''),
            _ => {
                let code = entity
                    .strip_prefix("#x")
                    .and_then(|h| u32::from_str_radix(h, 16).ok())
                    .or_else(|| entity.strip_prefix('#').and_then(|d| d.parse().ok()));
                match code.and_then(char::from_u32) {
                    Some(c) => out.push(c),
                    None => out.push_str(&rest[..=end]),
                }
            }
        }
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    out
}

fn attribute(tag: &str, name: &str) -> Option<String> {
    let mut from = 0;
    while let Some(at) = tag[from..].find(name) {
        let start = from + at;
        let before = tag[..start].chars().next_back();
        let after = &tag[start + name.len()..];
        if before.is_some_and(|c| c.is_whitespace()) && after.trim_start().starts_with('=') {
            let value = after.trim_start()[1..].trim_start();
            let quote = value.chars().next().filter(|c| *c == '"' || *c == '\'')?;
            let inner = &value[1..];
            let end = inner.find(quote)?;
            return Some(unescape(&inner[..end]));
        }
        from = start + name.len();
    }
    None
}

fn tags<'a>(xml: &'a str, name: &'a str) -> impl Iterator<Item = &'a str> {
    let open = format!("<{name}");
    let mut rest = xml;
    std::iter::from_fn(move || {
        loop {
            let at = rest.find(&open)?;
            let after = &rest[at + open.len()..];
            let end = after.find('>')?;
            let boundary = after.chars().next().is_none_or(|c| c.is_whitespace() || c == '>' || c == '/');
            let tag = &rest[at..at + open.len() + end];
            rest = &after[end + 1..];
            if boundary {
                return Some(tag);
            }
        }
    })
}

pub fn keymap(path: &Path) -> Result<Vec<Shortcut>, String> {
    let xml = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    if !xml.contains("<keymap") {
        return Err("not a JetBrains keymap".into());
    }
    let mut out: Vec<Shortcut> = Vec::new();
    let mut rest = xml.as_str();
    while let Some(at) = rest.find("<action") {
        let block_end = rest[at..].find("</action>").map(|e| at + e).or_else(|| rest[at..].find("/>").map(|e| at + e));
        let Some(end) = block_end else { break };
        let block = &rest[at..end];
        if let Some(action) = tags(block, "action").next().and_then(|t| attribute(t, "id")) {
            let keystrokes: Vec<String> = tags(block, "keyboard-shortcut")
                .filter_map(|t| {
                    let first = attribute(t, "first-keystroke")?;
                    Some(match attribute(t, "second-keystroke") {
                        Some(second) => format!("{first}, {second}"),
                        None => first,
                    })
                })
                .collect();
            if !keystrokes.is_empty() {
                out.push(Shortcut { action, keystrokes });
            }
        }
        rest = &rest[end..];
        rest = rest.strip_prefix("</action>").unwrap_or(&rest[1.min(rest.len())..]);
    }
    Ok(out)
}

pub fn live_templates(path: &Path) -> Result<Vec<Template>, String> {
    let xml = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    if !xml.contains("<templateSet") {
        return Err("not a JetBrains live template file".into());
    }
    Ok(tags(&xml, "template")
        .filter_map(|t| {
            Some(Template {
                abbreviation: attribute(t, "name")?,
                body: attribute(t, "value").unwrap_or_default().replace('$', "\\$").replace("\\$END\\$", "$0"),
                description: attribute(t, "description").unwrap_or_default(),
            })
        })
        .collect())
}

pub fn keystroke_to_key(stroke: &str) -> String {
    stroke
        .split(", ")
        .map(|chord| {
            chord
                .split_whitespace()
                .map(|part| match part.to_ascii_lowercase().as_str() {
                    "control" | "ctrl" => "ctrl".to_string(),
                    "meta" | "cmd" => "cmd".to_string(),
                    "alt" => "alt".to_string(),
                    "shift" => "shift".to_string(),
                    "enter" => "enter".to_string(),
                    "escape" => "escape".to_string(),
                    other => other.to_string(),
                })
                .collect::<Vec<_>>()
                .join("+")
        })
        .collect::<Vec<_>>()
        .join(" ")
}
