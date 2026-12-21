//! `cascade-ide-cli [file]`: the IDE in the terminal. Vim keys, with dark panels, an accent
//! bar beside the line being typed, a status row and a Ctrl-P file palette.

mod term;
mod vim;

use std::io::Write;
use std::path::{Path, PathBuf};
use term::{Key, Terminal};
use vim::{Action, Buffer, Mode, Vim, line_end, line_start};

const BACKGROUND: &str = "\x1b[48;2;10;10;10m";
const PANEL: &str = "\x1b[48;2;20;20;20m";
const ELEMENT: &str = "\x1b[48;2;30;30;30m";
const TEXT: &str = "\x1b[38;2;238;238;238m";
const MUTED: &str = "\x1b[38;2;128;128;128m";
const PEACH: &str = "\x1b[38;2;250;178;131m";
const BLUE: &str = "\x1b[38;2;92;156;245m";
const GREEN: &str = "\x1b[38;2;127;216;143m";
const PURPLE: &str = "\x1b[38;2;157;124;216m";

const HELP: &str = ":w [file]  :q  :q!  :wq  :e file  :<line>  :files  /text  n N  u Ctrl-R  Ctrl-P";
const TAB: usize = 4;
/// The file palette stops looking after this many files.
const FILES: usize = 5000;

#[derive(Default)]
struct App {
    buffer: Buffer,
    vim: Vim,
    path: Option<PathBuf>,
    /// The text as it is on disk.
    saved: Vec<char>,
    /// The file ends its lines with `\r\n`.
    windows_lines: bool,
    message: String,
    palette: Option<Palette>,
    /// The first line and column on screen.
    top: usize,
    left: usize,
    quit: bool,
}

struct Palette {
    files: Vec<String>,
    filter: String,
    selected: usize,
}

impl Palette {
    fn matches(&self) -> Vec<&String> {
        let wanted = self.filter.to_lowercase();
        self.files.iter().filter(|f| f.to_lowercase().contains(&wanted)).collect()
    }
}

impl App {
    fn modified(&self) -> bool {
        self.buffer.text != self.saved
    }

    /// Replaces the buffer with a file; a path that does not exist yet starts empty.
    fn open(&mut self, path: PathBuf) -> Result<(), String> {
        let content = match std::fs::read_to_string(&path) {
            Ok(content) => content,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        self.windows_lines = content.contains("\r\n");
        let mut content = content.replace("\r\n", "\n");
        // The last line break belongs to the file, not to the text: `write` puts it back.
        if content.ends_with('\n') {
            content.pop();
        }
        self.buffer = Buffer { text: content.chars().collect(), cursor: 0 };
        self.saved = self.buffer.text.clone();
        self.vim.reset();
        self.message = format!("\"{}\"", path.display());
        self.path = Some(path);
        (self.top, self.left) = (0, 0);
        Ok(())
    }

    fn write(&mut self, to: Option<&str>) -> Result<(), String> {
        let path = to.map(PathBuf::from).or_else(|| self.path.clone()).ok_or("no file name; use :w <file>")?;
        if to.is_some() && self.path.as_ref() != Some(&path) && path.exists() {
            return Err(format!("{} exists; open it with :e to change it", path.display()));
        }
        let mut content: String = self.buffer.text.iter().collect();
        if !content.is_empty() {
            content.push('\n');
        }
        if self.windows_lines {
            content = content.replace('\n', "\r\n");
        }
        save(&path, content.as_bytes()).map_err(|e| format!("{}: {e}", path.display()))?;
        self.message = format!("\"{}\" {} bytes written", path.display(), content.len());
        self.saved = self.buffer.text.clone();
        self.path = Some(path);
        Ok(())
    }

    fn guard(&self) -> Result<(), String> {
        if self.modified() { Err("no write since the last change (add ! to override)".into()) } else { Ok(()) }
    }

    fn command(&mut self, line: &str) -> Result<(), String> {
        let (name, argument) = line.split_once(' ').map_or((line, None), |(n, a)| (n, Some(a.trim())));
        match name {
            "" => {}
            "q" | "quit" => {
                self.guard()?;
                self.quit = true;
            }
            "q!" => self.quit = true,
            "w" | "write" => self.write(argument)?,
            "wq" | "x" => {
                self.write(argument)?;
                self.quit = true;
            }
            "e" | "edit" | "e!" => {
                if name != "e!" {
                    self.guard()?;
                }
                let path = argument.map(PathBuf::from).or_else(|| self.path.clone()).ok_or("use :e <file>")?;
                self.open(path)?;
            }
            "files" => self.show_palette(),
            "h" | "help" => self.message = HELP.into(),
            _ => {
                let number: usize = name.parse().map_err(|_| format!("not a command: {name}"))?;
                let mut at = 0;
                for _ in 1..number {
                    let end = line_end(&self.buffer.text, at);
                    if end == self.buffer.text.len() {
                        break;
                    }
                    at = end + 1;
                }
                self.buffer.cursor = at;
            }
        }
        Ok(())
    }

    fn show_palette(&mut self) {
        let mut files = Vec::new();
        list(Path::new("."), &mut files);
        files.sort();
        self.palette = Some(Palette { files, filter: String::new(), selected: 0 });
    }

    fn key(&mut self, key: Key, rows: usize) {
        if let Some(palette) = &mut self.palette {
            let count = palette.matches().len();
            match key {
                Key::Esc | Key::Ctrl('c') => self.palette = None,
                Key::Up | Key::Ctrl('p') => palette.selected = palette.selected.saturating_sub(1),
                Key::Down | Key::Ctrl('n') => palette.selected = (palette.selected + 1).min(count.saturating_sub(1)),
                Key::Char(c) => {
                    palette.filter.push(c);
                    palette.selected = 0;
                }
                Key::Backspace => {
                    palette.filter.pop();
                    palette.selected = 0;
                }
                Key::Enter => {
                    let chosen = palette.matches().get(palette.selected).map(|f| PathBuf::from(f.as_str()));
                    self.palette = None;
                    if let Some(path) = chosen
                        && let Err(e) = self.guard().and_then(|()| self.open(path))
                    {
                        self.message = e;
                    }
                }
                _ => {}
            }
            return;
        }
        self.message.clear();
        let half = (rows / 2).max(1);
        match key {
            Key::Ctrl('p') if self.vim.mode == Mode::Normal => self.show_palette(),
            Key::Ctrl('c') if self.vim.mode == Mode::Normal => self.message = "type :q and press Enter to quit".into(),
            Key::Ctrl('d') | Key::PageDown => {
                (0..half).for_each(|_| vim::move_cursor(Key::Down, &mut self.buffer, self.vim.mode == Mode::Insert))
            }
            Key::Ctrl('u') | Key::PageUp => {
                (0..half).for_each(|_| vim::move_cursor(Key::Up, &mut self.buffer, self.vim.mode == Mode::Insert))
            }
            _ => {
                let key = if key == Key::Ctrl('c') { Key::Esc } else { key };
                match self.vim.key(key, &mut self.buffer) {
                    Action::Done => {}
                    Action::NotFound => self.message = "pattern not found".into(),
                    Action::Command(line) => {
                        if let Err(e) = self.command(&line) {
                            self.message = e;
                        }
                    }
                }
            }
        }
    }

    /// The whole screen and where the cursor goes on it.
    fn draw(&mut self, columns: usize, rows: usize) -> String {
        let body = rows.saturating_sub(3).max(1);
        let mut screen = vec![format!("{BACKGROUND}{}", " ".repeat(columns)); body];
        let text = &self.buffer.text;
        let cursor = self.buffer.cursor.min(text.len());
        let row = text[..cursor].iter().filter(|&&c| c == '\n').count();
        let column = text[line_start(text, cursor)..cursor].iter().fold(0, |width, &c| width + cell_width(c, width));
        let lines: Vec<&[char]> = text.split(|&c| c == '\n').collect();
        let gutter = lines.len().to_string().len().max(3) + 2;
        let width = columns.saturating_sub(gutter).max(1);
        self.top = self.top.min(row).max((row + 1).saturating_sub(body));
        self.left = self.left.min(column).max((column + 1).saturating_sub(width));
        let start_screen = self.path.is_none() && text.is_empty() && self.vim.mode != Mode::Insert;
        if start_screen {
            let middle = (body / 2).saturating_sub(3);
            let logo = [
                (PEACH, "c a s c a d e   i d e"),
                (MUTED, ""),
                (TEXT, "Ctrl-P  open a file"),
                (TEXT, "i       start writing"),
                (TEXT, ":help   commands"),
                (TEXT, ":q      quit"),
            ];
            for (offset, (color, line)) in logo.into_iter().enumerate() {
                if let Some(slot) = screen.get_mut(middle + offset) {
                    let indent = columns.saturating_sub(21) / 2;
                    *slot = format!("{BACKGROUND}{color}{}", fit(&format!("{}{line}", " ".repeat(indent)), columns));
                }
            }
        } else {
            for (offset, slot) in screen.iter_mut().enumerate() {
                let number = self.top + offset;
                *slot = match lines.get(number) {
                    Some(line) => {
                        let shown: String = expand(line).chars().skip(self.left).collect();
                        let back = if number == row { PANEL } else { BACKGROUND };
                        let mark = if number == row { PEACH } else { MUTED };
                        format!("{back}{mark}{:>1$}  {TEXT}{2}", number + 1, gutter - 2, fit(&shown, width))
                    }
                    None => format!("{BACKGROUND}{MUTED}{}", fit("~", columns)),
                };
            }
        }

        let (mode, color) = match self.vim.mode {
            Mode::Normal => ("NORMAL", BLUE),
            Mode::Insert => ("INSERT", GREEN),
            Mode::Command => ("COMMAND", PEACH),
            Mode::Search => ("SEARCH", PURPLE),
        };
        let typed = match self.vim.mode {
            Mode::Command => format!(":{}", self.vim.line),
            Mode::Search => format!("/{}", self.vim.line),
            _ => self.message.clone(),
        };
        screen.push(format!("{BACKGROUND}{}", " ".repeat(columns)));
        screen.push(format!("{ELEMENT}{color}┃ {TEXT}{}", fit(&clean(&typed), columns.saturating_sub(2))));
        let name = self.path.as_ref().map_or_else(|| "[no name]".to_string(), |p| clean(&p.to_string_lossy()));
        let left = format!(" {name}{}", if self.modified() { " [+]" } else { "" });
        let right = format!("{}:{}  ctrl-p files ", row + 1, column + 1);
        let room = columns.saturating_sub(mode.len() + 2 + right.len());
        screen.push(format!("{color}\x1b[7m {mode} \x1b[27m{PANEL}{TEXT}{}{MUTED}{right}", fit(&left, room)));

        let mut frame = String::from("\x1b[?25l");
        for (number, line) in screen.iter().take(rows).enumerate() {
            frame += &format!("\x1b[{};1H{line}", number + 1);
        }
        let mut place = match self.vim.mode {
            Mode::Command | Mode::Search => (body + 2, 4 + self.vim.line.chars().count()),
            _ => (row - self.top + 1, gutter + column - self.left + 1),
        };
        let mut visible = !start_screen || matches!(self.vim.mode, Mode::Command | Mode::Search);
        if let Some(palette) = &mut self.palette {
            let width = columns.saturating_sub(4).min(72);
            let x = (columns - width) / 2 + 1;
            let height = body.saturating_sub(4).clamp(1, 15);
            let matches = palette.matches();
            let first = (palette.selected + 1).saturating_sub(height);
            frame += &format!(
                "\x1b[2;{x}H{ELEMENT}{PEACH}┃ {TEXT}{}",
                fit(&format!("Files  {}", palette.filter), width.saturating_sub(2))
            );
            for offset in 0..height {
                let entry = matches.get(first + offset);
                let back = if entry.is_some() && first + offset == palette.selected {
                    "\x1b[48;2;250;178;131m\x1b[38;2;10;10;10m".to_string()
                } else {
                    format!("{PANEL}{TEXT}")
                };
                let label = entry.map_or_else(String::new, |f| clean(f));
                frame += &format!("\x1b[{};{x}H{back}  {}", 3 + offset, fit(&label, width.saturating_sub(2)));
            }
            place = (2, x + 9 + palette.filter.chars().count());
            visible = true;
        }
        let shape = if self.vim.mode == Mode::Normal && self.palette.is_none() { 2 } else { 6 };
        frame += &format!("\x1b[0m\x1b[{};{}H\x1b[{shape} q", place.0.min(rows), place.1.min(columns));
        if visible {
            frame += "\x1b[?25h";
        }
        frame
    }
}

/// How many cells a character takes at a column. Current limit: wide (CJK, emoji) characters count as one.
fn cell_width(c: char, column: usize) -> usize {
    if c == '\t' { TAB - column % TAB } else { 1 }
}

fn expand(line: &[char]) -> String {
    let mut out = String::new();
    let mut column = 0;
    for &c in line {
        let width = cell_width(c, column);
        match c {
            '\t' => out.extend(std::iter::repeat_n(' ', width)),
            // A file must not be able to send its own escape sequences to the terminal.
            c if c.is_control() => out.push('?'),
            c => out.push(c),
        }
        column += width;
    }
    out
}

fn clean(text: &str) -> String {
    text.chars().map(|c| if c.is_control() { '?' } else { c }).collect()
}

/// Exactly `width` characters: cut or padded.
fn fit(text: &str, width: usize) -> String {
    let cut: String = text.chars().take(width).collect();
    format!("{cut:<width$}")
}

/// Replaces the file in one step, through a link to it, and keeps its permissions.
fn save(path: &Path, data: &[u8]) -> Result<(), String> {
    let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let permissions = std::fs::metadata(&target).ok().map(|m| m.permissions());
    if permissions.as_ref().is_some_and(|p| p.readonly()) {
        return Err("the file is read-only".into());
    }
    extras::fs::write_atomic(&target, data).map_err(|e| e.to_string())?;
    if let Some(permissions) = permissions {
        std::fs::set_permissions(&target, permissions).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// The files under a folder, leaving out hidden entries and build output.
fn list(folder: &Path, found: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(folder) else { return };
    let mut folders = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Ok(kind) = entry.file_type() else { continue };
        if name.starts_with('.') || matches!(name.as_str(), "target" | "node_modules") {
            continue;
        }
        if kind.is_dir() {
            folders.push(entry.path());
        } else if found.len() < FILES {
            let path = entry.path();
            found.push(path.strip_prefix(".").unwrap_or(&path).to_string_lossy().replace('\\', "/"));
        }
    }
    for folder in folders {
        if found.len() < FILES {
            list(&folder, found);
        }
    }
}

fn run(path: Option<PathBuf>) -> Result<(), String> {
    let mut app = App::default();
    let mut folder = false;
    match path {
        Some(path) if path.is_dir() => {
            std::env::set_current_dir(&path).map_err(|e| e.to_string())?;
            folder = true;
        }
        Some(path) => app.open(path)?,
        None => {}
    }
    if folder {
        app.show_palette();
    }
    let terminal = Terminal::open().map_err(|e| format!("this needs a terminal: {e}"))?;
    while !app.quit {
        let (columns, rows) = terminal.size();
        let mut out = std::io::stdout().lock();
        out.write_all(app.draw(columns, rows).as_bytes()).and_then(|()| out.flush()).map_err(|e| e.to_string())?;
        for key in terminal.keys().map_err(|e| e.to_string())? {
            if !app.quit {
                app.key(key, rows.saturating_sub(3));
            }
        }
    }
    Ok(())
}

fn main() {
    let argument = std::env::args_os().nth(1);
    if argument.as_ref().is_some_and(|a| a == "-h" || a == "--help") {
        println!("usage: cascade-ide-cli [file | folder]\n\n{HELP}");
        return;
    }
    if let Err(e) = run(argument.map(PathBuf::from)) {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}
