use std::fmt;
use std::path::{Path, PathBuf};

/// The stage at which a private tmux server failed.
///
/// # Examples
///
/// ```
/// use libtmux_core::TemporaryServerErrorKind;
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

struct TemporaryServerErrorDetail {
    stage: Option<String>,
    source: Option<Box<TemporaryServerError>>,
    retained: Option<PathBuf>,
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
/// use libtmux_core::{TemporaryServerError, TemporaryServerErrorKind};
///
/// fn shorten_path(error: &TemporaryServerError) -> bool {
///     error.kind() == TemporaryServerErrorKind::SocketPathTooLong
/// }
/// ```
pub struct TemporaryServerError {
    kind: TemporaryServerErrorKind,
    detail: Option<Box<TemporaryServerErrorDetail>>,
}

impl TemporaryServerError {
    #[doc(hidden)]
    #[must_use]
    pub const fn configuration(error: &crate::driver::Error) -> Self {
        match error {
            crate::driver::Error::InvalidServerConfiguration {
                kind: crate::driver::ServerConfigurationErrorKind::SocketPathTooLong { .. },
                ..
            } => Self::new(TemporaryServerErrorKind::SocketPathTooLong),
            _ => Self::new(TemporaryServerErrorKind::FilesystemSetupFailed),
        }
    }

    #[doc(hidden)]
    #[must_use]
    pub const fn new(kind: TemporaryServerErrorKind) -> Self {
        Self { kind, detail: None }
    }

    /// Record which step failed, where the kind alone is ambiguous.
    #[doc(hidden)]
    #[must_use]
    pub fn at(kind: TemporaryServerErrorKind, stage: impl Into<String>) -> Self {
        Self {
            kind,
            detail: Some(Box::new(TemporaryServerErrorDetail {
                stage: Some(stage.into()),
                source: None,
                retained: None,
            })),
        }
    }

    #[doc(hidden)]
    #[must_use]
    pub fn retained_at(mut self, socket: &Path) -> Self {
        if let Some(retained) = socket.parent().map(Path::to_owned) {
            self.detail_mut().retained = Some(retained);
        }
        self
    }

    fn detail_mut(&mut self) -> &mut TemporaryServerErrorDetail {
        self.detail.get_or_insert_with(|| {
            Box::new(TemporaryServerErrorDetail {
                stage: None,
                source: None,
                retained: None,
            })
        })
    }

    /// Original private directory if cleanup could not confirm its removal.
    ///
    /// Another process may have moved or replaced the directory or socket.
    /// Check its contents before removing anything.
    #[must_use]
    pub fn retained_directory(&self) -> Option<&Path> {
        self.detail.as_deref()?.retained.as_deref()
    }

    #[doc(hidden)]
    #[must_use]
    pub fn after_cleanup(self, cleanup: Result<(), Self>) -> Self {
        match cleanup {
            Ok(()) => self,
            Err(mut error) => {
                error.detail_mut().source = Some(Box::new(self));
                error
            }
        }
    }

    /// Which step produced this, when the kind alone does not say.
    #[must_use]
    pub fn stage(&self) -> Option<&str> {
        self.detail.as_deref()?.stage.as_deref()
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
            .field("stage", &self.stage())
            .field(
                "source",
                &self
                    .detail
                    .as_deref()
                    .and_then(|detail| detail.source.as_ref()),
            )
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
        self.detail
            .as_deref()?
            .source
            .as_deref()
            .map(|source| source as &dyn std::error::Error)
    }
}
