//! Pure-Rust `systemd` notification client (`READY=1`, `WATCHDOG=1`, `STATUS=...`).
//!
//! Speaks directly to `$NOTIFY_SOCKET` over a Unix datagram socket — zero `libsystemd`
//! C dependency so `coucou-device` cross-compiles cleanly as a static Linux binary.

#[cfg(unix)]
use std::os::unix::net::UnixDatagram;

/// Sends a raw `systemd` notification state string (e.g. `"READY=1\nSTATUS=Running"`)
/// to `socket_path`. Returns `Ok(true)` if sent, `Ok(false)` if no socket was configured.
pub fn send_to_socket(socket_path: Option<&str>, state: &str) -> std::io::Result<bool> {
    let Some(path) = socket_path.filter(|s| !s.is_empty()) else {
        return Ok(false);
    };
    #[cfg(unix)]
    {
        let sock = UnixDatagram::unbound()?;
        sock.send_to(state.as_bytes(), path)?;
        Ok(true)
    }
    #[cfg(not(unix))]
    {
        let _ = (path, state);
        Ok(false)
    }
}

/// Sends a notification to `$NOTIFY_SOCKET` if running under `systemd`.
pub fn notify(state: &str) -> bool {
    let socket = std::env::var("NOTIFY_SOCKET").ok();
    send_to_socket(socket.as_deref(), state).unwrap_or(false)
}

pub fn notify_ready(status: &str) -> bool {
    notify(&format!("READY=1\nSTATUS={status}"))
}

pub fn notify_watchdog() -> bool {
    notify("WATCHDOG=1")
}

pub fn notify_stopping() -> bool {
    notify("STOPPING=1")
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn sd_notify_delivers_exact_datagram_over_unix_socket() -> std::io::Result<()> {
        let dir = TempDir::new()?;
        let sock_path = dir.path().join("notify.sock");
        let server = UnixDatagram::bind(&sock_path)?;

        let sent = send_to_socket(sock_path.to_str(), "READY=1\nSTATUS=Coucou online")?;
        assert!(sent);

        let mut buf = [0u8; 128];
        let (n, _) = server.recv_from(&mut buf)?;
        assert_eq!(&buf[..n], b"READY=1\nSTATUS=Coucou online");
        Ok(())
    }
}
