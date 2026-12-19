use std::fmt;

use crate::{CreatedPane, CreatedSession, CreatedWindow, CreationReceipt, PaneId};

/// The tmux operation identified by a failed native-driver reply.
///
/// # Examples
///
/// ```
/// use libtmux_core::CommandKind;
///
/// assert_eq!(CommandKind::NewSession.to_string(), "new-session");
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum CommandKind {
    /// Create a detached session and its first window and pane.
    NewSession,
    /// Create a window in an observed session.
    NewWindow,
    /// Split an observed window or pane.
    SplitPane,
    /// Kill a window bound to a creation receipt.
    KillWindow,
    /// Kill a pane bound to a creation receipt.
    KillPane,
    /// Observe the current daemon PID and start time.
    ServerGeneration,
    /// List observed sessions.
    ListSessions,
    /// List observed windows across all sessions.
    ListWindows,
    /// List attached clients.
    ListClients,
    /// Observe an exact pane's generation and identity.
    ListPanes,
    /// Capture bytes from a generation-checked pane.
    CapturePane,
    /// Kill the session bound to a creation receipt.
    KillSession,
    /// Remove one observed session placement of a window.
    UnlinkWindow,
}

impl fmt::Display for CommandKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::NewSession => "new-session",
            Self::NewWindow => "new-window",
            Self::SplitPane => "split-window",
            Self::KillWindow => "kill-window",
            Self::KillPane => "kill-pane",
            Self::ServerGeneration => "server generation",
            Self::ListSessions => "list-sessions",
            Self::ListWindows => "list-windows",
            Self::ListClients => "list-clients",
            Self::ListPanes => "list-panes",
            Self::CapturePane => "capture-pane",
            Self::KillSession => "kill-session",
            Self::UnlinkWindow => "unlink-window",
        })
    }
}

/// Evidence about the requested operation before a caller considers replay.
///
/// Owner-configured tmux hooks can have additional effects. `Created` requires
/// a verified identity receipt, even when a later step failed. A submitted
/// creation without that receipt remains `Unknown`.
///
/// # Examples
///
/// ```
/// use libtmux_core::{Effect, Error};
///
/// assert_eq!(Error::BeforeSpawn.effect(), Effect::NotSubmitted);
/// assert_eq!(Error::Deadline.effect(), Effect::Unknown);
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum Effect {
    /// The request was not submitted, so retrying cannot repeat it.
    NotSubmitted,
    /// The requested operation only observed state.
    Observation,
    /// A verified identity receipt acknowledges creation; replay may duplicate it.
    Created,
    /// A submitted mutation may or may not have taken effect.
    Unknown,
}

impl Effect {
    /// Stable spelling for machine-readable error reports.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NotSubmitted => "not_submitted",
            Self::Observation => "observation",
            Self::Created => "created",
            Self::Unknown => "unknown",
        }
    }
}

/// A rejected request or a failure with classified evidence about its effects.
///
/// Receipt and diagnostic payload bytes are never included in decoding errors.
/// A typed creation receipt can survive a deadline or loss of later output.
///
/// # Examples
///
/// ```
/// use libtmux_core::{Effect, Error};
///
/// let failure = Error::CancelledBeforeSpawn;
/// assert_eq!(failure.effect(), Effect::NotSubmitted);
/// ```
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// All subprocess slots are occupied; the request was not submitted.
    Busy {
        /// The configured subprocess limit.
        limit: usize,
    },
    /// A snapshot listing returned an invalid row. The error carries only coordinates.
    SnapshotRow(crate::formats::FormatCodecError),
    /// The server handle has stopped accepting new requests.
    Closed,
    /// Child cleanup failed while shutting down.
    Shutdown(String),
    /// The requested duration exceeds the range of the monotonic clock.
    InvalidRequestTimeout,
    /// The requested name cannot be matched and created literally on every release.
    InvalidSessionName,
    /// An operand of the nested creation command contains a NUL byte.
    InvalidSessionOperand,
    /// The request deadline elapsed before a process could start.
    BeforeSpawn,
    /// The caller cancelled before a process could start.
    CancelledBeforeSpawn,
    /// The version policy refused one-shot control framing before dispatch.
    UnsupportedVersion,
    /// A version report or feature check refused dispatch with its exact cause.
    Version(Box<crate::VersionError>),
    /// A qualification probe failed before the requested operation was submitted.
    VersionProbeFailed {
        /// The probe client exit status, if one was observed.
        status: Option<i32>,
        /// The diagnostic byte count, without its contents.
        diagnostic_len: usize,
        /// Whether the probe completed after the request deadline.
        late: bool,
    },
    /// Preflight failed before the requested operation was submitted.
    AdmissionFailed {
        /// The original preflight failure, including cleanup evidence.
        source: Box<Error>,
    },
    /// The deadline elapsed after dispatch; a mutation may have run.
    Deadline,
    /// The creation reply arrived after the request deadline.
    LateCreation {
        /// Object identities, when the receipt was readable.
        receipt: Option<Box<CreationReceipt>>,
    },
    /// A creation frame preceded a failed hook, client exit or trailing frame.
    CreationFollowup {
        /// Object identities, when the receipt was readable.
        receipt: Option<Box<CreationReceipt>>,
        /// The client exit status, if one was observed.
        status: Option<i32>,
        /// Whether completion was observed after the deadline.
        late: bool,
    },
    /// A complete creation receipt arrived before the client was interrupted.
    CreationInterrupted {
        /// Identities from the unique, complete initial action frame.
        receipt: Box<CreationReceipt>,
        /// The original failure, including any cleanup failure.
        source: Box<Error>,
    },
    /// No complete, unambiguous initial action frame confirmed creation.
    UnconfirmedCreation {
        /// The client exit status, if one was observed.
        status: Option<i32>,
        /// Whether completion was observed after the deadline.
        late: bool,
    },
    /// A clean native reply reports a duplicate name without a verified receipt.
    SessionNameInUse,
    /// A clean native reply reports an occupied index without a verified receipt.
    ///
    /// This diagnostic keeps an unknown effect and makes no replay guarantee.
    WindowIndexInUse {
        /// The numeric index reported by tmux, without diagnostic payload bytes.
        index: u32,
    },
    /// An observation lost its reply after dispatch.
    ObservationFailed {
        /// The observation being attempted.
        operation: CommandKind,
        /// The original failure and its cleanup evidence.
        source: Box<Error>,
    },
    /// An observation completed after its deadline; its bytes are discarded.
    LateObservation {
        /// The observation being attempted.
        operation: CommandKind,
    },
    /// A collected stream exceeded its byte budget after dispatch.
    OutputLimit {
        /// The stream name, without payload bytes.
        stream: &'static str,
        /// The per-stream byte limit.
        limit: usize,
    },
    /// The caller cancelled after dispatch.
    Cancelled,
    /// A dispatched request stopped and output collection also failed.
    ///
    /// [`std::error::Error::source`] follows the stop. The `read` field
    /// preserves the byte-limit or I/O failure.
    CollectionInterrupted {
        /// The original cancellation or deadline.
        primary: Box<Error>,
        /// The byte limit or I/O failure from the collector.
        read: Box<Error>,
    },
    /// Cleanup failed after an earlier request failure.
    Cleanup {
        /// The request failure and any typed creation evidence.
        primary: Box<Error>,
        /// The failures of the cleanup system calls.
        errors: crate::supervision::CleanupErrors,
    },
    /// Cleanup has not been confirmed after an earlier request failure.
    CleanupPending(Box<Error>),
    /// The OS refused to start the tmux client.
    Spawn(std::io::Error),
    /// The adapter could not confirm whether the OS started the client.
    UncertainStart(std::io::Error),
    /// The client reply was lost after dispatch.
    LostReply(std::io::Error),
    /// The client refused or failed an operation.
    Command {
        /// The operation being attempted.
        operation: CommandKind,
        /// The client exit status, if one was observed.
        status: Option<i32>,
        /// The diagnostic byte count, without diagnostic contents.
        diagnostic_len: usize,
        /// Whether completion was observed after the deadline.
        late: bool,
    },
    /// The creation reply had no readable identity receipt.
    AfterCreate,
    /// An observation returned an unreadable or inconsistent pane key.
    InvalidKey,
    /// An observation found no daemon at its selected endpoint.
    ServerGone,
    /// An observation returned incomplete or ambiguous control framing.
    FramedRead,
    /// The pane's scrollback grew or shrank before a ranged capture began.
    CaptureRangeChanged,
    /// An ordinary joined capture shares stdout with a configured after-capture hook.
    JoinedCaptureHook,
    /// The requested pane was absent from an exact listing.
    PaneNotFound(PaneId),
    /// A pane key belongs to a different captured socket path.
    WrongEndpoint,
    /// The generation or pane identity changed since discovery.
    StalePane,
}

impl From<crate::formats::FormatCodecError> for Error {
    fn from(error: crate::formats::FormatCodecError) -> Self {
        Self::SnapshotRow(error)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Busy { limit } => write!(formatter, "all {limit} subprocess slots are in use"),
            Self::SnapshotRow(error) => fmt::Display::fmt(error, formatter),
            Self::Closed => formatter.write_str("server is closed to new requests"),
            Self::Shutdown(detail) => write!(formatter, "child cleanup failed during shutdown: {detail}"),
            Self::InvalidRequestTimeout => formatter.write_str("request timeout exceeds the monotonic clock range"),
            Self::InvalidSessionName => formatter.write_str("exact session lookup needs a literal UTF-8 name that tmux preserves"),
            Self::InvalidSessionOperand => formatter.write_str("remove the NUL byte from the session request before submitting it"),
            Self::BeforeSpawn => formatter.write_str("deadline elapsed before spawn"),
            Self::CancelledBeforeSpawn => formatter.write_str("caller cancelled before spawn"),
            Self::UnsupportedVersion => formatter.write_str("this tmux version is not qualified for one-shot control framing"),
            Self::Version(error) => fmt::Display::fmt(error, formatter),
            Self::VersionProbeFailed { status, diagnostic_len, late } => write!(
                formatter,
                "tmux version probe failed (status {status:?}, {diagnostic_len} diagnostic bytes, late={late})"
            ),
            Self::AdmissionFailed { source } => write!(formatter, "tmux request admission failed before submission: {source}"),
            Self::Deadline => formatter.write_str("deadline elapsed; a dispatched tmux command may have run"),
            Self::LateCreation { receipt } => formatter.write_str(if receipt.is_some() {
                "tmux acknowledged creation after the deadline"
            } else {
                "the late creation reply had no verified receipt; creation may have run; inspect the server before repeating"
            }),
            Self::CreationFollowup { receipt, status, late } => write!(
                formatter,
                "{} ({}; late={late})",
                if receipt.is_some() {
                    "creation acknowledged; follow-up failed or was incomplete"
                } else {
                    "creation was not acknowledged; it may have run; inspect the server before repeating"
                },
                creation_status(*status)
            ),
            Self::CreationInterrupted { source, .. } => write!(
                formatter,
                "tmux acknowledged creation before the client was interrupted: {source}"
            ),
            Self::UnconfirmedCreation { status, late } => write!(
                formatter,
                "creation was not acknowledged ({}; late={late}); creation may have run; inspect the server before repeating",
                creation_status(*status)
            ),
            Self::SessionNameInUse => formatter.write_str("tmux reports the session name is in use. Before retrying, inspect the server."),
            Self::WindowIndexInUse { index } => write!(
                formatter,
                "tmux reports window index {index} in use (client exited with status 1); inspect the server before repeating the request"
            ),
            Self::ObservationFailed { operation, source } => write!(formatter, "{operation} failed: {source}"),
            Self::LateObservation { operation } => write!(formatter, "{operation} completed after the deadline"),
            Self::OutputLimit { stream, limit } => write!(formatter, "{stream} exceeded {limit} bytes after dispatch"),
            Self::Cancelled => formatter.write_str("caller cancelled after dispatch"),
            Self::CollectionInterrupted { primary, read } => write!(formatter, "{primary}; output collection failed: {read}"),
            Self::Cleanup { primary, errors } => write!(formatter, "{primary}; child cleanup failed: {errors}"),
            Self::CleanupPending(primary) => write!(formatter, "{primary}; child cleanup has not been confirmed"),
            Self::Spawn(_) => formatter.write_str("could not start the tmux client"),
            Self::UncertainStart(_) => formatter.write_str("could not confirm tmux client startup"),
            Self::LostReply(_) => formatter.write_str("lost the tmux client reply after dispatch"),
            Self::Command { operation, status, diagnostic_len, late } => write!(
                formatter,
                "{operation} exited with status {status:?} ({diagnostic_len} diagnostic bytes, late={late})"
            ),
            Self::AfterCreate => formatter.write_str(
                "the creation reply had no verified receipt; creation may have run; inspect the server before repeating"
            ),
            Self::InvalidKey => formatter.write_str("tmux returned an unreadable pane key"),
            Self::ServerGone => formatter.write_str("no tmux server is listening at the selected endpoint"),
            Self::FramedRead => formatter.write_str("tmux returned an ambiguous or incomplete read frame"),
            Self::CaptureRangeChanged => formatter.write_str("pane scrollback changed before the ranged capture"),
            Self::JoinedCaptureHook => formatter.write_str(
                "joined pane capture cannot isolate the configured after-capture-pane hook with this tmux client"
            ),
            Self::PaneNotFound(id) => write!(formatter, "tmux did not list pane {id}"),
            Self::WrongEndpoint => formatter.write_str("pane belongs to a different socket"),
            Self::StalePane => formatter.write_str("pane identity changed since discovery"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::SnapshotRow(error) => error.source(),
            Self::Version(error) => error.source(),
            Self::AdmissionFailed { source }
            | Self::CreationInterrupted { source, .. }
            | Self::ObservationFailed { source, .. } => Some(source),
            Self::CollectionInterrupted { primary, .. } => Some(primary),
            Self::Spawn(error) | Self::UncertainStart(error) | Self::LostReply(error) => {
                Some(error)
            }
            _ => None,
        }
    }
}

fn creation_status(status: Option<i32>) -> String {
    status.map_or_else(
        || "client exit status unavailable".to_owned(),
        |status| format!("client exited with status {status}"),
    )
}

#[derive(Clone, Copy)]
pub(crate) enum ColdEndpoint {
    Absent,
    Stale,
}

pub(crate) fn cold_endpoint_diagnostic(diagnostic: &[u8]) -> Option<(&[u8], ColdEndpoint)> {
    let (path, reason) = if let Some(path) = diagnostic.strip_prefix(b"no server running on ") {
        (path, ColdEndpoint::Absent)
    } else {
        let path = diagnostic.strip_prefix(b"error connecting to ")?;
        [
            (
                b" (No such file or directory)".as_slice(),
                ColdEndpoint::Absent,
            ),
            (b" (Connection refused)", ColdEndpoint::Stale),
            (b" (Socket operation on non-socket)", ColdEndpoint::Stale),
        ]
        .into_iter()
        .find_map(|(suffix, reason)| path.strip_suffix(suffix).map(|path| (path, reason)))?
    };
    (!path.is_empty()).then_some((path, reason))
}

pub(crate) fn observation_socket_failure(
    socket: &std::path::Path,
    status: Option<i32>,
    stdout: &[u8],
    stderr: &[u8],
    late: bool,
) -> Option<ColdEndpoint> {
    if late || status != Some(1) || !stdout.is_empty() {
        return None;
    }
    let (reported, reason) = cold_endpoint_diagnostic(stderr.strip_suffix(b"\n")?)?;
    (reported == socket.as_os_str().as_encoded_bytes()).then_some(reason)
}

impl Error {
    /// Did a probe process exit unsuccessfully before its deadline?
    #[doc(hidden)]
    #[must_use]
    pub const fn is_probe_exit(&self) -> bool {
        matches!(
            self,
            Self::VersionProbeFailed {
                status: Some(_),
                late: false,
                ..
            }
        )
    }

    /// Classify a timely observation's exact no-server diagnostic.
    ///
    /// The complete diagnostic must name the selected endpoint. This
    /// classifies a read failure; it establishes no mutation replay guarantee.
    #[doc(hidden)]
    #[must_use]
    pub fn absent_socket(
        socket: &std::path::Path,
        status: Option<i32>,
        stdout: &[u8],
        stderr: &[u8],
        late: bool,
    ) -> Option<Self> {
        observation_socket_failure(socket, status, stdout, stderr, late).map(|_| Self::ServerGone)
    }

    /// Borrow a creation receipt verified before a later failure.
    ///
    /// Wrapping an error for admission, observation or child cleanup retains
    /// its receipt. An unreadable identity receipt leaves the effect unknown.
    ///
    /// # Examples
    ///
    /// ```
    /// use libtmux_core::{Error, NewSession};
    /// use std::path::Path;
    ///
    /// let receipt = NewSession::new("work")
    ///     .decode(Path::new("/example/socket"), b"123 456 %7 $8 @9\n")?;
    /// let error = Error::CleanupPending(Box::new(Error::LateCreation {
    ///     receipt: Some(Box::new(receipt.clone().into())),
    /// }));
    /// assert_eq!(error.creation_receipt(), Some(&receipt));
    /// assert!(Error::AfterCreate.creation_receipt().is_none());
    /// # Ok::<(), libtmux_core::Error>(())
    /// ```
    #[must_use]
    pub fn creation_receipt(&self) -> Option<&CreatedSession> {
        self.creation_evidence()
            .and_then(CreationReceipt::as_session)
    }

    /// Borrow verified creation evidence of any supported operation kind.
    #[must_use]
    pub fn creation_evidence(&self) -> Option<&CreationReceipt> {
        match self {
            Self::CreationInterrupted { receipt, .. } => Some(receipt),
            Self::LateCreation { receipt } | Self::CreationFollowup { receipt, .. } => {
                receipt.as_deref()
            }
            Self::CollectionInterrupted { primary, .. }
            | Self::Cleanup { primary, .. }
            | Self::CleanupPending(primary) => primary.creation_evidence(),
            Self::AdmissionFailed { source } | Self::ObservationFailed { source, .. } => {
                source.creation_evidence()
            }
            _ => None,
        }
    }

    /// Borrow a window receipt verified before a later failure.
    #[must_use]
    pub fn created_window(&self) -> Option<&CreatedWindow> {
        self.creation_evidence()
            .and_then(CreationReceipt::as_window)
    }

    /// Borrow a split pane receipt verified before a later failure.
    #[must_use]
    pub fn created_pane(&self) -> Option<&CreatedPane> {
        self.creation_evidence().and_then(CreationReceipt::as_pane)
    }

    /// Classify a read failure while preserving pre-dispatch rejections.
    #[doc(hidden)]
    #[must_use]
    pub fn during_read(self, operation: CommandKind) -> Self {
        if self.effect() == Effect::Unknown {
            Self::ObservationFailed {
                operation,
                source: Box::new(self),
            }
        } else {
            self
        }
    }

    /// The evidence available about the requested operation's effect.
    #[must_use]
    pub fn effect(&self) -> Effect {
        match self {
            Self::CollectionInterrupted { primary, .. }
            | Self::Cleanup { primary, .. }
            | Self::CleanupPending(primary) => primary.effect(),
            Self::Busy { .. }
            | Self::Closed
            | Self::InvalidRequestTimeout
            | Self::InvalidSessionName
            | Self::InvalidSessionOperand
            | Self::BeforeSpawn
            | Self::CancelledBeforeSpawn
            | Self::UnsupportedVersion
            | Self::Version(_)
            | Self::VersionProbeFailed { .. }
            | Self::AdmissionFailed { .. }
            | Self::Spawn(_)
            | Self::WrongEndpoint => Effect::NotSubmitted,
            Self::CreationInterrupted { .. }
            | Self::CreationFollowup {
                receipt: Some(_), ..
            }
            | Self::LateCreation { receipt: Some(_) } => Effect::Created,
            Self::SnapshotRow(_)
            | Self::LateObservation { .. }
            | Self::ObservationFailed { .. }
            | Self::FramedRead
            | Self::CaptureRangeChanged
            | Self::JoinedCaptureHook
            | Self::InvalidKey
            | Self::ServerGone
            | Self::PaneNotFound(_)
            | Self::StalePane
            | Self::Command {
                operation:
                    CommandKind::ListPanes
                    | CommandKind::CapturePane
                    | CommandKind::ListSessions
                    | CommandKind::ListWindows
                    | CommandKind::ListClients,
                ..
            } => Effect::Observation,
            Self::Command { .. }
            | Self::AfterCreate
            | Self::CreationFollowup { receipt: None, .. }
            | Self::LateCreation { receipt: None }
            | Self::UncertainStart(_)
            | Self::UnconfirmedCreation { .. }
            | Self::SessionNameInUse
            | Self::WindowIndexInUse { .. }
            | Self::Shutdown(_)
            | Self::Deadline
            | Self::OutputLimit { .. }
            | Self::Cancelled
            | Self::LostReply(_) => Effect::Unknown,
        }
    }
}

impl From<crate::VersionError> for Error {
    fn from(error: crate::VersionError) -> Self {
        Self::Version(Box::new(error))
    }
}

const _: () = assert!(size_of::<Error>() <= 64);
const _: () = assert!(size_of::<Result<(), Error>>() <= 64);

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn missing_receipts_never_describe_creation_as_acknowledged() {
        for status in [None, Some(0), Some(1)] {
            for error in [
                Error::UnconfirmedCreation {
                    status,
                    late: false,
                },
                Error::CreationFollowup {
                    receipt: None,
                    status,
                    late: false,
                },
                Error::LateCreation { receipt: None },
                Error::AfterCreate,
            ] {
                assert_eq!(error.effect(), Effect::Unknown);
                let message = error.to_string();
                assert!(message.contains("may have run"), "{message}");
                assert!(!message.contains("session created"), "{message}");
                assert!(
                    !message.contains("acknowledged session creation"),
                    "{message}"
                );
                assert!(!message.contains("Some("), "{message}");
            }
        }
    }

    #[test]
    fn boxed_error_sources_preserve_box_downcast_parity() {
        let error = Error::AdmissionFailed {
            source: Box::new(Error::Cancelled),
        };
        let source = std::error::Error::source(&error).expect("source");
        assert!(source.downcast_ref::<Box<Error>>().is_some());
    }

    #[test]
    fn verified_creation_receipts_survive_compound_errors() {
        let receipt = crate::NewSession::new("work")
            .decode(Path::new("/example/socket"), b"123 456 %7 $8 @9\n")
            .unwrap();
        for error in [
            Error::LateCreation {
                receipt: Some(Box::new(receipt.clone().into())),
            },
            Error::CreationFollowup {
                receipt: Some(Box::new(receipt.clone().into())),
                status: Some(1),
                late: false,
            },
            Error::CreationInterrupted {
                receipt: Box::new(receipt.clone().into()),
                source: Box::new(Error::Cancelled),
            },
        ] {
            assert_eq!(error.creation_receipt(), Some(&receipt));
            let error = Error::Cleanup {
                primary: Box::new(Error::CleanupPending(Box::new(Error::ObservationFailed {
                    operation: CommandKind::CapturePane,
                    source: Box::new(Error::AdmissionFailed {
                        source: Box::new(error),
                    }),
                }))),
                errors: crate::supervision::CleanupErrors {
                    kill: Some(std::io::Error::other("signal failed")),
                    reap: Some(std::io::Error::other("wait failed")),
                },
            };
            assert_eq!(error.creation_receipt(), Some(&receipt));
        }
    }

    #[test]
    fn an_unidentified_creation_never_supplies_a_cleanup_receipt() {
        for error in [
            Error::AfterCreate,
            Error::LateCreation { receipt: None },
            Error::CreationFollowup {
                receipt: None,
                status: Some(1),
                late: false,
            },
            Error::UnconfirmedCreation {
                status: Some(1),
                late: false,
            },
        ] {
            assert!(error.creation_receipt().is_none());
            assert!(
                Error::CleanupPending(Box::new(error))
                    .creation_receipt()
                    .is_none()
            );
        }
    }

    #[test]
    fn golden_core_error_display_and_source_match_thiserror() {
        use std::error::Error as _;

        let cases: Vec<(Error, &str, bool)> = vec![
            (
                Error::Busy { limit: 4 },
                "all 4 subprocess slots are in use",
                false,
            ),
            (Error::Closed, "server is closed to new requests", false),
            (
                Error::Shutdown("reap".to_owned()),
                "child cleanup failed during shutdown: reap",
                false,
            ),
            (Error::BeforeSpawn, "deadline elapsed before spawn", false),
            (
                Error::LateCreation { receipt: None },
                "the late creation reply had no verified receipt; creation may have run; inspect the server before repeating",
                false,
            ),
            (
                Error::UnconfirmedCreation {
                    status: Some(1),
                    late: true,
                },
                "creation was not acknowledged (client exited with status 1; late=true); creation may have run; inspect the server before repeating",
                false,
            ),
            (
                Error::WindowIndexInUse { index: 2 },
                "tmux reports window index 2 in use (client exited with status 1); inspect the server before repeating the request",
                false,
            ),
            (
                Error::ObservationFailed {
                    operation: CommandKind::ListPanes,
                    source: Box::new(Error::Deadline),
                },
                "list-panes failed: deadline elapsed; a dispatched tmux command may have run",
                true,
            ),
            (
                Error::Spawn(std::io::Error::other("no tmux")),
                "could not start the tmux client",
                true,
            ),
            (
                Error::CollectionInterrupted {
                    primary: Box::new(Error::Cancelled),
                    read: Box::new(Error::OutputLimit {
                        stream: "stdout",
                        limit: 16,
                    }),
                },
                "caller cancelled after dispatch; output collection failed: stdout exceeded 16 bytes after dispatch",
                true,
            ),
            (
                Error::CleanupPending(Box::new(Error::Cancelled)),
                "caller cancelled after dispatch; child cleanup has not been confirmed",
                false,
            ),
            (
                Error::ServerGone,
                "no tmux server is listening at the selected endpoint",
                false,
            ),
        ];

        for (error, expected_display, expect_source) in cases {
            assert_eq!(error.to_string(), expected_display);
            assert_eq!(
                error.source().is_some(),
                expect_source,
                "source mismatch for {expected_display}"
            );
        }
    }
}
