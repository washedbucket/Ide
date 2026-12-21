//! The debuggers the IDE drives (gdb, lldb, pdb, delve, jdb, node inspect) and how each is started for a project.

use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Debugger {
    Gdb,
    Lldb,
    Pdb,
    Delve,
    Jdb,
    Node,
}

impl Debugger {
    pub fn from_command(cmd: &str) -> Option<Debugger> {
        [
            ("rust-gdb", Debugger::Gdb),
            ("gdb", Debugger::Gdb),
            ("lldb", Debugger::Lldb),
            ("pdb", Debugger::Pdb),
            ("dlv", Debugger::Delve),
            ("jdb", Debugger::Jdb),
            ("node inspect", Debugger::Node),
        ]
        .into_iter()
        .find(|(k, _)| cmd.contains(k))
        .map(|(_, d)| d)
    }

    fn break_cmd(self, file: &Path, line: usize) -> String {
        let f = file.to_string_lossy();
        match self {
            Debugger::Gdb => format!("break {f}:{line}"),
            Debugger::Lldb => format!("breakpoint set --file {f} --line {line}"),
            Debugger::Pdb => format!("break {f}:{line}"),
            Debugger::Delve => format!("break {f}:{line}"),
            Debugger::Jdb => {
                let class = file.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                format!("stop at {class}:{line}")
            }
            Debugger::Node => format!("setBreakpoint('{}', {line})", f.replace('\'', "\\'")),
        }
    }

    pub fn startup(self, breakpoints: &[(std::path::PathBuf, usize)]) -> Vec<String> {
        let mut cmds = Vec::new();
        if self == Debugger::Gdb {
            cmds.push("set pagination off".to_string());
            cmds.push("set confirm off".to_string());
        }
        cmds.extend(breakpoints.iter().map(|(f, l)| self.break_cmd(f, *l)));
        cmds.push(
            match self {
                Debugger::Gdb | Debugger::Lldb | Debugger::Jdb => "run",
                Debugger::Pdb | Debugger::Delve | Debugger::Node => {
                    if breakpoints.is_empty() {
                        "next"
                    } else {
                        "continue"
                    }
                }
            }
            .to_string(),
        );
        cmds
    }

    pub fn buttons(self) -> [(&'static str, &'static str); 5] {
        match self {
            Debugger::Gdb => [
                ("Continue", "continue"),
                ("Step into", "step"),
                ("Step over", "next"),
                ("Backtrace", "bt"),
                ("Locals", "info locals"),
            ],
            Debugger::Lldb => [
                ("Continue", "continue"),
                ("Step into", "step"),
                ("Step over", "next"),
                ("Backtrace", "bt"),
                ("Locals", "frame variable"),
            ],
            Debugger::Pdb => [
                ("Continue", "continue"),
                ("Step into", "step"),
                ("Step over", "next"),
                ("Backtrace", "where"),
                ("Locals", "p locals()"),
            ],
            Debugger::Delve => [
                ("Continue", "continue"),
                ("Step into", "step"),
                ("Step over", "next"),
                ("Backtrace", "stack"),
                ("Locals", "locals"),
            ],
            Debugger::Jdb => [
                ("Continue", "cont"),
                ("Step into", "step"),
                ("Step over", "next"),
                ("Backtrace", "where"),
                ("Locals", "locals"),
            ],
            Debugger::Node => [
                ("Continue", "cont"),
                ("Step into", "step"),
                ("Step over", "next"),
                ("Backtrace", "backtrace"),
                ("Locals", "exec(JSON.stringify(this))"),
            ],
        }
    }
}

pub fn cargo_package_name(root: &Path) -> Option<String> {
    let text = std::fs::read_to_string(root.join("Cargo.toml")).ok()?;
    let mut in_package = false;
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            in_package = t == "[package]";
        } else if in_package && t.starts_with("name") {
            let name = t.split('=').nth(1)?.trim().trim_matches('"').to_string();
            return name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-').then_some(name);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gdb_startup_sets_breaks_then_runs() {
        let d = Debugger::from_command("cc -g x.c && gdb -q ./x").unwrap();
        let cmds = d.startup(&[("x.c".into(), 3)]);
        assert_eq!(cmds.last().unwrap(), "run");
        assert!(cmds.contains(&"break x.c:3".to_string()));
    }
}
