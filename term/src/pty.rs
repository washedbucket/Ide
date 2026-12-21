//! Pseudo-terminals for the integrated terminal, with the default shell of the system.

use portable_pty::{CommandBuilder, MasterPty, PtySize, native_pty_system};
use std::io::{Read, Write};
use std::path::Path;

pub struct Pty {
    master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
    child: Box<dyn portable_pty::Child + Send + Sync>,
}

fn default_shell() -> String {
    if cfg!(windows) {
        std::env::var("COMSPEC").unwrap_or_else(|_| "powershell.exe".into())
    } else {
        std::env::var("SHELL").unwrap_or_else(|_| {
            if cfg!(any(target_os = "freebsd", target_os = "openbsd", target_os = "netbsd", target_os = "dragonfly")) {
                "/bin/sh"
            } else {
                "/bin/bash"
            }
            .into()
        })
    }
}

impl Pty {
    #[allow(clippy::too_many_arguments)]
    pub fn open(
        cwd: &Path,
        cols: u16,
        rows: u16,
        shell: Option<String>,
        args: &[String],
        env: &[(String, String)],
        on_data: impl Fn(String) + Send + 'static,
        on_exit: impl FnOnce() + Send + 'static,
    ) -> Result<Pty, String> {
        let pair = native_pty_system()
            .openpty(PtySize { rows: rows.max(2), cols: cols.max(2), pixel_width: 0, pixel_height: 0 })
            .map_err(|e| e.to_string())?;
        let mut cmd = CommandBuilder::new(shell.unwrap_or_else(default_shell));
        cmd.args(args);
        cmd.cwd(cwd);
        for (k, _) in std::env::vars() {
            if crate::process::is_secret(&k) {
                cmd.env_remove(&k);
            }
        }
        for (k, v) in env {
            cmd.env(k, v);
        }
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        cmd.env("TERM_PROGRAM", "Cascade IDE");
        let child = pair.slave.spawn_command(cmd).map_err(|e| e.to_string())?;
        drop(pair.slave);
        let mut reader = pair.master.try_clone_reader().map_err(|e| e.to_string())?;
        let writer = pair.master.take_writer().map_err(|e| e.to_string())?;
        std::thread::spawn(move || {
            let mut buf = [0u8; 16384];
            let mut pending: Vec<u8> = Vec::new();
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        pending.extend_from_slice(&buf[..n]);
                        let valid = match std::str::from_utf8(&pending) {
                            Ok(_) => pending.len(),
                            Err(e) if e.error_len().is_none() => e.valid_up_to(),
                            Err(e) => e.valid_up_to() + e.error_len().unwrap_or(1),
                        };
                        let chunk: Vec<u8> = pending.drain(..valid).collect();
                        on_data(String::from_utf8_lossy(&chunk).into_owned());
                    }
                }
            }
            on_exit();
        });
        Ok(Pty { master: pair.master, writer, child })
    }

    pub fn write(&mut self, data: &str) -> Result<(), String> {
        self.writer.write_all(data.as_bytes()).and_then(|_| self.writer.flush()).map_err(|e| e.to_string())
    }

    pub fn resize(&self, cols: u16, rows: u16) -> Result<(), String> {
        self.master
            .resize(PtySize { rows: rows.max(2), cols: cols.max(2), pixel_width: 0, pixel_height: 0 })
            .map_err(|e| e.to_string())
    }

    pub fn kill(&mut self) {
        let _ = self.child.kill();
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;
    use std::time::{Duration, Instant};

    #[test]
    fn runs_a_real_shell() {
        let (tx, rx) = channel();
        let mut pty = Pty::open(
            Path::new("/tmp"),
            80,
            24,
            Some("/bin/sh".into()),
            &[],
            &[],
            move |s| {
                let _ = tx.send(s);
            },
            || {},
        )
        .unwrap();
        pty.write("echo cascade-ide-$((40+2))\n").unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut all = String::new();
        while Instant::now() < deadline && !all.contains("cascade-ide-42") {
            if let Ok(s) = rx.recv_timeout(Duration::from_millis(100)) {
                all.push_str(&s);
            }
        }
        pty.kill();
        assert!(all.contains("cascade-ide-42"), "{all}");
    }
}
