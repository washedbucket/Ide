//! The terminal: raw mode, its size and the keys typed into it. The console API on Windows, `stty` elsewhere.

use std::io::{self, Read, Write};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Ctrl(char),
    Enter,
    Esc,
    Backspace,
    Delete,
    Tab,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
}

/// Raw mode on the alternate screen for as long as this lives, a panic included.
pub struct Terminal {
    saved: sys::Saved,
}

impl Terminal {
    pub fn open() -> io::Result<Self> {
        let saved = sys::raw()?;
        print!("\x1b[?1049h");
        io::stdout().flush()?;
        Ok(Self { saved })
    }

    /// Columns and rows.
    pub fn size(&self) -> (usize, usize) {
        sys::size().unwrap_or((80, 24))
    }

    /// Waits for input and returns the keys in it; a pasted block arrives as many keys.
    pub fn keys(&self) -> io::Result<Vec<Key>> {
        let mut buffer = [0u8; 4096];
        let mut bytes = Vec::new();
        loop {
            let read = io::stdin().read(&mut buffer)?;
            if read == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            bytes.extend_from_slice(&buffer[..read]);
            match std::str::from_utf8(&bytes) {
                Ok(text) => return Ok(parse(text)),
                // A character cut in two by the end of the buffer: read the rest of it.
                Err(e) if e.error_len().is_none() => continue,
                Err(_) => return Ok(parse(&String::from_utf8_lossy(&bytes))),
            }
        }
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        print!("\x1b[0m\x1b[?25h\x1b[0 q\x1b[?1049l");
        let _ = io::stdout().flush();
        sys::restore(&self.saved);
    }
}

fn parse(text: &str) -> Vec<Key> {
    let mut keys = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        keys.push(match c {
            '\x1b' if matches!(chars.peek(), Some('[' | 'O')) => {
                chars.next();
                let mut sequence = String::new();
                for c in chars.by_ref() {
                    sequence.push(c);
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
                match sequence.as_str() {
                    "A" => Key::Up,
                    "B" => Key::Down,
                    "C" => Key::Right,
                    "D" => Key::Left,
                    "H" | "1~" => Key::Home,
                    "F" | "4~" => Key::End,
                    "3~" => Key::Delete,
                    "5~" => Key::PageUp,
                    "6~" => Key::PageDown,
                    _ => continue,
                }
            }
            '\x1b' => Key::Esc,
            '\r' => {
                // A pasted Windows line break is one Enter.
                chars.next_if_eq(&'\n');
                Key::Enter
            }
            '\n' => Key::Enter,
            '\t' => Key::Tab,
            '\x7f' | '\x08' => Key::Backspace,
            '\x01'..='\x1a' => Key::Ctrl((b'a' + c as u8 - 1) as char),
            c if c.is_control() => continue,
            c => Key::Char(c),
        });
    }
    keys
}

#[cfg(windows)]
mod sys {
    use std::ffi::c_void;
    use std::io;

    const STDIN: u32 = -10i32 as u32;
    const STDOUT: u32 = -11i32 as u32;
    const PROCESSED_LINE_ECHO: u32 = 0x1 | 0x2 | 0x4;
    const VIRTUAL_TERMINAL_INPUT: u32 = 0x200;
    const PROCESSED_AND_VIRTUAL_OUTPUT: u32 = 0x1 | 0x4;
    const UTF8: u32 = 65001;

    #[repr(C)]
    #[derive(Default)]
    struct ScreenInfo {
        size: [i16; 2],
        cursor: [i16; 2],
        attributes: u16,
        /// Left, top, right, bottom.
        window: [i16; 4],
        maximum: [i16; 2],
    }

    // SAFETY: the standard handles of this process, and pointers to locals that outlive each call.
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetStdHandle(which: u32) -> *mut c_void;
        fn GetConsoleMode(handle: *mut c_void, mode: *mut u32) -> i32;
        fn SetConsoleMode(handle: *mut c_void, mode: u32) -> i32;
        fn GetConsoleScreenBufferInfo(handle: *mut c_void, info: *mut ScreenInfo) -> i32;
        fn GetConsoleCP() -> u32;
        fn SetConsoleCP(page: u32) -> i32;
        fn GetConsoleOutputCP() -> u32;
        fn SetConsoleOutputCP(page: u32) -> i32;
    }

    pub struct Saved {
        input: u32,
        output: u32,
        pages: (u32, u32),
    }

    pub fn raw() -> io::Result<Saved> {
        // SAFETY: as in `raw`.
        unsafe {
            let (stdin, stdout) = (GetStdHandle(STDIN), GetStdHandle(STDOUT));
            let (mut input, mut output) = (0, 0);
            if GetConsoleMode(stdin, &mut input) == 0 || GetConsoleMode(stdout, &mut output) == 0 {
                return Err(io::Error::last_os_error());
            }
            let saved = Saved { input, output, pages: (GetConsoleCP(), GetConsoleOutputCP()) };
            if SetConsoleMode(stdin, input & !PROCESSED_LINE_ECHO | VIRTUAL_TERMINAL_INPUT) == 0
                || SetConsoleMode(stdout, output | PROCESSED_AND_VIRTUAL_OUTPUT) == 0
            {
                let error = io::Error::last_os_error();
                restore(&saved);
                return Err(error);
            }
            SetConsoleCP(UTF8);
            SetConsoleOutputCP(UTF8);
            Ok(saved)
        }
    }

    pub fn restore(saved: &Saved) {
        unsafe {
            SetConsoleMode(GetStdHandle(STDIN), saved.input);
            SetConsoleMode(GetStdHandle(STDOUT), saved.output);
            SetConsoleCP(saved.pages.0);
            SetConsoleOutputCP(saved.pages.1);
        }
    }

    pub fn size() -> Option<(usize, usize)> {
        let mut info = ScreenInfo::default();
        // SAFETY: as in `raw`.
        if unsafe { GetConsoleScreenBufferInfo(GetStdHandle(STDOUT), &mut info) } == 0 {
            return None;
        }
        let [left, top, right, bottom] = info.window;
        Some(((right - left + 1).max(1) as usize, (bottom - top + 1).max(1) as usize))
    }
}

#[cfg(not(windows))]
mod sys {
    use std::io;
    use std::process::{Command, Stdio};

    pub struct Saved(String);

    fn stty(args: &[&str]) -> io::Result<String> {
        let out = Command::new("stty").args(args).stdin(Stdio::inherit()).output()?;
        if !out.status.success() {
            return Err(io::Error::other("stty failed; is this a terminal?"));
        }
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    }

    pub fn raw() -> io::Result<Saved> {
        let saved = Saved(stty(&["-g"])?);
        stty(&["raw", "-echo"])?;
        Ok(saved)
    }

    pub fn restore(saved: &Saved) {
        let _ = stty(&[&saved.0]);
    }

    /// Current limit: starts `stty` for every redraw; ask the kernel with an ioctl if typing ever lags.
    pub fn size() -> Option<(usize, usize)> {
        let text = stty(&["size"]).ok()?;
        let (rows, columns) = text.split_once(' ')?;
        let (columns, rows): (usize, usize) = (columns.parse().ok()?, rows.parse().ok()?);
        (columns > 0 && rows > 0).then_some((columns, rows))
    }
}
