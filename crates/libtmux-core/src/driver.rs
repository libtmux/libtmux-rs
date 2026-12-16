//! Errors returned by libtmux.

use std::fmt;
use std::io;
use std::time::Duration;

use crate::CommandSummary;
use crate::version::{ReleaseVersion, TmuxVersion};

#[doc(hidden)]
pub mod capabilities;
mod classification;
#[doc(hidden)]
pub mod feature_policy;
mod operation;
mod refusal;
mod result;
mod scoped;
pub use result::{CommandResult, ProcessStatus, RequestId, validate_argv};

pub use scoped::ScopeError;

/// The category of an invalid `ServerBuilder` configuration.
///
/// Rejected path and environment bytes are never retained by this value.
///
/// # Examples
///
/// ```
/// use libtmux_core::driver::{Error, ServerConfigurationErrorKind};
///
/// fn needs_a_tmux_parent(error: &Error) -> bool {
///     matches!(error, Error::InvalidServerConfiguration {
///         kind: ServerConfigurationErrorKind::NotInsideTmux, ..
///     })
/// }
///
/// assert!(!needs_a_tmux_parent(&Error::ShutdownPending));
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ServerConfigurationErrorKind {
    /// A socket name and an explicit socket path were both configured.
    ConflictingSocketSelectors,
    /// A socket name was not one non-empty path component.
    InvalidSocketName,
    /// An explicit socket path was empty or contained a NUL byte.
    InvalidSocketPath,
    /// The resolved path cannot fit in a Unix socket address.
    SocketPathTooLong {
        /// Native pathname length in bytes, excluding the NUL terminator.
        bytes: usize,
    },
    /// A config path was empty or contained a NUL byte.
    InvalidConfigPath,
    /// The requested color override was not 256 colors.
    InvalidColorMode,
    /// The process working directory could not be captured.
    WorkingDirectoryUnavailable,
    /// A stable socket root could not be captured.
    SocketRootUnavailable,
    /// There is no `TMUX` variable, so this process is not inside tmux.
    ///
    /// Distinct from [`Self::MalformedTmuxVariable`], which means the
    /// variable is there and does not say what tmux says: the first is an
    /// ordinary state a caller may branch on, the second is a broken
    /// environment worth reporting.
    NotInsideTmux,

    /// The `TMUX` variable is present but is not tmux's triple.
    ///
    /// tmux writes `socket,pid,session`. An empty value, or one with no
    /// socket before the first comma, means something rewrote it.
    MalformedTmuxVariable,
}

impl fmt::Display for ServerConfigurationErrorKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::ConflictingSocketSelectors => "choose either a socket name or a socket path",
            Self::InvalidSocketName => "the socket name must be one nonempty path component",
            Self::InvalidSocketPath => "the socket path is empty or contains a NUL byte",
            Self::SocketPathTooLong { bytes } => {
                return write!(
                    formatter,
                    "the tmux socket path is too long ({bytes} bytes)"
                );
            }
            Self::InvalidConfigPath => "the config path is empty or contains a NUL byte",
            Self::InvalidColorMode => "the only supported color override is 256",
            Self::WorkingDirectoryUnavailable => "cannot resolve the working directory",
            Self::SocketRootUnavailable => "cannot resolve the tmux socket directory",
            Self::NotInsideTmux => "TMUX is unset",
            Self::MalformedTmuxVariable => "TMUX does not identify a socket",
        })
    }
}

/// Why a control-mode connection failed.
///
/// The distinction matters to a caller: a connection that never opened is a
/// setup problem, whereas one that closed mid-command may simply mean the
/// session it was attached to has ended.
///
/// # Examples
///
/// ```
/// use libtmux_core::driver::{ControlModeErrorKind, Error};
/// let closed = Error::control_mode_closed();
/// assert!(matches!(closed, Error::ControlMode { kind: ControlModeErrorKind::Closed, .. }));
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ControlModeErrorKind {
    /// The live control connection could not read from or write to its pipes.
    Transport,
    /// tmux started without giving the crate the pipes it asked for.
    ///
    /// Nothing a caller does causes this; it means the process could not be
    /// set up as requested.
    MissingPipes,
    /// The connection closed before the command was answered.
    ///
    /// This connection cannot reopen; attach another one to continue.
    Closed,
    /// A command's deadline elapsed before it was committed for writing.
    ///
    /// Nothing was written, this timeout does not close the connection, and
    /// retrying the same command is safe once the delay clears.
    DispatchTimedOut,
    /// The attach opening or a committed command exceeded its deadline.
    ///
    /// A command's deadline starts before queue admission and runs until tmux
    /// closes its response block. Once the connection commits the command for
    /// writing, tmux may execute it. A complete write is drained within a
    /// separate bound or the connection closes; a partial write closes it.
    /// Neither case proves a mutation is safe to retry.
    TimedOut,
    /// A retained error kind from an earlier subscriber backpressure policy.
    ///
    /// Bounded subscribers now report [`Error::ControlGap`] while replies progress.
    Unread,
    /// The command cannot be represented safely on a shared control connection.
    ///
    /// Control mode is a text protocol, so an argument that is not UTF-8
    /// cannot be sent over it. Arbitrary text projections and scripts also
    /// need an ordinary native client because they can imitate frame records.
    UnrepresentableCommand,
    /// A subscription label or target cannot be represented safely.
    ///
    /// Names are ASCII tokens and targets are typed IDs or explicit scopes.
    /// Other labels can change the meaning of tmux's unescaped event records.
    InvalidSubscriptionName,
    /// The command would hold the connection's one command queue.
    ///
    /// A connection runs one command at a time, and tmux closes a blocking
    /// `wait-for` -- or the delayed `run-shell` a plan's `Pause` renders --
    /// the moment it queues it: routed, the call would report success without
    /// waiting, and nothing else would be answered on that connection until
    /// the wait ended. Run it from a handle that starts its own clients.
    BlockingCommand,
}

/// What tmux says when it holds no session to resolve a target against.
#[doc(hidden)]
pub const NO_CURRENT_TARGET: &str = "no current target";

#[doc(hidden)]
pub const SENSITIVE_OUTPUT_WITHHELD: &str =
    "tmux output withheld because the request contained sensitive input";

/// What tmux says when a move has nowhere to go.
///
/// Reported as a command failure, but it is an ordinary state rather than a
/// fault: a session holding one window has no next window and never will.
/// Navigation reports it as absence so a caller does not have to tell the two
/// apart by reading text.
#[doc(hidden)]
pub const NO_SUCH_NEIGHBOUR: [&str; 4] = [
    "no next window",
    "no previous window",
    "no last window",
    "no last pane",
];

/// Which way tmux would not accept an option.
///
/// # Examples
///
/// Each kind points at a different fix, so a caller can act instead of
/// re-reading tmux's wording:
///
/// ```
/// use libtmux_core::driver::{Error, OptionErrorKind};
///
/// fn advise(error: &Error) -> &'static str {
///     match error {
///         Error::OptionRejected { kind, .. } => match kind {
///             OptionErrorKind::Unknown => "check the spelling",
///             OptionErrorKind::Ambiguous => "write more of the name",
///             OptionErrorKind::BadValue => "the option will not hold that",
///             _ => "tmux refused it",
///         },
///         _ => "not an option problem",
///     }
/// }
///
/// let refused = Error::OptionRejected {
///     kind: OptionErrorKind::Ambiguous,
///     detail: "status-l".to_owned(),
/// };
/// assert_eq!(advise(&refused), "write more of the name");
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum OptionErrorKind {
    /// No option goes by that name.
    Unknown,
    /// The name is a prefix of more than one option, so tmux will not guess.
    Ambiguous,
    /// The option exists and will not hold that value.
    BadValue,
}

/// Which absence or connection loss a command reported.
///
/// These diagnostics distinguish an unused socket from a connection lost while
/// running a command. The wording alone does not establish which effects ran.
///
/// # Examples
///
/// ```
/// use libtmux_core::driver::{Error, ErrorKind, ServerGoneKind};
///
/// let error = Error::ServerGone {
///     command: "list-sessions",
///     kind: ServerGoneKind::Lost,
/// };
/// assert_eq!(error.kind(), ErrorKind::ServerGone);
/// assert!(!error.is_transient(), "a lost reply does not prove no effect");
/// ```
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
#[non_exhaustive]
pub enum ServerGoneKind {
    /// Nothing was listening on the socket.
    NotRunning,
    /// The socket was there and the connection to it failed.
    Unreachable,
    /// The connection was lost with the command in flight, which is a server
    /// that crashed or was killed.
    Lost,
    /// The server shut down with the command in flight.
    Stopped,
}

impl fmt::Display for ServerGoneKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::NotRunning => "nothing is listening",
            Self::Unreachable => "the endpoint is unreachable",
            Self::Lost => "the connection was lost",
            Self::Stopped => "the server stopped",
        })
    }
}

/// What tmux says when it has no client to act on.
#[doc(hidden)]
pub const NO_CURRENT_CLIENT: &str = "no current client";

/// A coarse failure category for reporting and routing.
///
/// [`Error`] carries the recovery detail. One category can contain failures
/// with different retry scopes: overload and a bad argument are both refused,
/// while executor shutdown and a failed child pipe are both transport errors.
/// Use [`Error::is_transient`] before repeating a call unchanged.
///
/// New kinds may be added, so match with a `_` arm.
///
/// # Examples
///
/// ```
/// use libtmux_core::driver::ErrorKind;
///
/// fn target_is_stale(kind: ErrorKind) -> bool {
///     matches!(kind, ErrorKind::ObjectGone)
/// }
///
/// assert!(target_is_stale(ErrorKind::ObjectGone));
/// assert!(!target_is_stale(ErrorKind::InvalidInput));
/// ```
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
#[non_exhaustive]
pub enum ErrorKind {
    /// tmux accepted an effectful step before a later part of the operation
    /// failed.
    PartialEffect,
    /// The object is not on the server. Look it up again, or create it.
    ObjectGone,
    /// The operation was refused before or by tmux.
    Refused,
    /// No tmux server answered. Start one, or name the socket that has it.
    ServerGone,
    /// The operation did not finish in time.
    Timeout,
    /// tmux could not be run at all: not installed, or not where the server
    /// was told to look. Nothing about the request will change this.
    Unreachable,
    /// The tmux that answered is older than this crate supports.
    UnsupportedVersion,
    /// The caller supplied inputs that cannot form a valid operation.
    InvalidInput,
    /// The process, connection, or executor carrying the command failed.
    Transport,
    /// tmux answered in a shape the crate could not read. Worth reporting.
    Decode,
}

pub use crate::IdParseError;

/// An error returned by libtmux.
///
/// Request-bearing variants expose a Core-scoped dispatch-request identity.
/// The Core allocates it before validation, so an error may carry an identity
/// even when no process was spawned. Clones of one `Server` share the
/// allocating Core; independently constructed servers do not share its scope.
/// The identity is not globally unique, a process ID, an internal attempt ID,
/// or a control-mode protocol-block ID.
///
/// # Examples
///
/// Preserve independent failures when an operation and its cleanup both fail:
///
/// ```
/// use libtmux_core::driver::Error;
///
/// let result = Error::after_cleanup::<()>(
///     Err(Error::ShutdownPending),
///     Err(Error::ShutdownPending),
/// );
/// match result {
///     Err(Error::OperationAndCleanup { primary, cleanup }) => {
///         assert!(matches!(*primary, Error::ShutdownPending));
///         assert!(matches!(*cleanup, Error::ShutdownPending));
///     }
///     _ => return Err("both causes should remain available".into()),
/// }
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// A bounded subscriber missed notifications while command reads continued.
    #[error("control subscriber missed {dropped} notifications (pause included: {included_pause})")]
    ControlGap {
        /// The number of discarded notices.
        dropped: usize,
        /// Whether a discarded notice marked a pause boundary.
        included_pause: bool,
    },

    /// The persistent control protocol could not complete a verified drain.
    #[error("{fault}")]
    ControlProtocol {
        /// Framing or admission metadata without payload bytes.
        fault: crate::control::ControlFault,
    },

    /// A pane stream ended with an observed terminal cause.
    #[error("pane output ended ({cause:?})")]
    PaneOutputEnded {
        /// The observed end condition.
        cause: crate::control::PaneOutputEnd,
    },

    /// A shared operation's typed reply or version failure.
    #[error("{source}")]
    CoreOperation {
        /// The shared failure, including any verified receipt.
        #[source]
        source: std::sync::Arc<crate::Error>,
    },

    /// The pane's scrollback changed before a ranged capture could begin.
    ///
    /// A retry observes the current history extent.
    #[error("pane scrollback changed before the ranged capture")]
    CaptureRangeChanged,

    /// A supervised operation failed with its original transport cause.
    #[error("typed operation failed ({effect:?}): {source}")]
    OperationFailure {
        /// Evidence about whether the operation ran.
        effect: crate::Effect,
        /// A verified creation receipt, when one was collected.
        receipt: Option<Box<crate::CreationReceipt>>,
        /// The failure from the existing supervised executor.
        #[source]
        source: Box<Error>,
    },

    /// The operation and its cleanup both failed.
    #[error("{primary}; cleanup also failed: {cleanup}")]
    OperationAndCleanup {
        /// The original operation failure and receipt.
        #[source]
        primary: Box<Error>,
        /// The independent cleanup failure.
        cleanup: Box<Error>,
    },

    /// The operation failed and cleanup has not finished within its allowance.
    #[error("{source}; child cleanup has not been confirmed")]
    OperationCleanupPending {
        /// The operation failure and any receipt already verified.
        #[source]
        source: Box<Error>,
    },

    /// The shutdown allowance elapsed. The supervisor still owns cleanup.
    #[error("shutdown is still waiting for cleanup")]
    ShutdownPending,

    /// Shutdown could not confirm cleanup of an abandoned scope.
    #[error("shutdown could not confirm {operation} cleanup ({cause:?})")]
    ScopedCleanupFailed {
        /// The scope operation, without object names or IDs.
        operation: &'static str,
        /// The category of the unobserved cleanup failure.
        cause: ErrorKind,
    },

    /// A layout is unsafe to dispatch or cannot hold the planned panes.
    #[non_exhaustive]
    #[error("invalid tmux layout: {reason}")]
    InvalidLayout {
        /// A diagnosis without the caller's layout bytes.
        reason: &'static str,
    },

    /// tmux accepted an effectful step before a later part of the operation
    /// failed.
    ///
    /// Repeating the whole operation may repeat the accepted effect. Inspect
    /// `source` to diagnose the later failure, but do not use its retryability
    /// as evidence that the whole operation is safe to replay.
    #[non_exhaustive]
    #[error("tmux accepted an effect in {operation} before a later step failed: {source}")]
    AfterEffect {
        /// A fixed operation name, without targets or argument values.
        operation: &'static str,
        /// The failure that followed the accepted effect.
        #[source]
        source: Box<Error>,
    },

    /// A server builder value was invalid.
    #[non_exhaustive]
    #[error("invalid server configuration: {kind}")]
    InvalidServerConfiguration {
        /// The path-free failure category.
        kind: ServerConfigurationErrorKind,
    },

    /// What the version check read from tmux was not a version report.
    ///
    /// Raised for output with no version frame, such as a stdout success from
    /// another program in tmux's place, and for a token that is not printable
    /// ASCII. A well-framed report that names no release is
    /// [`Error::UnrecognizedTmuxVersion`] instead.
    ///
    /// Nothing was sent to the daemon.
    #[error("invalid tmux version output")]
    InvalidVersionOutput {
        /// The number of bytes the check read: stderr for the daemon probe,
        /// stdout for `tmux -V`.
        output_len: usize,
    },

    /// The detected tmux version does not meet the supported floor.
    ///
    /// Nothing was sent to the daemon.
    #[error(
        "tmux {found} is not supported; libtmux requires tmux {minimum} or newer. \
         Upgrade tmux and restart the server, or pin the previous release of libtmux"
    )]
    UnsupportedTmuxVersion {
        /// The detected tmux version.
        found: TmuxVersion,
        /// The minimum supported release.
        minimum: ReleaseVersion,
    },

    /// The daemon reported a version that names no release, such as a bare
    /// `master`, an `openbsd-*` build or `3.3a-dev`.
    ///
    /// Nothing was sent to the daemon. Such a report cannot be compared with
    /// the supported floor, so it is refused as unrecognized rather than as
    /// too old. The report is kept for the message only when it is at most 64
    /// printable ASCII bytes; a longer or non-ASCII token is
    /// [`Error::InvalidVersionOutput`].
    #[error(
        "tmux reports the version \"{found}\", which names no release libtmux can compare \
         with the supported minimum; run a released tmux build and restart the server"
    )]
    UnrecognizedTmuxVersion {
        /// The version the daemon reported.
        found: TmuxVersion,
    },

    /// tmux would not accept an option name or value.
    ///
    /// Classified because the three answers call for different fixes: an
    /// unknown name is a typo, an ambiguous one needs more of the name, and a
    /// rejected value needs a different value. A caller reading stderr would
    /// have to know that tmux says "bad value" for a flag and "value is
    /// invalid" for a number.
    #[error("tmux rejected the option: {detail}")]
    OptionRejected {
        /// Which of the three answers tmux gave.
        kind: OptionErrorKind,
        /// The option name tmux could not resolve or whose value it rejected.
        detail: String,
    },

    /// A named option reply could not be read as a value.
    ///
    /// The reply may contain array entries where the caller requested one
    /// scalar option, or use a spelling that cannot be decoded losslessly.
    #[error("cannot decode the tmux value for {option}. For arrays, read individual entries")]
    UnreadableOptionValue {
        /// The option name. The reply bytes are withheld.
        option: String,
    },

    /// The handle's scope is not one tmux keeps this option in.
    ///
    /// Raised before a write or when reading a session option's origin.
    /// tmux resolves an option by name rather than by the flags it was sent
    /// with, so `mouse` through a pane handle becomes the whole session's
    /// `mouse` and reports success. Reading it back through the same handle
    /// resolves the same way and agrees, so nothing downstream notices.
    ///
    /// [`crate::options::OptionSchema::accepts`] answers ahead of the call, for a
    /// caller choosing a handle rather than reacting to a refusal.
    #[error("tmux keeps {option} in {declared:?}. A {requested:?} handle gives the wrong scope")]
    OptionScopeMismatch {
        /// The option that was asked for.
        option: String,
        /// The scope the handle implies.
        requested: crate::OptionScope,
        /// Every scope tmux will actually store the option at.
        declared: &'static [crate::OptionScope],
    },

    /// A typed option write that tmux's option table refuses, so nothing was
    /// sent.
    ///
    /// Raised by `set_typed_option` and its siblings before dispatch, never by
    /// tmux, and the option is left as it was. [`crate::options::OptionValue`] says
    /// which variant each kind of option takes. The value is not kept, as no
    /// option value is; `reason` says what the option takes instead.
    #[error("refused to write {option} before sending it: {reason}")]
    OptionValueRefused {
        /// The option, as tmux's table names it.
        option: &'static str,
        /// What the option takes that the value is not.
        reason: crate::options::OptionValueRefusal,
    },

    /// tmux answered a format query with a value this crate cannot read.
    ///
    /// Reports a disagreement between the crate and the tmux that answered,
    /// not a caller mistake: the crate asked for an ID and tmux returned
    /// something that is not one. Worth reporting.
    #[non_exhaustive]
    #[error("tmux answered {format} with a value that is not an id: {detail}")]
    UnreadableFormatValue {
        /// The format the crate asked for.
        format: &'static str,
        /// What was wrong with the answer. Never retains the value.
        detail: IdParseError,
    },

    /// A different tmux daemon now holds this endpoint.
    ///
    /// The socket path is unchanged, so nothing about the address says the
    /// server was replaced. Ids are reissued from the start by the
    /// replacement, so a handle held across the restart names an object that
    /// exists and is not the one it meant.
    #[error("the tmux server was replaced: expected {expected}, found {found}")]
    ServerGenerationChanged {
        /// The daemon the caller captured.
        expected: crate::ServerGeneration,
        /// The daemon answering now.
        found: crate::ServerGeneration,
    },

    /// The shared budget for parked clients and retained channel signals is full.
    ///
    /// No client was submitted. An existing wait can still join its channel,
    /// consume a retained signal, or signal or unlock through the ordinary lane.
    /// `DispatchLimits::max_parked` sets the budget.
    #[error("the parked tmux limit of {limit} is full; nothing was sent")]
    ParkedLimitExceeded {
        /// The maximum number of reserved parked places.
        limit: usize,
    },

    /// tmux produced more output than the dispatch was allowed to read.
    ///
    /// Not a truncation. A shortened tmux listing decodes cleanly and says
    /// something false -- fewer panes than exist -- so the dispatch fails
    /// instead, and the caller either asks tmux for less or raises
    /// `OutputLimits`.
    #[non_exhaustive]
    #[error("{command} produced more than {limit} bytes on {stream} (request {request_id})")]
    OutputLimitExceeded {
        /// Core-scoped dispatch-request identity.
        request_id: u64,
        /// Sanitized command context.
        command: CommandSummary,
        /// Which stream ran past its budget.
        stream: &'static str,
        /// The budget in bytes.
        limit: usize,
    },

    /// The server is already running as much work of this kind as it admits.
    ///
    /// The work never started, so retrying it is safe: nothing was sent
    /// to tmux and no state changed. Distinct from
    /// [`Self::Timeout`](Self::Timeout), which means the work may have run.
    #[non_exhaustive]
    #[error(
        "work was not admitted: {in_flight} already running is this kind's limit, \
         and nothing was sent, so retrying is safe (request {request_id}, {command})"
    )]
    Overloaded {
        /// Core-scoped dispatch-request identity.
        request_id: u64,
        /// Sanitized command context.
        command: CommandSummary,
        /// How many operations of this kind the server admits at once.
        in_flight: usize,
    },

    /// A control-mode frame grew past what the connection admits.
    ///
    /// Control mode reads from a process that keeps running, so the framing is
    /// the only thing bounding memory. The connection cannot be resynchronized
    /// after this -- the parser is mid-frame and does not know where the next
    /// one begins -- so it is finished, and a caller who wants to continue
    /// attaches again.
    #[non_exhaustive]
    #[error("control-mode {frame} exceeded its limit of {limit}")]
    ControlModeFrameTooLarge {
        /// The budget counts `command`, `line`, or `reply` bytes, or `blocks` per reply.
        frame: &'static str,
        /// The maximum in the units named by `frame`.
        limit: usize,
    },

    /// A command diagnostic reports a session name that is already taken.
    ///
    /// This preserves the diagnostic vocabulary at the raw command boundary.
    /// It does not prove submission or effects. A typed creation without a
    /// verified receipt instead preserves [`crate::Effect::Unknown`].
    #[error("tmux reports that a session named {name} already exists")]
    SessionExists {
        /// The session name reported by the diagnostic.
        name: String,
    },

    /// The running tmux is too old for a capability the caller asked for.
    ///
    /// Distinct from [`Error::UnsupportedTmuxVersion`], which is about the
    /// crate's own floor: this one says the crate works here and the *feature*
    /// does not. tmux itself would usually accept the flag and quietly ignore
    /// it, which turns "your tmux is too old" into "the command did nothing",
    /// so it is reported rather than passed through.
    #[error("{capability} needs tmux {needs} or newer, and this is {found}")]
    UnsupportedCapability {
        /// What the caller asked for, named as a caller would say it.
        capability: &'static str,
        /// The first release that has it.
        needs: ReleaseVersion,
        /// The release actually running.
        found: TmuxVersion,
    },

    /// tmux has this capability and the running release gets it wrong.
    ///
    /// Distinct from [`Self::UnsupportedCapability`], which means the release
    /// predates the feature and the answer is to upgrade. Here releases on
    /// both sides work, so neither "upgrade" nor "the floor is too low" is
    /// the fix: the caller has to leave a specific range.
    ///
    /// Raised rather than returning what the release reports, because what it
    /// reports is wrong in a way the caller cannot see.
    #[error(
        "tmux {found} does not implement {capability} correctly; \
         releases from {broken_in} up to but not including {fixed_in} are affected"
    )]
    CapabilityDefective {
        /// What the caller asked for, named as a caller would say it.
        capability: &'static str,
        /// The release actually running.
        found: TmuxVersion,
        /// The first release that gets it wrong.
        broken_in: ReleaseVersion,
        /// The first release that gets it right again.
        fixed_in: ReleaseVersion,
    },

    /// The version probe could not establish the daemon's version.
    ///
    /// Nothing was sent to the daemon: the check runs before the request.
    #[non_exhaustive]
    #[error(
        "tmux version probe request {request_id} ({command}) failed with exit code {exit_code:?} and signal {signal:?}"
    )]
    VersionProbeFailed {
        /// The Core-scoped dispatch-request identity.
        request_id: u64,
        /// The sanitized logical version-probe command.
        command: CommandSummary,
        /// The process exit code, when it exited normally.
        exit_code: Option<i32>,
        /// The terminating signal, when it did not exit normally.
        signal: Option<i32>,
    },

    /// A command or executable contained a byte that cannot be passed to a process.
    #[non_exhaustive]
    #[error("invalid {input} for tmux request {request_id}")]
    InvalidCommandInput {
        /// The Core-scoped dispatch-request identity.
        request_id: u64,
        /// The validated input category.
        input: &'static str,
    },

    /// A key operand did not name a concrete tmux key.
    #[non_exhaustive]
    #[error("unrecognised tmux key name at index {index}")]
    InvalidKeyName {
        /// The zero-based index of the refused operand.
        index: usize,
    },

    /// Handles passed to one operation belong to different tmux endpoints.
    ///
    /// An endpoint here is a socket path, which is what separates two servers
    /// running at once. It does not separate a server from the one that
    /// replaced it on the same socket: that daemon reissues ids from the
    /// start, so a handle held across the restart names something live and is
    /// not refused. `Server::require_generation` is what tells those two
    /// apart, and it costs the round trip this check does not spend.
    #[non_exhaustive]
    #[error("{operation} requires handles from the same tmux server endpoint")]
    ServerMismatch {
        /// The operation that rejected the foreign handle.
        operation: &'static str,
    },

    /// A saved layout value is not a preset name, a classic layout string, or
    /// a JSON layout.
    ///
    /// Refused before dispatch rather than handed to tmux: 3.3 and 3.3a exit
    /// on a layout `select-layout` cannot parse, destroying every session on
    /// the socket, and a value such as `-o` is never a layout on any release.
    /// The rejected value is not retained.
    #[error("select-layout needs a preset name or a layout tmux reported")]
    UnrecognizedLayout,

    /// A saved layout value is a preset prefix that names more than one
    /// preset on the running tmux release.
    ///
    /// tmux's own `layout_set_lookup` accepts a unique prefix (`tile` and
    /// `even-h` both apply cleanly on every supported release), so refusing
    /// every prefix would reject values tmux itself understands. An
    /// ambiguous one is refused before dispatch instead of leaving tmux to
    /// pick one silently. The candidates are only the presets available on
    /// the running release: `main-h` is unique on tmux 3.2a and ambiguous
    /// from 3.5, where the mirrored pair exists.
    #[non_exhaustive]
    #[error("layout {input:?} names more than one preset: {}", candidates.join(", "))]
    AmbiguousLayout {
        /// The value the caller passed.
        input: String,
        /// The preset names it could mean.
        candidates: Vec<&'static str>,
    },

    /// A later plan operation failed after earlier operations returned results.
    ///
    /// Each completed operation retains the same typed value as a successful
    /// plan. A creation receipt for the failing operation, when available, is
    /// accessible through [`Self::creation_receipt`].
    #[cfg(feature = "plan")]
    #[non_exhaustive]
    #[error("plan stopped after {} completed operations: {source}", completed.len())]
    PlanInterrupted {
        /// The completed prefix, in recording order.
        completed: Box<[crate::plan::OperationReport]>,
        /// The failure that stopped execution, including evidence of earlier effects.
        #[source]
        source: Box<Error>,
    },

    /// A plan has a dependency that cannot be resolved before dispatch.
    #[cfg(feature = "plan")]
    #[error("invalid plan: {source}")]
    InvalidPlan {
        /// The payload-free dependency failure.
        #[source]
        source: crate::plan::PlanValidationError,
    },

    /// The configured tmux executable was not found.
    #[non_exhaustive]
    #[error("tmux executable was not found for request {request_id} ({command})")]
    ExecutableNotFound {
        /// The Core-scoped dispatch-request identity.
        request_id: u64,
        /// The sanitized logical command.
        command: CommandSummary,
        /// The operating-system spawn error.
        #[source]
        source: io::Error,
    },

    /// The tmux process could not be started.
    #[non_exhaustive]
    #[error("failed to start tmux request {request_id} ({command})")]
    Spawn {
        /// The Core-scoped dispatch-request identity.
        request_id: u64,
        /// The sanitized logical command.
        command: CommandSummary,
        /// The operating-system spawn error.
        #[source]
        source: io::Error,
    },

    /// A captured output stream could not be drained.
    #[non_exhaustive]
    #[error("failed to read {stream} for tmux request {request_id} ({command})")]
    ReadOutput {
        /// The Core-scoped dispatch-request identity.
        request_id: u64,
        /// The sanitized logical command.
        command: CommandSummary,
        /// The output stream that failed.
        stream: &'static str,
        /// The source error category without its potentially unsafe message.
        kind: io::ErrorKind,
    },

    /// Observing the tmux child or cleaning up its process group failed.
    #[non_exhaustive]
    #[error("child supervision failed for tmux request {request_id} ({command})")]
    WaitChild {
        /// The Core-scoped dispatch-request identity.
        request_id: u64,
        /// The sanitized logical command.
        command: CommandSummary,
        /// The operating-system error or the failed signal and wait stages.
        #[source]
        source: io::Error,
    },

    /// A tmux request exceeded its configured deadline.
    ///
    /// When `before_dispatch` is true the deadline passed while the daemon's
    /// version was still being checked, and nothing was sent. Otherwise tmux
    /// may already have carried out the request.
    #[non_exhaustive]
    #[error(
        "tmux request {request_id} ({command}) timed out after {timeout:?}{}",
        if *.before_dispatch { "; nothing was sent" } else { "" }
    )]
    Timeout {
        /// The Core-scoped dispatch-request identity.
        request_id: u64,
        /// The sanitized logical command.
        command: CommandSummary,
        /// The configured deadline.
        timeout: Duration,
        /// Whether the deadline passed during the version check, before the
        /// request was sent.
        before_dispatch: bool,
    },

    /// The executor has stopped accepting requests.
    ///
    /// Shutdown is permanent for every handle sharing this Core. Build another
    /// `Server` to issue more requests.
    #[non_exhaustive]
    #[error("tmux executor is shut down for request {request_id} ({command})")]
    ExecutorShutdown {
        /// The Core-scoped dispatch-request identity.
        request_id: u64,
        /// The sanitized logical command.
        command: CommandSummary,
    },

    /// A Core-scoped dispatch-request identity is already active in this
    /// executor.
    #[non_exhaustive]
    #[error("tmux request {request_id} is already active ({command})")]
    DuplicateRequest {
        /// The duplicate Core-scoped dispatch-request identity.
        request_id: u64,
        /// The sanitized logical command.
        command: CommandSummary,
    },

    /// The independent supervisor ended unexpectedly after cleaning up its child.
    #[non_exhaustive]
    #[error("tmux supervisor was lost for request {request_id} ({command})")]
    SupervisorLost {
        /// The Core-scoped dispatch-request identity.
        request_id: u64,
        /// The sanitized logical command.
        command: CommandSummary,
    },

    /// A refresh could not find the object it was asked to update.
    ///
    /// This is distinct from a connection failure: tmux answered, and the
    /// object was not among the results. It has been closed or killed since
    /// the handle was created.
    ///
    /// For a client, absence from a listing has one other cause that is not
    /// this: a stopped client is left out of the same listing and comes back.
    /// That is [`Self::ClientSuspended`], reported separately so that
    /// [`Self::is_object_gone`] keeps meaning "stop using this handle".
    #[non_exhaustive]
    #[error("tmux no longer has {kind} {id}")]
    ObjectGone {
        /// The kind of object that disappeared.
        kind: ObjectKind,
        /// The tmux identity that is no longer present.
        id: String,
    },

    /// A target found nothing, which does not prove the object is gone.
    ///
    /// Distinct from [`Self::ObjectGone`], and the distinction decides whether
    /// a caller may discard a handle: the object may be perfectly alive,
    /// linked into another session or sitting at another index. What is known
    /// is only that this target resolved to nothing.
    ///
    /// tmux answers a missing target by echoing it back, and the echo settles
    /// which of the two happened for some target forms and not others. A
    /// coordinate -- an index, or a window name, written `session:index` --
    /// is scoped to one session and is not unique on the server, so its
    /// absence is always this error and never the other. An identity carries
    /// its kind's sigil (`@` a window, `%` a pane) and echoes identically
    /// whether the object died or merely lives under another session's link,
    /// so telling those apart costs a lookup and belongs to the caller that
    /// can afford one.
    ///
    /// [`Self::is_object_gone`] answers `false`: a handle whose object is
    /// still running must not be dropped on this evidence.
    #[non_exhaustive]
    #[error("tmux has no {kind} at {target}")]
    LinkGone {
        /// The kind of object the target named.
        kind: ObjectKind,
        /// The target that found nothing, spelled as it was sent.
        target: String,
    },

    /// A client is stopped rather than gone, so listings leave it out.
    ///
    /// Distinct from [`Self::ObjectGone`], and the distinction decides whether
    /// to drop the handle: a suspended client is still on the server and is
    /// listed again once it resumes, so the same handle keeps working.
    /// [`Self::ObjectGone`] means it will not.
    ///
    /// tmux omits a suspended client from `list-clients` while still resolving
    /// it as a command target, which is what makes the two tellable apart. The
    /// listing filters the dead, the exiting and the suspended together, so
    /// absence from it does not say which of the three happened.
    ///
    /// Both `Client::suspend` and locking a client arrive here,
    /// because tmux marks them with one flag. A client resumes when its
    /// process continues -- the suspended one on `SIGCONT`, the locked one
    /// when its `lock-command` exits.
    #[non_exhaustive]
    #[error("client {name} is suspended, not gone")]
    ClientSuspended {
        /// The client's tmux name, which is the path of its terminal.
        name: String,
    },

    /// A control-mode connection failed.
    #[non_exhaustive]
    #[error("control mode connection failed ({kind:?})")]
    ControlMode {
        /// Which stage of the connection failed.
        kind: ControlModeErrorKind,
        /// The operating-system error, when there was one.
        #[source]
        source: Option<io::Error>,
    },

    /// A pinned script failed before the control connection opened.
    #[non_exhaustive]
    #[error(
        "pinned tmux wrapper {executable:?} failed control qualification. Use an absolute helper path if the wrapper locates its helper beside the script. {source}"
    )]
    ControlWrapperFailed {
        /// The path used to open the original wrapper.
        executable: std::path::PathBuf,
        /// The original launch, qualification or cleanup failure.
        #[source]
        source: Box<Error>,
    },

    /// The command reported an absent or lost tmux server.
    ///
    /// tmux exits 1 for this and for a command it refused, and separates them
    /// only in stderr, so this is read from the message rather than the
    /// status. [`ServerGoneKind`] says which way it was missing; the raw
    /// stderr remains available only through `Server::cmd`.
    /// The report does not prove that earlier effects did not run.
    #[error("tmux found no server for {command}: {kind}")]
    ServerGone {
        /// The tmux command that found no server.
        command: &'static str,
        /// Which way the server was not there.
        kind: ServerGoneKind,
    },

    /// tmux rejected a command that the crate requires to succeed.
    ///
    /// The raw `Server::cmd` boundary keeps a nonzero status as data.
    /// This variant is for operations whose whole purpose is the effect, so a
    /// refusal is a failure rather than a result.
    #[non_exhaustive]
    #[error("tmux rejected {command} (exit {}): {stderr}", exit_code_text(*exit_code))]
    CommandFailed {
        /// The tmux command that was rejected.
        command: &'static str,
        /// The process exit code, when it exited normally.
        exit_code: Option<i32>,
        /// The message tmux printed, or a fixed explanation when retaining it
        /// could disclose sensitive input.
        stderr: String,
    },

    /// A creating command exited 0 without creating anything.
    ///
    /// `tmux -S <dir>/missing/sock new-session ...` prints `error creating
    /// <path> (No such file or directory)` on stderr and exits 0 with empty
    /// stdout: exit 0 usually means the command ran, so this is its own
    /// variant rather than [`Self::CommandFailed`], which would print the
    /// exit code as `Some(0)` beside the word "rejected" -- a contradiction
    /// -- and rather than [`Self::AfterEffect`], which would claim an
    /// effect that never happened.
    #[non_exhaustive]
    #[error("{command} had no effect: {stderr}")]
    NoEffect {
        /// The tmux command that exited 0 without effect.
        command: &'static str,
        /// The message tmux printed on stderr.
        stderr: String,
    },

    /// tmux listing output could not be decoded into typed snapshots.
    ///
    /// This reports a disagreement between the crate and the tmux that
    /// answered, not an ordinary tmux failure. A command that merely reports a
    /// nonzero status stays raw data at the `Server::cmd` boundary.
    #[non_exhaustive]
    #[error("failed to decode {list_command} output: {detail}")]
    DecodeListing {
        /// The tmux list command whose output failed to decode.
        list_command: &'static str,
        /// Payload-free decoding metadata.
        detail: ListingDecodeError,
    },

    /// A temporary tmux server failed during setup, startup, or cleanup.
    #[error("{source}")]
    TemporaryServer {
        /// The stage-bearing failure without filesystem paths in `Display` or `Debug`.
        #[from]
        #[source]
        source: crate::TemporaryServerError,
    },

    /// A `server-access -l` line matched neither grammar tmux is known to
    /// print.
    ///
    /// `Server::access_rules` decodes the legacy `name (R)`/`name
    /// (W)` grammar and the compound `name (U,R)`/`name (G,W)` grammar a
    /// release with group ACLs uses, by inspecting each line rather than the
    /// detected tmux version. This is the third case: a line this crate
    /// cannot place in either grammar, reported rather than dropped.
    #[non_exhaustive]
    #[error("server-access -l printed an entry this crate does not recognize: {marker}")]
    UnreadableAccessRule {
        /// The unrecognized trailing marker, without the name it followed.
        marker: String,
    },
}

/// Renders a rejected command's exit code for [`Error::CommandFailed`],
/// plainly rather than through `Option`'s `Debug` (`Some(1)`).
fn exit_code_text(code: Option<i32>) -> String {
    code.map_or_else(|| "unknown".to_owned(), |code| format!("status {code}"))
}

/// The kind of tmux object a failure refers to.
///
/// # Examples
///
/// ```
/// use libtmux_core::driver::{Error, ObjectKind};
///
/// fn missing_pane(error: &Error) -> bool {
///     matches!(error, Error::ObjectGone { kind: ObjectKind::Pane, .. })
/// }
///
/// assert!(!missing_pane(&Error::ShutdownPending));
/// assert_eq!(ObjectKind::Pane.to_string(), "pane");
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ObjectKind {
    /// A tmux session.
    Session,
    /// A tmux window.
    Window,
    /// A tmux pane.
    Pane,
    /// A client attached to the server.
    Client,
}

impl fmt::Display for ObjectKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Session => "session",
            Self::Window => "window",
            Self::Pane => "pane",
            Self::Client => "client",
        })
    }
}

/// Payload-free metadata describing why tmux output could not be decoded.
///
/// This never retains row bytes, snapshot text, or decoded values, so it is
/// safe to log wherever the rest of [`Error`] is.
///
/// # Examples
///
/// Read coordinates from a decode failure without retaining pane text:
///
/// ```
/// use libtmux_core::driver::Error;
///
/// fn failed_column(error: &Error) -> Option<&'static str> {
///     match error {
///         Error::DecodeListing { detail, .. } => detail.field_name(),
///         _ => None,
///     }
/// }
///
/// assert_eq!(failed_column(&Error::ShutdownPending), None);
/// ```
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ListingDecodeError {
    inner: Box<crate::formats::FormatCodecError>,
}

impl ListingDecodeError {
    #[doc(hidden)]
    #[must_use]
    pub fn new(inner: crate::formats::FormatCodecError) -> Self {
        Self {
            inner: Box::new(inner),
        }
    }

    /// Return the zero-based row that failed, when the failure reached a row.
    ///
    /// Plan-construction failures happen before any row is read and report
    /// `None`.
    #[must_use]
    pub fn row(&self) -> Option<usize> {
        self.inner.row()
    }

    /// Return the stable tmux format name that failed, when one is known.
    #[must_use]
    pub fn field_name(&self) -> Option<&'static str> {
        self.inner.field_name()
    }
}

impl fmt::Display for ListingDecodeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.inner.fmt(formatter)
    }
}

impl std::error::Error for ListingDecodeError {}

impl Error {
    /// Add the original pathname of a staged wrapper to an opening failure.
    #[doc(hidden)]
    #[must_use]
    pub fn with_control_wrapper(self, executable: Option<&std::path::Path>) -> Self {
        match executable {
            Some(path) => Self::ControlWrapperFailed {
                executable: path.to_owned(),
                source: Box::new(self),
            },
            None => self,
        }
    }

    #[doc(hidden)]
    #[must_use]
    pub const fn control_mode(source: io::Error) -> Self {
        Self::ControlMode {
            kind: ControlModeErrorKind::Transport,
            source: Some(source),
        }
    }

    /// tmux started but did not provide the pipes to talk over.
    #[doc(hidden)]
    #[must_use]
    pub const fn control_mode_pipes() -> Self {
        Self::ControlMode {
            kind: ControlModeErrorKind::MissingPipes,
            source: None,
        }
    }

    /// A command carries an argument no control-mode line can express.
    #[doc(hidden)]
    #[must_use]
    pub const fn control_mode_unrepresentable() -> Self {
        Self::ControlMode {
            kind: ControlModeErrorKind::UnrepresentableCommand,
            source: None,
        }
    }

    /// A command would hold a connection's one command queue.
    #[doc(hidden)]
    #[must_use]
    pub const fn control_mode_blocking() -> Self {
        Self::ControlMode {
            kind: ControlModeErrorKind::BlockingCommand,
            source: None,
        }
    }

    /// A protocol frame ran past its budget.
    ///
    /// Not recoverable in place: the parser is mid-frame and cannot know where
    /// the next one starts, so the connection is finished and the caller
    /// reopens.
    #[doc(hidden)]
    #[must_use]
    pub const fn control_mode_frame_too_large(frame: &'static str, limit: usize) -> Self {
        Self::ControlModeFrameTooLarge { frame, limit }
    }

    /// A subscription name tmux would read as something else.
    #[doc(hidden)]
    #[must_use]
    pub const fn control_mode_invalid_subscription() -> Self {
        Self::ControlMode {
            kind: ControlModeErrorKind::InvalidSubscriptionName,
            source: None,
        }
    }

    /// The connection closed before the command was answered.
    #[doc(hidden)]
    #[must_use]
    pub const fn control_mode_closed() -> Self {
        Self::ControlMode {
            kind: ControlModeErrorKind::Closed,
            source: None,
        }
    }

    /// The command deadline elapsed before the connection committed a write.
    #[doc(hidden)]
    #[must_use]
    pub const fn control_mode_dispatch_timeout() -> Self {
        Self::ControlMode {
            kind: ControlModeErrorKind::DispatchTimedOut,
            source: None,
        }
    }

    /// The connection did not attach or resolve a command in time.
    #[doc(hidden)]
    #[must_use]
    pub const fn control_mode_timeout() -> Self {
        Self::ControlMode {
            kind: ControlModeErrorKind::TimedOut,
            source: None,
        }
    }

    #[doc(hidden)]
    #[must_use]
    pub const fn invalid_server_configuration(kind: ServerConfigurationErrorKind) -> Self {
        Self::InvalidServerConfiguration { kind }
    }

    #[doc(hidden)]
    #[must_use]
    pub fn version_probe_failed(
        request_id: u64,
        command: CommandSummary,
        exit_code: Option<i32>,
        signal: Option<i32>,
    ) -> Self {
        Self::VersionProbeFailed {
            request_id,
            command,
            exit_code,
            signal,
        }
    }

    #[doc(hidden)]
    #[must_use]
    pub fn from_invalid_version_output(output_len: usize) -> Self {
        Self::InvalidVersionOutput { output_len }
    }

    #[doc(hidden)]
    #[must_use]
    pub fn unreadable_access_rule(marker: &str) -> Self {
        Self::UnreadableAccessRule {
            marker: marker.to_owned(),
        }
    }

    #[doc(hidden)]
    #[must_use]
    pub fn unrecognized_tmux_version(found: TmuxVersion) -> Self {
        Self::UnrecognizedTmuxVersion { found }
    }

    #[doc(hidden)]
    #[must_use]
    pub fn unsupported_tmux_version(found: TmuxVersion, minimum: ReleaseVersion) -> Self {
        Self::UnsupportedTmuxVersion { found, minimum }
    }

    #[doc(hidden)]
    #[must_use]
    pub fn invalid_command_input(request_id: u64, input: &'static str) -> Self {
        Self::InvalidCommandInput { request_id, input }
    }

    #[doc(hidden)]
    #[must_use]
    pub fn invalid_key_name(index: usize) -> Self {
        Self::InvalidKeyName { index }
    }

    #[doc(hidden)]
    #[must_use]
    pub const fn server_mismatch(operation: &'static str) -> Self {
        Self::ServerMismatch { operation }
    }

    #[doc(hidden)]
    #[must_use]
    pub fn spawn(
        request_id: u64,
        command: CommandSummary,
        source: io::Error,
        executable_not_found: bool,
    ) -> Self {
        if executable_not_found {
            Self::ExecutableNotFound {
                request_id,
                command,
                source,
            }
        } else {
            Self::Spawn {
                request_id,
                command,
                source,
            }
        }
    }

    #[doc(hidden)]
    #[must_use]
    pub fn read_output(
        request_id: u64,
        command: CommandSummary,
        stream: &'static str,
        kind: io::ErrorKind,
    ) -> Self {
        Self::ReadOutput {
            request_id,
            command,
            stream,
            kind,
        }
    }

    #[doc(hidden)]
    #[must_use]
    pub fn wait_child(request_id: u64, command: CommandSummary, source: io::Error) -> Self {
        Self::WaitChild {
            request_id,
            command,
            source,
        }
    }

    #[doc(hidden)]
    #[must_use]
    pub fn timeout(request_id: u64, command: CommandSummary, timeout: Duration) -> Self {
        Self::Timeout {
            request_id,
            command,
            timeout,
            before_dispatch: false,
        }
    }

    #[doc(hidden)]
    #[must_use]
    pub fn timeout_before_dispatch(
        request_id: u64,
        command: CommandSummary,
        timeout: Duration,
    ) -> Self {
        Self::Timeout {
            request_id,
            command,
            timeout,
            before_dispatch: true,
        }
    }

    #[doc(hidden)]
    #[must_use]
    pub fn executor_shutdown(request_id: u64, command: CommandSummary) -> Self {
        Self::ExecutorShutdown {
            request_id,
            command,
        }
    }

    #[doc(hidden)]
    #[must_use]
    pub fn duplicate_request(request_id: u64, command: CommandSummary) -> Self {
        Self::DuplicateRequest {
            request_id,
            command,
        }
    }

    #[doc(hidden)]
    #[must_use]
    pub fn supervisor_lost(request_id: u64, command: CommandSummary) -> Self {
        Self::SupervisorLost {
            request_id,
            command,
        }
    }

    /// Return the length of the invalid `tmux -V` output, when present.
    ///
    /// The error never retains the process output itself.
    ///
    /// # Examples
    ///
    /// ```
    /// use libtmux_core::TmuxVersion;
    ///
    /// let output = b"invalid\n";
    /// let error: libtmux_core::driver::Error = TmuxVersion::parse_output(output)
    ///     .expect_err("output is invalid")
    ///     .into();
    /// assert_eq!(error.invalid_version_output_len(), Some(output.len()));
    /// ```
    #[must_use]
    pub fn invalid_version_output_len(&self) -> Option<usize> {
        match self {
            Self::CoreOperation { source } => operation::core_version(source)
                .and_then(crate::VersionError::invalid_version_output_len),
            Self::OperationFailure { source, .. } | Self::OperationCleanupPending { source } => {
                source.invalid_version_output_len()
            }
            Self::OperationAndCleanup { primary, .. } => primary.invalid_version_output_len(),
            Self::InvalidVersionOutput { output_len } => Some(*output_len),
            _ => None,
        }
    }

    /// Return the detected version for a minimum-version error.
    ///
    /// # Examples
    ///
    /// ```
    /// use libtmux_core::TmuxVersion;
    ///
    /// let version = TmuxVersion::parse_output(b"tmux 3.2\n")?;
    /// let error: libtmux_core::driver::Error = version.ensure_supported()
    ///     .expect_err("3.2 is unsupported")
    ///     .into();
    /// assert_eq!(error.found_version(), Some(&version));
    /// # Ok::<(), libtmux_core::driver::Error>(())
    /// ```
    #[must_use]
    pub fn found_version(&self) -> Option<&TmuxVersion> {
        match self {
            Self::CoreOperation { source } => {
                operation::core_version(source).and_then(crate::VersionError::found_version)
            }
            Self::OperationFailure { source, .. } | Self::OperationCleanupPending { source } => {
                source.found_version()
            }
            Self::OperationAndCleanup { primary, .. } => primary.found_version(),
            Self::UnsupportedTmuxVersion { found, .. }
            | Self::UnrecognizedTmuxVersion { found }
            | Self::UnsupportedCapability { found, .. } => Some(found),
            _ => None,
        }
    }

    /// Return the required release for a minimum-version error.
    ///
    /// # Examples
    ///
    /// ```
    /// use libtmux_core::TmuxVersion;
    ///
    /// let version = TmuxVersion::parse_output(b"tmux 3.2\n")?;
    /// let error: libtmux_core::driver::Error = version.ensure_supported()
    ///     .expect_err("3.2 is unsupported")
    ///     .into();
    /// assert_eq!(error.minimum_version(), Some(&TmuxVersion::MIN_SUPPORTED));
    /// # Ok::<(), libtmux_core::driver::Error>(())
    /// ```
    #[must_use]
    pub fn minimum_version(&self) -> Option<&ReleaseVersion> {
        match self {
            Self::CoreOperation { source } => {
                operation::core_version(source).and_then(crate::VersionError::minimum_version)
            }
            Self::OperationFailure { source, .. } | Self::OperationCleanupPending { source } => {
                source.minimum_version()
            }
            Self::OperationAndCleanup { primary, .. } => primary.minimum_version(),
            Self::UnsupportedTmuxVersion { minimum, .. } => Some(minimum),
            Self::UnsupportedCapability { needs, .. } => Some(needs),
            _ => None,
        }
    }
}

impl From<crate::VersionError> for Error {
    fn from(error: crate::VersionError) -> Self {
        match error {
            crate::VersionError::InvalidVersionOutput { output_len } => {
                Self::from_invalid_version_output(output_len)
            }
            crate::VersionError::UnsupportedTmuxVersion { found, minimum } => {
                Self::unsupported_tmux_version(found, minimum)
            }
            crate::VersionError::UnrecognizedTmuxVersion { found } => {
                Self::unrecognized_tmux_version(found)
            }
            crate::VersionError::UnsupportedCapability {
                capability,
                needs,
                found,
            } => Self::UnsupportedCapability {
                capability,
                needs,
                found,
            },
        }
    }
}

impl fmt::Debug for Error {
    #[expect(
        clippy::too_many_lines,
        reason = "exhaustive safe formatting keeps every public error variant byte-free"
    )]
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ControlGap {
                dropped,
                included_pause,
            } => formatter
                .debug_struct("ControlGap")
                .field("dropped", dropped)
                .field("included_pause", included_pause)
                .finish(),
            Self::ControlProtocol { fault } => formatter
                .debug_tuple("ControlProtocol")
                .field(fault)
                .finish(),
            Self::PaneOutputEnded { cause } => formatter
                .debug_tuple("PaneOutputEnded")
                .field(cause)
                .finish(),
            Self::CoreOperation { source } => formatter
                .debug_tuple("CoreOperation")
                .field(source)
                .finish(),
            Self::CaptureRangeChanged => formatter.write_str("CaptureRangeChanged"),
            Self::OperationFailure {
                effect,
                receipt,
                source,
            } => formatter
                .debug_struct("OperationFailure")
                .field("effect", effect)
                .field("receipt", receipt)
                .field("source", source)
                .finish(),
            Self::ControlWrapperFailed { executable, source } => formatter
                .debug_struct("ControlWrapperFailed")
                .field("executable", executable)
                .field("source", source)
                .finish(),
            Self::OperationAndCleanup { primary, cleanup } => formatter
                .debug_struct("OperationAndCleanup")
                .field("primary", primary)
                .field("cleanup", cleanup)
                .finish(),
            Self::OperationCleanupPending { source } => formatter
                .debug_tuple("OperationCleanupPending")
                .field(source)
                .finish(),
            Self::ShutdownPending => formatter.write_str("ShutdownPending"),
            Self::ScopedCleanupFailed { operation, cause } => formatter
                .debug_struct("ScopedCleanupFailed")
                .field("operation", operation)
                .field("cause", cause)
                .finish(),
            Self::AfterEffect { operation, source } => formatter
                .debug_struct("AfterEffect")
                .field("operation", operation)
                .field("source", source)
                .finish(),
            Self::UnreadableOptionValue { option } => formatter
                .debug_struct("UnreadableOptionValue")
                .field("option", option)
                .finish(),
            Self::OptionScopeMismatch {
                option,
                requested,
                declared,
            } => formatter
                .debug_struct("OptionScopeMismatch")
                .field("option", option)
                .field("requested", requested)
                .field("declared", declared)
                .finish(),
            Self::OptionValueRefused { option, reason } => formatter
                .debug_struct("OptionValueRefused")
                .field("option", option)
                .field("reason", reason)
                .finish(),
            Self::UnrecognizedLayout => formatter.debug_struct("UnrecognizedLayout").finish(),
            Self::AmbiguousLayout { input, candidates } => formatter
                .debug_struct("AmbiguousLayout")
                .field("input", input)
                .field("candidates", candidates)
                .finish(),
            Self::InvalidServerConfiguration { kind } => formatter
                .debug_struct("InvalidServerConfiguration")
                .field("kind", kind)
                .finish(),
            Self::UnsupportedCapability {
                capability,
                needs,
                found,
            } => formatter
                .debug_struct("UnsupportedCapability")
                .field("capability", capability)
                .field("needs", needs)
                .field("found", found)
                .finish(),
            Self::CapabilityDefective {
                capability,
                found,
                broken_in,
                fixed_in,
            } => formatter
                .debug_struct("CapabilityDefective")
                .field("capability", capability)
                .field("found", found)
                .field("broken_in", broken_in)
                .field("fixed_in", fixed_in)
                .finish(),
            Self::UnreadableFormatValue { format, detail } => formatter
                .debug_struct("UnreadableFormatValue")
                .field("format", format)
                .field("detail", detail)
                .finish(),
            Self::ControlModeFrameTooLarge { frame, limit } => formatter
                .debug_struct("ControlModeFrameTooLarge")
                .field("frame", frame)
                .field("limit", limit)
                .finish(),
            Self::OutputLimitExceeded {
                request_id,
                command,
                stream,
                limit,
            } => formatter
                .debug_struct("OutputLimitExceeded")
                .field("request_id", request_id)
                .field("command", command)
                .field("stream", stream)
                .field("limit", limit)
                .finish(),
            Self::Overloaded {
                request_id,
                command,
                in_flight,
            } => formatter
                .debug_struct("Overloaded")
                .field("request_id", request_id)
                .field("command", command)
                .field("in_flight", in_flight)
                .finish(),
            Self::ParkedLimitExceeded { limit } => formatter
                .debug_struct("ParkedLimitExceeded")
                .field("limit", limit)
                .finish(),
            Self::ServerGenerationChanged { expected, found } => formatter
                .debug_struct("ServerGenerationChanged")
                .field("expected", expected)
                .field("found", found)
                .finish(),
            Self::OptionRejected { kind, detail } => formatter
                .debug_struct("OptionRejected")
                .field("kind", kind)
                .field("detail", detail)
                .finish(),
            Self::SessionExists { name } => formatter
                .debug_struct("SessionExists")
                .field("name", name)
                .finish(),
            Self::InvalidVersionOutput { output_len } => formatter
                .debug_struct("InvalidVersionOutput")
                .field("output_len", output_len)
                .finish(),
            Self::InvalidLayout { reason } => formatter
                .debug_struct("InvalidLayout")
                .field("reason", reason)
                .finish(),
            Self::UnrecognizedTmuxVersion { found } => formatter
                .debug_struct("UnrecognizedTmuxVersion")
                .field("found", found)
                .finish(),
            Self::UnsupportedTmuxVersion { found, minimum } => formatter
                .debug_struct("UnsupportedTmuxVersion")
                .field("found", found)
                .field("minimum", minimum)
                .finish(),
            Self::VersionProbeFailed {
                request_id,
                command,
                exit_code,
                signal,
            } => formatter
                .debug_struct("VersionProbeFailed")
                .field("request_id", request_id)
                .field("command", command)
                .field("exit_code", exit_code)
                .field("signal", signal)
                .finish_non_exhaustive(),
            Self::InvalidCommandInput { request_id, input } => formatter
                .debug_struct("InvalidCommandInput")
                .field("request_id", request_id)
                .field("input", input)
                .finish(),
            Self::InvalidKeyName { index } => formatter
                .debug_struct("InvalidKeyName")
                .field("index", index)
                .finish(),
            Self::ServerMismatch { operation } => formatter
                .debug_struct("ServerMismatch")
                .field("operation", operation)
                .finish(),
            #[cfg(feature = "plan")]
            Self::PlanInterrupted { completed, source } => formatter
                .debug_struct("PlanInterrupted")
                .field("completed", &completed.len())
                .field("source", source)
                .finish(),
            #[cfg(feature = "plan")]
            Self::InvalidPlan { source } => formatter
                .debug_struct("InvalidPlan")
                .field("source", source)
                .finish(),
            Self::ExecutableNotFound {
                request_id,
                command,
                source,
            } => formatter
                .debug_struct("ExecutableNotFound")
                .field("request_id", request_id)
                .field("command", command)
                .field("source", source)
                .finish(),
            Self::Spawn {
                request_id,
                command,
                source,
            } => formatter
                .debug_struct("Spawn")
                .field("request_id", request_id)
                .field("command", command)
                .field("source", source)
                .finish(),
            Self::ReadOutput {
                request_id,
                command,
                stream,
                kind,
            } => formatter
                .debug_struct("ReadOutput")
                .field("request_id", request_id)
                .field("command", command)
                .field("stream", stream)
                .field("kind", kind)
                .finish(),
            Self::WaitChild {
                request_id,
                command,
                source,
            } => formatter
                .debug_struct("WaitChild")
                .field("request_id", request_id)
                .field("command", command)
                .field("source", source)
                .finish(),
            Self::Timeout {
                request_id,
                command,
                timeout,
                before_dispatch,
            } => formatter
                .debug_struct("Timeout")
                .field("request_id", request_id)
                .field("command", command)
                .field("timeout", timeout)
                .field("before_dispatch", before_dispatch)
                .finish(),
            Self::ExecutorShutdown {
                request_id,
                command,
            } => formatter
                .debug_struct("ExecutorShutdown")
                .field("request_id", request_id)
                .field("command", command)
                .finish(),
            Self::DuplicateRequest {
                request_id,
                command,
            } => formatter
                .debug_struct("DuplicateRequest")
                .field("request_id", request_id)
                .field("command", command)
                .finish(),
            Self::SupervisorLost {
                request_id,
                command,
            } => formatter
                .debug_struct("SupervisorLost")
                .field("request_id", request_id)
                .field("command", command)
                .finish(),
            Self::LinkGone { kind, target } => formatter
                .debug_struct("LinkGone")
                .field("kind", kind)
                .field("target", target)
                .finish(),
            Self::ClientSuspended { name } => formatter
                .debug_struct("ClientSuspended")
                .field("name", name)
                .finish(),
            Self::ControlMode { kind, source } => formatter
                .debug_struct("ControlMode")
                .field("kind", kind)
                .field("source_kind", &source.as_ref().map(io::Error::kind))
                .finish(),
            Self::CommandFailed {
                command,
                exit_code,
                stderr,
            } => formatter
                .debug_struct("CommandFailed")
                .field("command", command)
                .field("exit_code", exit_code)
                .field("stderr", stderr)
                .finish(),
            Self::NoEffect { command, stderr } => formatter
                .debug_struct("NoEffect")
                .field("command", command)
                .field("stderr", stderr)
                .finish(),
            Self::ObjectGone { kind, id } => formatter
                .debug_struct("ObjectGone")
                .field("kind", kind)
                .field("id", id)
                .finish(),
            Self::ServerGone { command, kind } => formatter
                .debug_struct("ServerGone")
                .field("command", command)
                .field("kind", kind)
                .finish(),
            Self::DecodeListing {
                list_command,
                detail,
            } => formatter
                .debug_struct("DecodeListing")
                .field("list_command", list_command)
                .field("detail", detail)
                .finish(),
            Self::TemporaryServer { source } => formatter
                .debug_struct("TemporaryServer")
                .field("source", source)
                .finish(),
            Self::UnreadableAccessRule { marker } => formatter
                .debug_struct("UnreadableAccessRule")
                .field("marker", marker)
                .finish(),
        }
    }
}

impl Error {
    #[doc(hidden)]
    #[must_use]
    pub fn from_object_gone(kind: ObjectKind, id: String) -> Self {
        Self::ObjectGone { kind, id }
    }

    #[doc(hidden)]
    #[must_use]
    pub fn from_client_suspended(name: String) -> Self {
        Self::ClientSuspended { name }
    }

    #[doc(hidden)]
    #[must_use]
    pub fn from_decode_listing(list_command: &'static str, detail: ListingDecodeError) -> Self {
        Self::DecodeListing {
            list_command,
            detail,
        }
    }

    #[doc(hidden)]
    #[must_use]
    pub fn from_no_effect(command: &'static str, stderr: String) -> Self {
        Self::NoEffect { command, stderr }
    }

    #[doc(hidden)]
    #[must_use]
    pub fn from_command_failed(
        command: &'static str,
        exit_code: Option<i32>,
        stderr: String,
    ) -> Self {
        Self::CommandFailed {
            command,
            exit_code,
            stderr,
        }
    }

    #[doc(hidden)]
    #[must_use]
    pub fn from_overloaded(request_id: u64, command: CommandSummary, in_flight: usize) -> Self {
        Self::Overloaded {
            request_id,
            command,
            in_flight,
        }
    }

    #[doc(hidden)]
    #[must_use]
    pub fn from_link_gone(kind: ObjectKind, target: String) -> Self {
        Self::LinkGone { kind, target }
    }

    #[doc(hidden)]
    #[must_use]
    pub fn from_control_mode(kind: ControlModeErrorKind, source: Option<io::Error>) -> Self {
        Self::ControlMode { kind, source }
    }

    #[doc(hidden)]
    #[must_use]
    pub fn from_unreadable_format_value(format: &'static str, detail: IdParseError) -> Self {
        Self::UnreadableFormatValue { format, detail }
    }

    #[doc(hidden)]
    #[must_use]
    pub fn from_output_limit_exceeded(
        request_id: u64,
        command: CommandSummary,
        stream: &'static str,
        limit: usize,
    ) -> Self {
        Self::OutputLimitExceeded {
            request_id,
            command,
            stream,
            limit,
        }
    }

    #[doc(hidden)]
    #[must_use]
    pub fn from_invalid_layout(reason: &'static str) -> Self {
        Self::InvalidLayout { reason }
    }

    #[cfg(feature = "plan")]
    #[doc(hidden)]
    #[must_use]
    pub fn from_plan_interrupted(
        completed: Box<[crate::plan::OperationReport]>,
        source: Box<Error>,
    ) -> Self {
        Self::PlanInterrupted { completed, source }
    }

    #[doc(hidden)]
    #[must_use]
    pub fn from_ambiguous_layout(input: String, candidates: Vec<&'static str>) -> Self {
        Self::AmbiguousLayout { input, candidates }
    }
}

const _: () = assert!(size_of::<Error>() <= 64);
const _: () = assert!(size_of::<Result<(), Error>>() <= 64);
