//! SSH tunnels to databases that are only reachable through a jump host.

use super::source::Ssh;
use std::net::{TcpListener, TcpStream};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

pub struct Tunnel {
    child: Child,
    pub port: u16,
}

impl Tunnel {
    pub fn open(ssh: &Ssh, target_host: &str, target_port: u16) -> Result<Tunnel, String> {
        let bin = crate::which::which("ssh")
            .map_err(|_| "SSH tunnel needs the `ssh` command (OpenSSH client)".to_string())?;
        let port = TcpListener::bind(("127.0.0.1", 0))
            .and_then(|l| l.local_addr())
            .map(|a| a.port())
            .map_err(|e| e.to_string())?;
        if ssh.host.starts_with('-') || target_host.starts_with('-') || ssh.user.starts_with('-') {
            return Err("invalid SSH host or user".into());
        }
        let mut cmd = Command::new(bin);
        cmd.args([
            "-N",
            "-o",
            "BatchMode=yes",
            "-o",
            "ExitOnForwardFailure=yes",
            "-o",
            "ServerAliveInterval=30",
            "-p",
            &ssh.port.to_string(),
            "-L",
            &format!("127.0.0.1:{port}:{target_host}:{target_port}"),
        ]);
        if !ssh.key_file.is_empty() {
            cmd.args(["-i", &ssh.key_file]);
        }
        let dest = if ssh.user.is_empty() { ssh.host.clone() } else { format!("{}@{}", ssh.user, ssh.host) };
        cmd.arg("--").arg(dest);
        cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
        let mut child = cmd.spawn().map_err(|e| format!("cannot start ssh: {e}"))?;
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            if TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_millis(200)).is_ok() {
                return Ok(Tunnel { child, port });
            }
            if let Ok(Some(status)) = child.try_wait() {
                let mut err = String::new();
                if let Some(mut e) = child.stderr.take() {
                    use std::io::Read;
                    let _ = e.read_to_string(&mut err);
                }
                return Err(format!("SSH tunnel failed ({status}): {}", err.trim()));
            }
            if Instant::now() > deadline {
                let _ = child.kill();
                return Err("SSH tunnel did not come up within 15 seconds".into());
            }
            std::thread::sleep(Duration::from_millis(150));
        }
    }
}

impl Drop for Tunnel {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
