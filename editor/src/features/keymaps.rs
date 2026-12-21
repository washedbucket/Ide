//! Keymap presets (other editors' shortcuts) and changing single key bindings.

use regex::Regex;

pub const NAMES: &[(&str, &str)] = &[
    ("cascade-ide", "Cascade IDE (default)"),
    ("vscode", "VS Code"),
    ("jetbrains", "JetBrains (IntelliJ, PyCharm, WebStorm…)"),
];

pub const VSCODE: &[(&str, &str)] = &[
    ("Ctrl+Shift+P", "view.commandPalette"),
    ("F1", "view.commandPalette"),
    ("Ctrl+P", "workspace.goToFile"),
    ("Ctrl+E", "workspace.goToFile"),
    ("Ctrl+T", "workspace.goToSymbol"),
    ("Ctrl+Shift+O", "editor.outline"),
    ("Ctrl+G", "editor.goToLine"),
    ("F12", "editor.goToDefinition"),
    ("Shift+F12", "editor.findUsages"),
    ("Alt+Shift+F12", "editor.findUsages"),
    ("F2", "editor.rename"),
    ("Ctrl+.", "code.quickFix"),
    ("Ctrl+Shift+R", "refactor.menu"),
    ("Ctrl+Space", "editor.triggerSuggest"),
    ("Ctrl+Slash", "editor.toggleComment"),
    ("Ctrl+K Ctrl+C", "cm:toggleComment"),
    ("Ctrl+K Ctrl+U", "cm:toggleComment"),
    ("Shift+Alt+A", "cm:toggleBlockComment"),
    ("Shift+Alt+F", "editor.format"),
    ("Shift+Alt+O", "code.optimizeImports"),
    ("Shift+Alt+H", "hierarchy.calls"),
    ("Ctrl+K Ctrl+F", "editor.format"),
    ("Alt+Up", "cm:moveLineUp"),
    ("Alt+Down", "cm:moveLineDown"),
    ("Shift+Alt+Up", "cm:copyLineUp"),
    ("Shift+Alt+Down", "cm:copyLineDown"),
    ("Ctrl+Shift+K", "cm:deleteLine"),
    ("Ctrl+Enter", "cm:insertBlankLine"),
    ("Ctrl+L", "cm:selectLine"),
    ("Ctrl+D", "cm:selectNextOccurrence"),
    ("Ctrl+Shift+L", "cm:selectSelectionMatches"),
    ("Ctrl+F2", "cm:selectSelectionMatches"),
    ("Shift+Alt+Right", "cm:selectParentSyntax"),
    ("Shift+Alt+Left", "cm:simplifySelection"),
    ("Ctrl+Shift+\\", "cm:cursorMatchingBracket"),
    ("Ctrl+]", "cm:indentMore"),
    ("Ctrl+[", "cm:indentLess"),
    ("Ctrl+Shift+[", "cm:foldCode"),
    ("Ctrl+Shift+]", "cm:unfoldCode"),
    ("Ctrl+K Ctrl+0", "cm:foldAll"),
    ("Ctrl+K Ctrl+J", "cm:unfoldAll"),
    ("Ctrl+F", "cm:openSearchPanel"),
    ("Ctrl+H", "cm:openSearchPanel"),
    ("Ctrl+Shift+F", "search.findInFiles"),
    ("Ctrl+Shift+H", "search.replaceInFiles"),
    ("F8", "cm:nextDiagnostic"),
    ("Ctrl+S", "file.save"),
    ("Ctrl+K S", "file.saveAll"),
    ("Ctrl+N", "file.new"),
    ("Ctrl+W", "file.close"),
    ("Ctrl+F4", "file.close"),
    ("Ctrl+K Ctrl+W", "file.closeAll"),
    ("Ctrl+Shift+T", "file.reopenClosed"),
    ("Ctrl+K Ctrl+O", "file.openFolder"),
    ("Ctrl+B", "view.toggleSide"),
    ("Ctrl+J", "view.toggleBottom"),
    ("Ctrl+`", "view.terminal"),
    ("Ctrl+Shift+`", "terminal.new"),
    ("Ctrl+Shift+E", "view.explorer"),
    ("Ctrl+Shift+G", "view.git"),
    ("Ctrl+Shift+X", "view.extensions"),
    ("Ctrl+Shift+M", "view.problems"),
    ("Ctrl+Shift+V", "view.preview"),
    ("Ctrl+\\", "editor.splitRight"),
    ("Ctrl+1", "editor.focusGroup1"),
    ("Ctrl+2", "editor.focusGroup2"),
    ("Ctrl+3", "editor.focusGroup3"),
    ("Ctrl+Comma", "settings.open"),
    ("Ctrl+K Ctrl+S", "settings.keybindings"),
    ("Ctrl+K Ctrl+T", "keymap.select"),
    ("Ctrl+Shift+B", "build.build"),
    ("Ctrl+; C", "test.runAtCursor"),
    ("Ctrl+; F", "test.runFile"),
    ("Ctrl+; A", "test.runAll"),
    ("Ctrl+; L", "test.rerun"),
    ("Ctrl+; E", "test.rerunFailed"),
    ("F5", "debug.start"),
    ("Ctrl+F5", "build.run"),
    ("Shift+F5", "debug.stop"),
    ("F9", "debug.toggleBreakpoint"),
    ("F10", "debug.stepOver"),
    ("F11", "debug.stepInto"),
    ("Shift+F11", "debug.stepOut"),
    ("F6", "debug.pause"),
    ("Ctrl+Shift+F5", "debug.restart"),
    ("Ctrl+=", "view.zoomIn"),
    ("Ctrl+-", "view.zoomOut"),
];

pub const JETBRAINS: &[(&str, &str)] = &[
    ("Ctrl+Shift+A", "view.commandPalette"),
    ("Shift Shift", "nav.searchEverywhere"),
    ("Ctrl+Shift+N", "workspace.goToFile"),
    ("Ctrl+E", "workspace.goToFile"),
    ("Ctrl+N", "workspace.goToSymbol"),
    ("Ctrl+Alt+Shift+N", "workspace.goToSymbol"),
    ("Alt+7", "editor.outline"),
    ("Ctrl+G", "editor.goToLine"),
    ("Ctrl+B", "editor.goToDefinition"),
    ("Alt+F7", "editor.findUsages"),
    ("Ctrl+Alt+F7", "editor.findUsages"),
    ("Shift+F6", "editor.rename"),
    ("Ctrl+Alt+Shift+T", "refactor.menu"),
    ("Ctrl+Alt+V", "refactor.extractVariable"),
    ("Ctrl+Alt+M", "refactor.extractMethod"),
    ("Ctrl+Alt+N", "refactor.inlineVariable"),
    ("Alt+Delete", "refactor.safeDelete"),
    ("Alt+Insert", "code.generate"),
    ("Ctrl+Space", "editor.triggerSuggest"),
    ("Ctrl+Slash", "editor.toggleComment"),
    ("Ctrl+Shift+Slash", "cm:toggleBlockComment"),
    ("Ctrl+Alt+L", "editor.format"),
    ("Ctrl+Alt+O", "code.optimizeImports"),
    ("Ctrl+Alt+Shift+I", "code.inspect"),
    ("Ctrl+Alt+H", "hierarchy.calls"),
    ("Ctrl+H", "hierarchy.types"),
    ("Ctrl+D", "cm:copyLineDown"),
    ("Ctrl+Y", "cm:deleteLine"),
    ("Alt+Shift+Up", "cm:moveLineUp"),
    ("Alt+Shift+Down", "cm:moveLineDown"),
    ("Ctrl+Shift+Up", "cm:moveLineUp"),
    ("Ctrl+Shift+Down", "cm:moveLineDown"),
    ("Shift+Enter", "cm:insertBlankLine"),
    ("Ctrl+W", "cm:selectParentSyntax"),
    ("Ctrl+Shift+W", "cm:simplifySelection"),
    ("Alt+J", "cm:selectNextOccurrence"),
    ("Ctrl+Alt+Shift+J", "cm:selectSelectionMatches"),
    ("Ctrl+Shift+M", "cm:cursorMatchingBracket"),
    ("Ctrl+-", "cm:foldCode"),
    ("Ctrl+=", "cm:unfoldCode"),
    ("Ctrl+Shift+-", "cm:foldAll"),
    ("Ctrl+Shift+=", "cm:unfoldAll"),
    ("Ctrl+F", "cm:openSearchPanel"),
    ("Ctrl+R", "cm:openSearchPanel"),
    ("Ctrl+Shift+F", "search.findInFiles"),
    ("Ctrl+Shift+R", "search.replaceInFiles"),
    ("F2", "cm:nextDiagnostic"),
    ("Ctrl+Z", "cm:undo"),
    ("Ctrl+Shift+Z", "cm:redo"),
    ("Ctrl+S", "file.saveAll"),
    ("Ctrl+Alt+Insert", "file.new"),
    ("Ctrl+F4", "file.close"),
    ("Alt+1", "view.explorer"),
    ("Alt+4", "view.toggleBottom"),
    ("Alt+6", "view.problems"),
    ("Alt+9", "view.git"),
    ("Ctrl+K", "view.git"),
    ("Alt+F12", "view.terminal"),
    ("Ctrl Ctrl", "terminal.runAnything"),
    ("Ctrl+Shift+F12", "view.toggleSide"),
    ("Ctrl+Alt+S", "settings.open"),
    ("Ctrl+Alt+Shift+S", "settings.projectSettings"),
    ("Ctrl+Backquote", "keymap.select"),
    ("Ctrl+F9", "build.build"),
    ("Shift+F10", "build.run"),
    ("Ctrl+Shift+F10", "run.context"),
    ("Alt+Shift+F10", "run.configurations"),
    ("Alt+`", "git.operations"),
    ("Ctrl+F6", "refactor.changeSignature"),
    ("F6", "refactor.move"),
    ("Alt+Enter", "code.quickFix"),
    ("Ctrl+Alt+T", "template.surround"),
    ("Ctrl+Alt+Left", "nav.back"),
    ("Ctrl+Alt+Right", "nav.forward"),
    ("Ctrl+Shift+E", "nav.recentLocations"),
    ("Ctrl+Shift+Backspace", "nav.lastEdit"),
    ("Ctrl+Tab", "nav.switcher"),
    ("Alt+Slash", "editor.cyclicExpandWord"),
    ("F11", "nav.toggleBookmark"),
    ("Ctrl+F11", "nav.toggleBookmarkMnemonic"),
    ("Shift+F11", "nav.bookmarks"),
    ("Ctrl+Shift+T", "nav.goToTest"),
    ("Ctrl+Alt+Home", "nav.goToRelated"),
    ("Ctrl+Alt+B", "nav.goToImplementation"),
    ("Ctrl+U", "nav.goToSuper"),
    ("Ctrl+F12", "nav.fileStructure"),
    ("Ctrl+Shift+B", "nav.goToTypeDeclaration"),
    ("Ctrl+J", "template.insert"),
    ("Ctrl+Shift+J", "editor.joinLines"),
    ("Ctrl+Shift+Enter", "editor.completeStatement"),
    ("Ctrl+Shift+I", "editor.quickDefinition"),
    ("Ctrl+Q", "editor.quickDoc"),
    ("Ctrl+P", "editor.parameterInfo"),
    ("Ctrl+Shift+H", "hierarchy.methods"),
    ("Ctrl+Shift+F6", "refactor.typeMigration"),
    ("Ctrl+Alt+Y", "file.synchronize"),
    ("Ctrl+Alt+P", "refactor.introduceParameter"),
    ("Ctrl+Alt+C", "refactor.introduceConstant"),
    ("Ctrl+Alt+Shift+Insert", "scratch.new"),
    ("Ctrl+Shift+`", "git.branches"),
    ("Shift+F9", "debug.start"),
    ("Ctrl+F2", "debug.stop"),
    ("F7", "debug.stepInto"),
    ("Shift+F7", "debug.smartStepInto"),
    ("F8", "debug.stepOver"),
    ("Shift+F8", "debug.stepOut"),
    ("F9", "debug.continue"),
    ("Alt+F9", "debug.runToCursor"),
    ("Alt+F8", "debug.evaluate"),
    ("Ctrl+Shift+F8", "debug.editBreakpoint"),
    ("Ctrl+F8", "debug.toggleBreakpoint"),
    ("Alt+Shift+C", "localHistory.showProject"),
    ("Alt+Shift+H", "localHistory.show"),
    ("Alt+Shift+F11", "todo.show"),
];

pub fn preset(name: &str) -> Option<&'static [(&'static str, &'static str)]> {
    match name {
        "vscode" => Some(VSCODE),
        "jetbrains" | "intellij" => Some(JETBRAINS),
        _ => None,
    }
}

pub fn set_key(text: &str, key: &str, value: &serde_json::Value) -> String {
    let pretty = serde_json::to_string(value).unwrap_or_else(|_| "null".into());
    let re = Regex::new(&format!(r#"(?m)^(\s*)"{}"\s*:\s*"#, regex::escape(key))).expect("valid");
    if let Some(m) = re.find(text) {
        let rest = &text[m.end()..];
        let mut it = serde_json::Deserializer::from_str(rest).into_iter::<serde_json::Value>();
        if it.next().is_some_and(|v| v.is_ok()) {
            let used = it.byte_offset();
            return format!("{}{}{}", &text[..m.end()], pretty, &rest[used..]);
        }
    }
    match text.find('{') {
        Some(i) => {
            let rest = text[i + 1..].trim_start();
            let sep = if rest.starts_with('}') { "" } else { "," };
            format!("{}\n  \"{key}\": {pretty}{sep}{}", &text[..=i], &text[i + 1..])
        }
        None => format!("{{\n  \"{key}\": {pretty}\n}}\n"),
    }
}

pub fn set_in_settings(text: &str, name: &str) -> String {
    let re = Regex::new(r#""keymap"\s*:\s*"[^"]*""#).expect("valid");
    let value = format!("\"keymap\": \"{name}\"");
    if re.is_match(text) {
        return re.replace(text, regex::NoExpand(&value)).into_owned();
    }
    match text.find('{') {
        Some(i) => {
            let rest = text[i + 1..].trim_start();
            let sep = if rest.starts_with('}') { "" } else { "," };
            format!("{}\n  {value}{sep}{}", &text[..=i], &text[i + 1..])
        }
        None => format!("{{\n  {value}\n}}\n"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_have_unique_keys_and_edit_settings() {
        for p in [VSCODE, JETBRAINS] {
            let mut keys: Vec<String> = p.iter().map(|(k, _)| k.to_lowercase()).collect();
            keys.sort();
            let n = keys.len();
            keys.dedup();
            assert_eq!(n, keys.len());
        }
        assert_eq!(
            set_in_settings("{\n  \"theme\": \"x\"\n}", "vscode"),
            "{\n  \"keymap\": \"vscode\",\n  \"theme\": \"x\"\n}"
        );
        assert_eq!(set_in_settings("{ \"keymap\": \"cascade-ide\" }", "jetbrains"), "{ \"keymap\": \"jetbrains\" }");
        assert_eq!(set_in_settings("{}", "vscode"), "{\n  \"keymap\": \"vscode\"}");
    }
}
