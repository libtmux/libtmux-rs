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

// tmux reserves one byte of sun_path for the terminating NUL.
pub(crate) fn check_socket_path(
    socket: &std::path::Path,
) -> Result<(), crate::ServerConfigurationErrorKind> {
    std::os::unix::net::SocketAddr::from_pathname(socket)
        .map(|_| ())
        .map_err(|_| crate::ServerConfigurationErrorKind::SocketPathTooLong {
            bytes: socket.as_os_str().len(),
        })
}

/// Socket, executable and budgets for one tmux server, before choosing a client.
///
/// A mixed application configures the server once and builds a
/// `libtmux::blocking::Server` with `ServerConfig::blocking` and a
/// `libtmux::tokio::Server` with `ServerConfig::tokio`. Both handles
/// address the same socket with the same defaults, and a key or receipt from
/// one is accepted by the other. A setting left unset keeps the client
/// default: a 30-second request deadline, 32 MiB of stdout and 1 MiB of
/// stderr per command. Building a handle reads filesystem context, including
/// the working directory. It neither starts nor connects to tmux.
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

    /// Use `256` to request tmux's `-2` mode. Omit this setting to let tmux
    /// choose its colour mode. Building with any other value returns
    /// [`ServerConfigurationErrorKind::InvalidColorMode`](crate::ServerConfigurationErrorKind::InvalidColorMode).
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
    use std::path::Path;
    use std::time::Duration;

    #[test]
    fn both_clients_start_with_matching_defaults_and_apply_builder_settings()
    -> Result<(), crate::Error> {
        let socket = "/tmp/libtmux-rs-test/server-config.sock";
        let plain = ServerConfig::at(socket);
        let (blocking, tokio) = (plain.blocking()?, plain.tokio()?);
        assert_eq!(blocking.socket_path(), tokio.socket_path());
        assert_eq!(blocking.default_timeout(), Duration::from_secs(30));
        assert_eq!(tokio.default_timeout(), Duration::from_secs(30));
        assert!(blocking.colors().is_none());
        assert!(tokio.colors().is_none());

        let file = Path::new("/dev/null");
        let tuned = plain
            .default_timeout(Duration::from_secs(7))
            .tmux_executable("tmux-under-test")
            .config_file(file)
            .colors(256);
        let (blocking, tokio) = (tuned.blocking()?, tuned.tokio()?);
        for (timeout, executable, config_file, colors) in [
            (
                blocking.default_timeout(),
                blocking.tmux_executable(),
                blocking.config_file(),
                blocking.colors(),
            ),
            (
                tokio.default_timeout(),
                tokio.tmux_executable(),
                tokio.config_file(),
                tokio.colors(),
            ),
        ] {
            assert_eq!(timeout, Duration::from_secs(7));
            assert_eq!(executable, "tmux-under-test");
            assert_eq!(config_file, Some(file));
            assert_eq!(colors, Some(256));
        }

        let invalid = tuned.colors(16);
        for error in [
            invalid.blocking().expect_err("blocking rejects 16 colours"),
            invalid.tokio().expect_err("Tokio rejects 16 colours"),
        ] {
            assert!(matches!(
                error,
                crate::Error::InvalidServerConfiguration {
                    kind: crate::ServerConfigurationErrorKind::InvalidColorMode,
                    ..
                }
            ));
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

    #[test]
    fn native_clients_reject_overlong_socket_paths_before_launch()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt as _;
        use std::os::unix::net::SocketAddr;

        let mut path = OsString::from("/tmp/libtmux-rs-test/private-");
        let mut last = path.clone();
        while SocketAddr::from_pathname(&path).is_ok() {
            assert!(path.len() < 256, "unexpected Unix socket capacity");
            last.clone_from(&path);
            path.push(OsString::from_vec(vec![0xff]));
        }
        let fitting = ServerConfig::at(&last);
        assert_eq!(fitting.blocking()?.socket_path(), Path::new(&last));
        assert_eq!(fitting.tokio()?.socket_path(), Path::new(&last));
        let long = ServerConfig::at(&path);
        for error in [
            long.blocking().err().ok_or("blocking accepted the path")?,
            long.tokio().err().ok_or("Tokio accepted the path")?,
        ] {
            assert!(matches!(
                error,
                crate::Error::InvalidServerConfiguration {
                    kind: crate::ServerConfigurationErrorKind::SocketPathTooLong { bytes },
                    ..
                } if bytes == path.len()
            ));
            let message = error.to_string();
            assert!(
                message.contains(&format!("{} bytes", path.len())),
                "{message}"
            );
            assert!(!message.contains("private-"), "{message}");
        }
        Ok(())
    }

    #[test]
    fn socket_limits_apply_after_resolving_names_and_relative_paths()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut name = String::new();
        while std::os::unix::net::SocketAddr::from_pathname(format!("{name}x")).is_ok() {
            name.push('x');
        }
        let named = ServerConfig::named(&name);
        let relative = ServerConfig::at(&name);
        let short = ServerConfig::named("x").blocking()?;
        let named_length = short.socket_path().as_os_str().len() - 1 + name.len();
        let relative_length = std::env::current_dir()?.join(&name).as_os_str().len();
        for (config, expected) in [(named, named_length), (relative, relative_length)] {
            for error in [
                config
                    .blocking()
                    .err()
                    .ok_or("blocking accepted the path")?,
                config.tokio().err().ok_or("Tokio accepted the path")?,
            ] {
                assert!(matches!(
                    error,
                    crate::Error::InvalidServerConfiguration {
                        kind: crate::ServerConfigurationErrorKind::SocketPathTooLong { bytes },
                        ..
                    } if bytes == expected
                ));
            }
        }
        Ok(())
    }

    #[cfg(feature = "test-support")]
    mod live {
        use super::ServerConfig;
        use crate::{
            ChannelWait, Command, DispatchLimits, Error, OperationError, OutputLimits, blocking,
            tokio as tokio_client,
        };
        use std::path::Path;
        use std::time::Duration;

        fn limited(socket: &Path, executable: &Path) -> ServerConfig {
            ServerConfig::at(socket)
                .tmux_executable(executable)
                .output_limits(OutputLimits::default().max_stdout_bytes(64))
                .dispatch_limits(
                    DispatchLimits::default()
                        .max_in_flight(1)
                        .acquire_timeout(Some(Duration::ZERO)),
                )
        }

        fn reply() -> Command {
            Command::new("display-message")
                .arg("-p")
                .arg("x".repeat(200))
        }

        fn hold_dispatch(socket: &Path, executable: &Path) -> Command {
            let quote =
                |path: &Path| format!("'{}'", path.to_string_lossy().replace('\'', "'\\''"));
            let tmux = format!("{} -S {}", quote(executable), quote(socket));
            Command::new("run-shell").arg(format!(
                "{tmux} wait-for -S config-entered && exec {tmux} wait-for config-release"
            ))
        }

        fn assert_output_limit(result: &Result<crate::CommandResult, Error>) {
            assert!(
                matches!(
                    result,
                    Err(Error::OutputLimitExceeded {
                        stream: "stdout",
                        limit: 64,
                        ..
                    })
                ) || matches!(result, Err(Error::CoreOperation { source })
                        if matches!(**source, OperationError::OutputLimit { stream: "stdout", limit: 64 })),
                "{result:?}",
            );
        }

        #[test]
        fn blocking_enforces_configured_output_and_dispatch_limits() {
            let guard = blocking::test::TestServer::new().expect("private tmux starts");
            guard.session("keeper").expect("test session exists");
            let owner = guard.server();
            let executable = owner.resolved_tmux_executable().expect("tmux executable");
            let server = limited(guard.socket_path(), &executable)
                .blocking()
                .expect("client builds");
            assert_eq!(
                owner.cmd(reply()).expect("unlimited reply").stdout().len(),
                201
            );
            assert_output_limit(&server.cmd(reply()));

            let command = hold_dispatch(guard.socket_path(), &executable);
            let admission = std::thread::scope(|scope| {
                let holder = scope.spawn(|| server.cmd(command));
                let entered = owner.wait_for_channel(
                    "config-entered",
                    blocking::test::scaled(Duration::from_secs(5)),
                );
                let admission = server.cmd(reply());
                owner
                    .signal_channel("config-release")
                    .expect("release the slot");
                assert!(
                    holder
                        .join()
                        .expect("holder thread")
                        .expect("chain completes")
                        .success()
                );
                assert_eq!(entered.expect("readiness signal"), ChannelWait::Signalled);
                admission
            });
            assert!(
                matches!(admission, Err(Error::Overloaded { in_flight: 1, .. })),
                "{admission:?}"
            );
            server.shutdown().expect("bounded client shuts down");
            guard.shutdown().expect("private tmux stops");
        }

        #[::tokio::test]
        async fn tokio_enforces_configured_output_and_dispatch_limits() {
            let guard = tokio_client::test::TestServer::new()
                .await
                .expect("private tmux starts");
            guard.session("keeper").await.expect("test session exists");
            let owner = guard.server();
            let executable = owner.resolved_tmux_executable().expect("tmux executable");
            let server = limited(guard.socket_path(), &executable)
                .tokio()
                .expect("client builds");
            assert_eq!(
                owner
                    .cmd(reply())
                    .await
                    .expect("unlimited reply")
                    .stdout()
                    .len(),
                201
            );
            assert_output_limit(&server.cmd(reply()).await);

            let command = hold_dispatch(guard.socket_path(), &executable);
            let holder = ::tokio::spawn({
                let server = server.clone();
                async move { server.cmd(command).await }
            });
            let entered = owner
                .wait_for_channel(
                    "config-entered",
                    tokio_client::test::scaled(Duration::from_secs(5)),
                )
                .await;
            let admission = server.cmd(reply()).await;
            owner
                .signal_channel("config-release")
                .await
                .expect("release the slot");
            assert!(
                holder
                    .await
                    .expect("holder task")
                    .expect("chain completes")
                    .success()
            );
            assert_eq!(entered.expect("readiness signal"), ChannelWait::Signalled);
            assert!(
                matches!(admission, Err(Error::Overloaded { in_flight: 1, .. })),
                "{admission:?}"
            );
            server.shutdown().await.expect("bounded client shuts down");
            guard.shutdown().await.expect("private tmux stops");
        }

        #[cfg(feature = "control-mode")]
        #[::tokio::test]
        async fn both_clients_enforce_their_own_control_client_capacity() {
            let guard = tokio_client::test::TestServer::new()
                .await
                .expect("private tmux starts");
            if !guard
                .server()
                .daemon_version()
                .await
                .expect("daemon version")
                .has_behavior(&crate::since::CONTROL_ACQUISITION)
            {
                guard.shutdown().await.expect("private tmux stops");
                return;
            }
            let session = guard.session("keeper").await.expect("test session exists");
            let executable = guard
                .server()
                .resolved_tmux_executable()
                .expect("tmux executable");
            let config = ServerConfig::at(guard.socket_path())
                .tmux_executable(executable)
                .control_client_limits(
                    crate::ControlClientLimits::default()
                        .max_clients(1)
                        .acquire_timeout(Some(Duration::ZERO)),
                );
            let tokio = config.tokio().expect("Tokio client builds");
            let attached = tokio_client::control::ControlMode::attach(&tokio, session.id())
                .await
                .expect("Tokio client admits one connection");
            let id = session.id().clone();
            ::tokio::task::spawn_blocking(move || {
                let blocking = config.blocking().expect("blocking client builds");
                let first = blocking::control::ControlMode::attach(&blocking, &id)
                    .expect("blocking admission is independent of the Tokio connection");
                let error = blocking::control::ControlMode::attach(&blocking, &id)
                    .expect_err("the persistent slot is occupied");
                assert!(
                    matches!(error, Error::CoreOperation { ref source }
                        if matches!(**source, OperationError::Busy { limit: 1 })),
                    "{error:?}",
                );
                first.shutdown().expect("blocking control client closes");
                blocking.shutdown().expect("blocking client shuts down");
            })
            .await
            .expect("blocking control check finishes");
            assert!(matches!(
                tokio_client::control::ControlMode::attach(&tokio, session.id()).await,
                Err(Error::Overloaded { in_flight: 1, .. }),
            ));
            attached
                .shutdown()
                .await
                .expect("Tokio control client closes");
            tokio.shutdown().await.expect("Tokio client shuts down");
            guard.shutdown().await.expect("private tmux stops");
        }
    }
}
