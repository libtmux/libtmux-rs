use std::fmt;
use std::path::{Path, PathBuf};

/// The stage at which a private tmux server failed.
///
/// # Examples
///
/// ```
/// use libtmux::TemporaryServerErrorKind;
///
/// let kind = TemporaryServerErrorKind::SocketPathTooLong;
/// assert_ne!(kind, TemporaryServerErrorKind::DaemonExited);
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum TemporaryServerErrorKind {
    /// The private directory or configuration file could not be prepared.
    FilesystemSetupFailed,
    /// The generated Unix socket path cannot carry tmux's C-string terminator.
    SocketPathTooLong,
    /// The configured tmux executable was not found.
    ExecutableNotFound,
    /// Starting the foreground tmux daemon failed.
    DaemonSpawnFailed,
    /// The foreground daemon exited before readiness completed.
    DaemonExited,
    /// The readiness probe could not be issued or returned malformed output.
    ReadinessProbeFailed,
    /// The daemon reported a different PID than the retained child.
    DaemonPidMismatch,
    /// Startup did not become ready before the configured deadline.
    StartupTimedOut,
    /// Startup rollback or shutdown could not terminate or wait for the daemon,
    /// close the client executor, or complete its blocking lifecycle waiter.
    ShutdownFailed,
    /// Fixed-entry removal or owned-directory removal could not be proved.
    CleanupFailed,
}

/// An error from starting or stopping a private tmux server.
///
/// Formatting omits paths. Use [`Self::retained_directory`] to inspect
/// the original location when cleanup could not remove it.
///
/// If rollback also fails, [`kind`](Self::kind) describes the last failure.
/// [`std::error::Error::source`] retains the earlier error.
///
/// # Examples
///
/// ```no_run
/// use libtmux::{TemporaryServerError, TemporaryServerErrorKind};
///
/// fn shorten_path(error: &TemporaryServerError) -> bool {
///     error.kind() == TemporaryServerErrorKind::SocketPathTooLong
/// }
/// ```
pub struct TemporaryServerError {
    kind: TemporaryServerErrorKind,
    stage: Option<String>,
    source: Option<Box<Self>>,
    retained: Option<PathBuf>,
}

impl TemporaryServerError {
    pub(crate) fn configuration(error: &crate::Error) -> Self {
        match error {
            crate::Error::InvalidServerConfiguration {
                kind: crate::ServerConfigurationErrorKind::SocketPathTooLong { .. },
                ..
            } => Self::new(TemporaryServerErrorKind::SocketPathTooLong),
            _ => Self::new(TemporaryServerErrorKind::FilesystemSetupFailed),
        }
    }

    pub(crate) const fn new(kind: TemporaryServerErrorKind) -> Self {
        Self {
            kind,
            stage: None,
            source: None,
            retained: None,
        }
    }

    /// Record which step failed, where the kind alone is ambiguous.
    pub(crate) fn at(kind: TemporaryServerErrorKind, stage: impl Into<String>) -> Self {
        Self {
            kind,
            stage: Some(stage.into()),
            source: None,
            retained: None,
        }
    }

    pub(crate) fn retained_at(mut self, socket: &Path) -> Self {
        self.retained = socket.parent().map(Path::to_owned);
        self
    }

    /// Original private directory if cleanup could not confirm its removal.
    ///
    /// Another process may have moved or replaced the directory or socket.
    /// Check its contents before removing anything.
    #[must_use]
    pub fn retained_directory(&self) -> Option<&Path> {
        self.retained.as_deref()
    }

    pub(crate) fn after_cleanup(self, cleanup: Result<(), Self>) -> Self {
        match cleanup {
            Ok(()) => self,
            Err(mut error) => {
                error.source = Some(Box::new(self));
                error
            }
        }
    }

    /// Which step produced this, when the kind alone does not say.
    #[must_use]
    pub fn stage(&self) -> Option<&str> {
        self.stage.as_deref()
    }

    /// Return the stable category for this failure.
    #[must_use]
    pub const fn kind(&self) -> TemporaryServerErrorKind {
        self.kind
    }
}

impl fmt::Debug for TemporaryServerError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TemporaryServerError")
            .field("kind", &self.kind)
            .field("stage", &self.stage)
            .field("source", &self.source)
            .finish_non_exhaustive()
    }
}

impl fmt::Display for TemporaryServerError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self.kind {
            TemporaryServerErrorKind::FilesystemSetupFailed => {
                "temporary server filesystem setup failed"
            }
            TemporaryServerErrorKind::SocketPathTooLong => {
                "temporary server socket path is too long"
            }
            TemporaryServerErrorKind::ExecutableNotFound => {
                "temporary server executable was not found"
            }
            TemporaryServerErrorKind::DaemonSpawnFailed => "temporary server daemon spawn failed",
            TemporaryServerErrorKind::DaemonExited => {
                "temporary server daemon exited during startup"
            }
            TemporaryServerErrorKind::ReadinessProbeFailed => {
                "temporary server readiness probe failed"
            }
            TemporaryServerErrorKind::DaemonPidMismatch => {
                "temporary server daemon PID did not match"
            }
            TemporaryServerErrorKind::StartupTimedOut => "temporary server startup timed out",
            TemporaryServerErrorKind::ShutdownFailed => "temporary server shutdown failed",
            TemporaryServerErrorKind::CleanupFailed => "temporary server cleanup failed",
        })
    }
}

impl std::error::Error for TemporaryServerError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.source
            .as_deref()
            .map(|source| source as &dyn std::error::Error)
    }
}
