//! Own a foreground daemon on a fresh temporary socket.

use std::io;
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::net::{SocketAddr, UnixStream};
use std::os::unix::process::CommandExt as _;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, kill_process};
use tempfile::TempDir;

use super::Server;
use crate::Error;

const POLL_INTERVAL: Duration = Duration::from_millis(10);

/// A private foreground tmux daemon and its client handle.
///
/// Use [`Server::private`] to start an empty daemon on an OS temporary socket
/// with an empty tmux configuration. Dropping this owner waits for the
/// daemon to exit before removing its directory. Call [`Self::shutdown`]
/// to receive cleanup errors.
///
/// # Examples
///
/// ```
/// use libtmux_tokio::Server;
/// # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
/// # runtime.block_on(async {
/// let private = Server::private().await?;
/// let receipt = private.server().new_session("playground").await?;
/// assert!(private.server().inspect_session(&receipt).await.is_ok());
/// private.shutdown().await?;
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// # })?;
/// # Ok::<_, Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug)]
#[must_use = "keep the owner alive while using its private tmux server"]
pub struct PrivateServer {
    server: Server,
    daemon: Foreground,
}

impl Server {
    /// Start an empty foreground tmux daemon on a new private socket.
    ///
    /// The owner uses the system temporary directory. The daemon stays
    /// available when the last session closes.
    ///
    /// # Errors
    ///
    /// Returns filesystem, launch or daemon qualification failures.
    ///
    /// # Cancel safety
    ///
    /// A startup task already on the blocking pool continues after this
    /// future is dropped. Its discarded result reaps the daemon and removes
    /// the socket directory. Dropping the future during daemon qualification
    /// can wait for that cleanup on the calling thread. A retry starts a
    /// separate daemon.
    pub async fn private() -> Result<PrivateServer, Error> {
        let (server, daemon) = crate::private_runtime::run(start).await?;
        match bind_daemon(&server, daemon.child.id()).await {
            Ok(server) => Ok(PrivateServer { server, daemon }),
            Err(error) => {
                let cleanup = crate::private_runtime::run(move || daemon.shutdown()).await;
                Error::after_cleanup(Err(error), cleanup)
            }
        }
    }
}

impl PrivateServer {
    /// Borrow the client bound to this daemon.
    #[must_use]
    pub const fn server(&self) -> &Server {
        &self.server
    }

    /// Close the client, reap the daemon and remove its temporary directory.
    ///
    /// # Errors
    ///
    /// Returns client shutdown and daemon or directory cleanup failures.
    ///
    /// # Cancel safety
    ///
    /// Dropping the future still cleans up the daemon. Before cleanup
    /// reaches the blocking pool, dropping the future can wait for the daemon
    /// to exit on the calling thread.
    pub async fn shutdown(self) -> Result<(), Error> {
        let client = self.server.shutdown().await;
        let daemon = self.daemon;
        let cleanup = crate::private_runtime::run(move || daemon.shutdown()).await;
        Error::after_cleanup(client, cleanup)
    }
}

async fn bind_daemon(server: &Server, pid: u32) -> Result<Server, Error> {
    let generation = server.generation().await?;
    if generation.pid() != pid {
        return Err(private_io(
            "qualify",
            io::Error::other("the socket answered from a different daemon"),
        ));
    }
    server.bound_to(generation)
}

fn start() -> Result<(Server, Foreground), Error> {
    let directory = tempfile::Builder::new()
        .prefix("libtmux-")
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .map_err(|source| private_io("create a directory for", source))?;
    let socket = directory.path().join("s");
    SocketAddr::from_pathname(&socket)
        .map_err(|source| private_io("name the socket for", source))?;
    let server = Server::builder()
        .socket_path(&socket)
        .config_file("/dev/null")
        .build()?;
    let executable = server.resolved_tmux_executable().ok_or_else(|| {
        private_io(
            "start",
            io::Error::new(io::ErrorKind::NotFound, "tmux executable"),
        )
    })?;
    let child = Command::new(executable)
        .args(["-D", "-f", "/dev/null", "-S"])
        .arg(&socket)
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map_err(|source| private_io("start", source))?;
    let mut process = Foreground {
        child,
        directory: Some(directory),
    };
    let readiness = process
        .wait_for_socket(&socket, server.default_timeout())
        .map_err(|source| private_io("connect to", source));
    if let Err(error) = readiness {
        return Error::after_cleanup(Err(error), process.shutdown());
    }

    Ok((server, process))
}

#[derive(Debug)]
struct Foreground {
    child: Child,
    directory: Option<TempDir>,
}

impl Foreground {
    fn shutdown(mut self) -> Result<(), Error> {
        self.finish()
            .map_err(|source| private_io("clean up", source))
    }

    fn wait_for_socket(&mut self, socket: &Path, timeout: Duration) -> io::Result<()> {
        let start = Instant::now();
        loop {
            if let Some(status) = self.child.try_wait()? {
                return Err(io::Error::other(format!(
                    "foreground tmux exited with {status}"
                )));
            }
            match UnixStream::connect(socket) {
                Ok(_) => return Ok(()),
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
                    ) => {}
                Err(error) => return Err(error),
            }
            if start.elapsed() >= timeout {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "foreground tmux did not open its socket",
                ));
            }
            thread::sleep(POLL_INTERVAL.min(timeout.saturating_sub(start.elapsed())));
        }
    }

    fn finish(&mut self) -> io::Result<()> {
        if self.child.try_wait()?.is_none() {
            if signal_daemon(self.child.id()).is_ok() {
                let start = Instant::now();
                while start.elapsed() < libtmux_core::supervision::CLEANUP_ALLOWANCE {
                    if self.child.try_wait()?.is_some() {
                        break;
                    }
                    thread::sleep(POLL_INTERVAL);
                }
            }
            if self.child.try_wait()?.is_none() {
                self.child.kill()?;
                self.child.wait()?;
            }
        }
        self.directory.take().map_or(Ok(()), TempDir::close)
    }
}

impl Drop for Foreground {
    fn drop(&mut self) {
        if self.directory.is_some() && self.finish().is_err() {
            if let Some(directory) = self.directory.take() {
                let _ = directory.keep();
            }
        }
    }
}

fn signal_daemon(raw_pid: u32) -> io::Result<()> {
    let pid = i32::try_from(raw_pid)
        .ok()
        .and_then(Pid::from_raw)
        .ok_or_else(|| io::Error::other("private tmux PID is out of range"))?;
    match kill_process(pid, Signal::TERM) {
        Ok(()) | Err(rustix::io::Errno::SRCH) => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn private_io(operation: &'static str, source: io::Error) -> Error {
    libtmux_core::Error::PrivateServerIo { operation, source }.into()
}
