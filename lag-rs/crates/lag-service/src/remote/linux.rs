//! `remote.rs` on Linux: a datagram socket next to what else lives as long as the login.
use std::{io, os::unix::net::UnixDatagram, path::PathBuf};

fn socket() -> io::Result<PathBuf> {
    crate::system::runtime_dir().map(|d| d.join("lag.sock")).ok_or_else(|| io::ErrorKind::NotFound.into())
}
pub(super) fn send(command: &str) -> io::Result<()> {
    let socket_of_lag = socket()?;
    let socket = UnixDatagram::unbound()?;
    socket.set_nonblocking(true)?;
    socket.send_to(command.as_bytes(), socket_of_lag).map(|_| ())
}
pub(super) fn listen(heard: impl Fn(&'static str) + Send + 'static) -> io::Result<()> {
    let path = socket()?;
    // left by a Lag that is gone
    let _ = std::fs::remove_file(&path);
    let socket = UnixDatagram::bind(&path)?;
    std::thread::spawn(move || {
        let mut buffer = [0; 32];
        while let Ok(n) = socket.recv(&mut buffer) {
            if let Some(command) = std::str::from_utf8(&buffer[..n]).ok().and_then(super::known) {
                heard(command);
            }
        }
    });
    Ok(())
}
