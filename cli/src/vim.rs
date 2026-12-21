//! Vim keys over a text and a cursor: normal, insert, `:` command and `/` search modes.
//! Current limit: motions and the common edits only, no counts, visual mode or text objects; add them when asked for.
//! Current limit: every key walks the whole text; switch to a rope if files of many megabytes lag.

use crate::term::Key;

/// How many changes `u` can take back.
const HISTORY: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    #[default]
    Normal,
    Insert,
    Command,
    Search,
}

#[derive(Debug, Default)]
pub struct Buffer {
    pub text: Vec<char>,
    pub cursor: usize,
}

#[derive(Debug, Default)]
pub struct Vim {
    pub mode: Mode,
    /// What is typed after `:` or `/`.
    pub line: String,
    /// The first key of `dd`, `cc`, `yy` or `gg`.
    pending: Option<char>,
    register: Vec<char>,
    /// The register holds whole lines, so `p` puts them on lines of their own.
    linewise: bool,
    search: Vec<char>,
    undo: Vec<(Vec<char>, usize)>,
    redo: Vec<(Vec<char>, usize)>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    Done,
    /// Enter after `:`.
    Command(String),
    NotFound,
}

impl Vim {
    /// Forgets the history of the text that was here before.
    pub fn reset(&mut self) {
        self.mode = Mode::Normal;
        self.pending = None;
        self.undo.clear();
        self.redo.clear();
    }

    pub fn key(&mut self, key: Key, buffer: &mut Buffer) -> Action {
        buffer.cursor = buffer.cursor.min(buffer.text.len());
        match self.mode {
            Mode::Insert => self.insert_key(key, buffer),
            Mode::Command | Mode::Search => self.line_key(key, buffer),
            Mode::Normal => {
                let before = (buffer.text.clone(), buffer.cursor);
                let action = self.normal_key(key, buffer);
                // `u` and Ctrl-R manage the history themselves.
                if !matches!(key, Key::Char('u') | Key::Ctrl('r'))
                    && (self.mode == Mode::Insert || buffer.text != before.0)
                {
                    self.remember(before);
                }
                action
            }
        }
    }

    fn remember(&mut self, state: (Vec<char>, usize)) {
        if self.undo.len() == HISTORY {
            self.undo.remove(0);
        }
        self.undo.push(state);
        self.redo.clear();
    }

    fn insert_key(&mut self, key: Key, buffer: &mut Buffer) -> Action {
        let at = buffer.cursor;
        let start = line_start(&buffer.text, at);
        match key {
            Key::Esc => {
                self.mode = Mode::Normal;
                if at > start {
                    buffer.cursor -= 1;
                }
                // Nothing was typed: there is nothing to take back.
                if self.undo.last().is_some_and(|(text, _)| *text == buffer.text) {
                    self.undo.pop();
                }
            }
            Key::Char(c) => {
                buffer.text.insert(at, c);
                buffer.cursor += 1;
            }
            Key::Tab => {
                let indent: &[char] = if buffer.text.contains(&'\t') { &['\t'] } else { &[' '; 4] };
                buffer.text.splice(at..at, indent.iter().copied());
                buffer.cursor += indent.len();
            }
            Key::Enter => {
                let mut added = vec!['\n'];
                added.extend(buffer.text[start..at].iter().take_while(|c| matches!(c, ' ' | '\t')));
                buffer.cursor += added.len();
                buffer.text.splice(at..at, added);
            }
            Key::Backspace if at > 0 => {
                buffer.cursor -= 1;
                buffer.text.remove(buffer.cursor);
            }
            Key::Delete if at < buffer.text.len() => {
                buffer.text.remove(at);
            }
            _ => move_cursor(key, buffer, true),
        }
        Action::Done
    }

    fn line_key(&mut self, key: Key, buffer: &mut Buffer) -> Action {
        match key {
            Key::Enter => {
                let line = std::mem::take(&mut self.line);
                if std::mem::take(&mut self.mode) == Mode::Command {
                    return Action::Command(line.trim().to_string());
                }
                if !line.is_empty() {
                    self.search = line.chars().collect();
                }
                return self.find(buffer, true);
            }
            Key::Backspace if !self.line.is_empty() => {
                self.line.pop();
            }
            Key::Esc | Key::Backspace => {
                self.line.clear();
                self.mode = Mode::Normal;
            }
            Key::Char(c) => self.line.push(c),
            _ => {}
        }
        Action::Done
    }

    /// Moves to the next (or previous) match of the last search, going around the end of the text.
    fn find(&self, buffer: &mut Buffer, forward: bool) -> Action {
        let (text, wanted) = (&buffer.text, &self.search);
        let length = text.len();
        let found = (1..=length)
            .map(
                |step| if forward { (buffer.cursor + step) % length } else { (buffer.cursor + length - step) % length },
            )
            .find(|&at| !wanted.is_empty() && text[at..].starts_with(wanted));
        match found {
            Some(at) => {
                buffer.cursor = at;
                Action::Done
            }
            None => Action::NotFound,
        }
    }

    fn normal_key(&mut self, key: Key, buffer: &mut Buffer) -> Action {
        let at = buffer.cursor;
        let (start, end) = (line_start(&buffer.text, at), line_end(&buffer.text, at));
        let c = match key {
            Key::Char(c) => c,
            Key::Backspace => 'h',
            Key::Enter => 'j',
            Key::Delete => 'x',
            Key::Esc => {
                self.pending = None;
                return Action::Done;
            }
            Key::Ctrl('r') => {
                if let Some((text, cursor)) = self.redo.pop() {
                    self.undo.push((std::mem::replace(&mut buffer.text, text), at));
                    buffer.cursor = cursor;
                }
                return Action::Done;
            }
            _ => {
                move_cursor(key, buffer, false);
                return Action::Done;
            }
        };
        if let Some(first) = self.pending.take() {
            match (first, c) {
                ('g', 'g') => buffer.cursor = 0,
                ('y', 'y') | ('d', 'd') | ('c', 'c') => {
                    self.register = buffer.text[start..end].to_vec();
                    self.linewise = true;
                    if first == 'd' {
                        // The line goes with its break: the one after it, or the one before on the last line.
                        let (from, to) =
                            if end < buffer.text.len() { (start, end + 1) } else { (start.saturating_sub(1), end) };
                        buffer.text.drain(from..to);
                        buffer.cursor = line_start(&buffer.text, from.min(buffer.text.len()));
                    } else if first == 'c' {
                        buffer.text.drain(start..end);
                        buffer.cursor = start;
                        self.mode = Mode::Insert;
                    }
                }
                _ => {}
            }
            return Action::Done;
        }
        match c {
            'h' => buffer.cursor = at.saturating_sub(1).max(start),
            'l' => buffer.cursor = (at + 1).min(last(start, end)),
            'j' => move_cursor(Key::Down, buffer, false),
            'k' => move_cursor(Key::Up, buffer, false),
            '0' => buffer.cursor = start,
            '^' => buffer.cursor = (start..end).find(|&i| !buffer.text[i].is_whitespace()).unwrap_or(start),
            '$' => buffer.cursor = last(start, end),
            'w' => buffer.cursor = next_word(&buffer.text, at),
            'b' => buffer.cursor = previous_word(&buffer.text, at),
            'e' => buffer.cursor = word_end(&buffer.text, at),
            'G' => buffer.cursor = line_start(&buffer.text, buffer.text.len()),
            'i' => self.mode = Mode::Insert,
            'a' => {
                buffer.cursor = (at + 1).min(end);
                self.mode = Mode::Insert;
            }
            'I' => {
                buffer.cursor = start;
                self.mode = Mode::Insert;
            }
            'A' => {
                buffer.cursor = end;
                self.mode = Mode::Insert;
            }
            'o' | 'O' => {
                let place = if c == 'o' { end } else { start };
                buffer.text.insert(place, '\n');
                buffer.cursor = if c == 'o' { place + 1 } else { place };
                self.mode = Mode::Insert;
            }
            'x' if at < end => {
                self.register = vec![buffer.text.remove(at)];
                self.linewise = false;
                buffer.cursor = at.min(last(start, end - 1));
            }
            'D' | 'C' => {
                self.register = buffer.text.drain(at..end).collect();
                self.linewise = false;
                if c == 'C' {
                    self.mode = Mode::Insert;
                }
            }
            'p' | 'P' if self.linewise => {
                let mut added = self.register.clone();
                let place = if c == 'p' {
                    added.insert(0, '\n');
                    end
                } else {
                    added.push('\n');
                    start
                };
                buffer.text.splice(place..place, added);
                buffer.cursor = if c == 'p' { place + 1 } else { place };
            }
            'p' | 'P' if !self.register.is_empty() => {
                let place = if c == 'p' { (at + 1).min(end) } else { at };
                buffer.text.splice(place..place, self.register.iter().copied());
                buffer.cursor = place + self.register.len() - 1;
            }
            'u' => {
                if let Some((text, cursor)) = self.undo.pop() {
                    self.redo.push((std::mem::replace(&mut buffer.text, text), at));
                    buffer.cursor = cursor;
                }
            }
            'd' | 'c' | 'y' | 'g' => self.pending = Some(c),
            'n' => return self.find(buffer, true),
            'N' => return self.find(buffer, false),
            ':' | '/' => {
                self.mode = if c == ':' { Mode::Command } else { Mode::Search };
                self.line.clear();
            }
            _ => {}
        }
        Action::Done
    }
}

/// Arrows, Home and End. Insert mode may stand after the last character of a line, normal mode may not.
pub fn move_cursor(key: Key, buffer: &mut Buffer, insert: bool) {
    let at = buffer.cursor;
    let (start, end) = (line_start(&buffer.text, at), line_end(&buffer.text, at));
    let limit = |start, end| if insert { end } else { last(start, end) };
    match key {
        Key::Left => buffer.cursor = at.saturating_sub(1).max(start),
        Key::Right => buffer.cursor = (at + 1).min(limit(start, end)),
        Key::Home => buffer.cursor = start,
        Key::End => buffer.cursor = limit(start, end),
        Key::Up if start > 0 => {
            let above = line_start(&buffer.text, start - 1);
            buffer.cursor = (above + at - start).min(limit(above, start - 1));
        }
        Key::Down if end < buffer.text.len() => {
            let below = end + 1;
            buffer.cursor = (below + at - start).min(limit(below, line_end(&buffer.text, below)));
        }
        _ => {}
    }
}

/// The last character of a line, or its start when it is empty.
fn last(start: usize, end: usize) -> usize {
    end.saturating_sub(1).max(start)
}

pub fn line_start(text: &[char], at: usize) -> usize {
    text[..at.min(text.len())].iter().rposition(|&c| c == '\n').map_or(0, |i| i + 1)
}

pub fn line_end(text: &[char], at: usize) -> usize {
    let at = at.min(text.len());
    text[at..].iter().position(|&c| c == '\n').map_or(text.len(), |i| at + i)
}

fn next_word(text: &[char], mut at: usize) -> usize {
    while at < text.len() && !text[at].is_whitespace() {
        at += 1;
    }
    while at < text.len() && text[at].is_whitespace() {
        at += 1;
    }
    at
}

fn previous_word(text: &[char], mut at: usize) -> usize {
    while at > 0 && text[at - 1].is_whitespace() {
        at -= 1;
    }
    while at > 0 && !text[at - 1].is_whitespace() {
        at -= 1;
    }
    at
}

fn word_end(text: &[char], mut at: usize) -> usize {
    at += 1;
    while at < text.len() && text[at].is_whitespace() {
        at += 1;
    }
    while at + 1 < text.len() && !text[at + 1].is_whitespace() {
        at += 1;
    }
    at.min(text.len())
}
