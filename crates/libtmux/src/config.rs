//! One server configuration that builds either native client.

use std::ffi::OsString;
use std::fmt;
use std::path::PathBuf;
use std::time::Duration;

#[cfg(feature = "control-mode")]
use libtmux_core::ControlClientLimits;
use libtmux_core::{DispatchLimits, OutputLimits};

#[cfg(any(feature = "blocking", feature = "tokio"))]
use crate::Error;

/// Socket, executable and budgets for one tmux server, before choosing a client.
///
/// A mixed application configures the server once and builds a
/// `libtmux::blocking::Server` with `ServerConfig::blocking` and a
/// `libtmux::tokio::Server` with `ServerConfig::tokio`. Both handles
/// address the same socket with the same defaults, and a key or receipt from
/// one is accepted by the other. A setting left unset keeps the client
/// default: a 30-second request deadline, 32 MiB of stdout and 1 MiB of
/// stderr per command. Building a handle performs no I/O.
///
/// # Examples
///
/// ```
/// use libtmux::ServerConfig;
/// use std::time::Duration;
///
/// let config = ServerConfig::at("/tmp/libtmux-rs-dev/config-example.sock")
///     .default_timeout(Duration::from_secs(10));
/// # #[cfg(feature = "blocking")]
/// let server = config.blocking()?;
/// # #[cfg(feature = "blocking")]
/// assert_eq!(server.default_timeout(), Duration::from_secs(10));
/// # Ok::<(), libtmux::Error>(())
/// ```
#[derive(Clone)]
#[must_use = "a configuration has no effect until a client is built from it"]
pub struct ServerConfig {
    socket: Socket,
    config_file: Option<PathBuf>,
    colors: Option<u16>,
    executable: Option<OsString>,
    timeout: Option<Duration>,
    output_limits: Option<OutputLimits>,
    dispatch_limits: Option<DispatchLimits>,
    #[cfg(feature = "control-mode")]
    control_client_limits: Option<ControlClientLimits>,
}

#[derive(Clone)]
enum Socket {
    Path(PathBuf),
    Name(OsString),
}

// Redacted like the builders': a configuration holds the socket and config
// paths, and printing one while debugging should not put either into a log.
impl fmt::Debug for ServerConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ServerConfig")
            .field("socket", &"<redacted>")
            .field(
                "config_file",
                &self.config_file.as_ref().map(|_| "<redacted>"),
            )
            .field("colors", &self.colors)
            .field("timeout", &self.timeout)
            .field("output_limits", &self.output_limits)
            .field("dispatch_limits", &self.dispatch_limits)
            .finish_non_exhaustive()
    }
}

impl ServerConfig {
    /// Configure the server listening on a socket path, passed to tmux as `-S`.
    ///
    /// A relative path is joined to the working directory captured when each
    /// client is built, as the builders' `socket_path` describes.
    pub fn at(socket: impl Into<PathBuf>) -> Self {
        Self::with_socket(Socket::Path(socket.into()))
    }

    /// Configure the server on a named socket, passed to tmux as `-L`.
    pub fn named(name: impl Into<OsString>) -> Self {
        Self::with_socket(Socket::Name(name.into()))
    }

    fn with_socket(socket: Socket) -> Self {
        Self {
            socket,
            config_file: None,
            colors: None,
            executable: None,
            timeout: None,
            output_limits: None,
            dispatch_limits: None,
            #[cfg(feature = "control-mode")]
            control_client_limits: None,
        }
    }

    /// Pass a configuration file to a server that tmux starts, as `-f`.
    pub fn config_file(mut self, path: impl Into<PathBuf>) -> Self {
        self.config_file = Some(path.into());
        self
    }

    /// Force tmux's color mode, as `-2` or `-T`.
    pub const fn colors(mut self, colors: u16) -> Self {
        self.colors = Some(colors);
        self
    }

    /// Select the tmux executable without checking that it exists yet.
    pub fn tmux_executable(mut self, executable: impl Into<OsString>) -> Self {
        self.executable = Some(executable.into());
        self
    }

    /// Set the deadline for each request, including waiting for capacity.
    pub const fn default_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = Some(timeout);
        self
    }

    /// Bound how many bytes one command may read from tmux.
    pub const fn output_limits(mut self, limits: OutputLimits) -> Self {
        self.output_limits = Some(limits);
        self
    }

    /// Bound how many commands each built client may run at once.
    ///
    /// Each client counts its own dispatches; two handles built from one
    /// configuration do not share capacity.
    pub const fn dispatch_limits(mut self, limits: DispatchLimits) -> Self {
        self.dispatch_limits = Some(limits);
        self
    }

    /// Bound how many control-mode clients each built client may keep attached.
    #[cfg(feature = "control-mode")]
    pub const fn control_client_limits(mut self, limits: ControlClientLimits) -> Self {
        self.control_client_limits = Some(limits);
        self
    }

    /// Build a native blocking client for this server.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidServerConfiguration`] for an invalid selector,
    /// path, color or working directory, as
    /// [`blocking::ServerBuilder::build`](crate::blocking::ServerBuilder::build)
    /// does.
    #[cfg(feature = "blocking")]
    pub fn blocking(&self) -> Result<crate::blocking::Server, Error> {
        let mut builder = crate::blocking::Server::builder();
        builder = match &self.socket {
            Socket::Path(path) => builder.socket_path(path.clone()),
            Socket::Name(name) => builder.socket_name(name.clone()),
        };
        if let Some(path) = &self.config_file {
            builder = builder.config_file(path.clone());
        }
        if let Some(colors) = self.colors {
            builder = builder.colors(colors);
        }
        if let Some(executable) = &self.executable {
            builder = builder.tmux_executable(executable.clone());
        }
        if let Some(timeout) = self.timeout {
            builder = builder.default_timeout(timeout);
        }
        if let Some(limits) = self.output_limits {
            builder = builder.output_limits(limits);
        }
        if let Some(limits) = self.dispatch_limits {
            builder = builder.dispatch_limits(limits);
        }
        #[cfg(feature = "control-mode")]
        if let Some(limits) = self.control_client_limits {
            builder = builder.control_client_limits(limits);
        }
        builder.build()
    }

    /// Build a native Tokio client for this server.
    ///
    /// Building spawns nothing, so it needs no runtime; requests on the
    /// handle run on the caller's Tokio runtime.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidServerConfiguration`] for an invalid selector,
    /// path, color or working directory, as
    /// [`tokio::ServerBuilder::build`](crate::tokio::ServerBuilder::build)
    /// does.
    #[cfg(feature = "tokio")]
    pub fn tokio(&self) -> Result<crate::tokio::Server, Error> {
        let mut builder = crate::tokio::Server::builder();
        builder = match &self.socket {
            Socket::Path(path) => builder.socket_path(path.clone()),
            Socket::Name(name) => builder.socket_name(name.clone()),
        };
        if let Some(path) = &self.config_file {
            builder = builder.config_file(path.clone());
        }
        if let Some(colors) = self.colors {
            builder = builder.colors(colors);
        }
        if let Some(executable) = &self.executable {
            builder = builder.tmux_executable(executable.clone());
        }
        if let Some(timeout) = self.timeout {
            builder = builder.default_timeout(timeout);
        }
        if let Some(limits) = self.output_limits {
            builder = builder.output_limits(limits);
        }
        if let Some(limits) = self.dispatch_limits {
            builder = builder.dispatch_limits(limits);
        }
        #[cfg(feature = "control-mode")]
        if let Some(limits) = self.control_client_limits {
            builder = builder.control_client_limits(limits);
        }
        builder.build()
    }
}

#[cfg(all(test, feature = "blocking", feature = "tokio"))]
mod tests {
    use super::ServerConfig;
    use crate::OutputLimits;
    use std::time::Duration;

    #[test]
    fn both_clients_receive_every_setting_and_the_same_defaults() -> Result<(), crate::Error> {
        let socket = "/tmp/libtmux-rs-test/server-config.sock";
        let plain = ServerConfig::at(socket);
        let (blocking, tokio) = (plain.blocking()?, plain.tokio()?);
        assert_eq!(blocking.socket_path(), tokio.socket_path());
        assert_eq!(blocking.default_timeout(), Duration::from_secs(30));
        assert_eq!(tokio.default_timeout(), Duration::from_secs(30));

        let tuned = plain
            .default_timeout(Duration::from_secs(7))
            .tmux_executable("tmux-under-test")
            .output_limits(OutputLimits::default().max_stdout_bytes(4096));
        let (blocking, tokio) = (tuned.blocking()?, tuned.tokio()?);
        for (timeout, executable) in [
            (blocking.default_timeout(), blocking.tmux_executable()),
            (tokio.default_timeout(), tokio.tmux_executable()),
        ] {
            assert_eq!(timeout, Duration::from_secs(7));
            assert_eq!(executable, "tmux-under-test");
        }
        Ok(())
    }

    #[test]
    fn a_relative_socket_resolves_to_the_same_absolute_path() -> Result<(), crate::Error> {
        let config = ServerConfig::at("relative.sock");
        let (blocking, tokio) = (config.blocking()?, config.tokio()?);
        assert!(blocking.socket_path().is_absolute());
        assert_eq!(blocking.socket_path(), tokio.socket_path());
        Ok(())
    }
}
