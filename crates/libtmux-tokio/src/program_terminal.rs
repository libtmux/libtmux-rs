//! Keep the terminal allocated until the last guarded operation settles.

use std::fs::File;
use std::io::{self, IsTerminal as _};
use std::path::Path;

use rustix::fs::{Mode, OFlags, open};

use crate::ServerGeneration;

#[cfg(target_os = "linux")]
pub(crate) fn pin(socket: &Path, generation: ServerGeneration, tty: &Path) -> io::Result<File> {
    use rustix::net::{
        AddressFamily, SocketAddrUnix, SocketFlags, SocketType, connect, socket_with,
    };

    let index = tty
        .strip_prefix("/dev/pts")
        .ok()
        .filter(|name| !name.as_os_str().is_empty())
        .filter(|name| {
            name.as_os_str()
                .as_encoded_bytes()
                .iter()
                .all(u8::is_ascii_digit)
        })
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "invalid tmux terminal path"))?;
    let peer = socket_with(
        AddressFamily::UNIX,
        SocketType::STREAM,
        SocketFlags::CLOEXEC | SocketFlags::NONBLOCK,
        None,
    )?;
    connect(&peer, &SocketAddrUnix::new(socket)?)?;
    let credentials = rustix::net::sockopt::socket_peercred(&peer)?;
    let pid = credentials.pid.as_raw_pid();
    if u32::try_from(pid) != Ok(generation.pid()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "tmux socket peer changed",
        ));
    }
    // The peer's devpts mount can differ from the Rust client's mount.
    let root = std::path::PathBuf::from(format!("/proc/{pid}/root/dev/pts"));
    open_terminal(&root.join(index))
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn pin(_socket: &Path, _generation: ServerGeneration, tty: &Path) -> io::Result<File> {
    if !tty.starts_with("/dev")
        || tty
            .components()
            .any(|part| part == std::path::Component::ParentDir)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid tmux terminal path",
        ));
    }
    open_terminal(tty)
}

fn open_terminal(path: &Path) -> io::Result<File> {
    let descriptor = open(
        path,
        OFlags::RDONLY | OFlags::NOCTTY | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )?;
    let terminal = File::from(descriptor);
    if !terminal.is_terminal() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "tmux path is not a terminal",
        ));
    }
    Ok(terminal)
}
