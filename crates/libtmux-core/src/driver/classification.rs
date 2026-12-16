use std::io;

use super::ControlModeErrorKind;
use super::{Error, ErrorKind};

impl Error {
    /// Mark this failure as following an effect that tmux accepted.
    ///
    /// Use a fixed operation name without targets or argument values. Calling
    /// this method on an already marked error leaves its existing operation
    /// intact, so nested composed operations do not obscure the more specific
    /// replay boundary.
    ///
    /// The returned error has [`ErrorKind::PartialEffect`] and
    /// [`Self::is_transient`] returns `false`, regardless of the source.
    #[must_use]
    pub fn after_effect(self, operation: &'static str) -> Self {
        match self {
            Self::AfterEffect { .. } => self,
            source => Self::AfterEffect {
                operation,
                source: Box::new(source),
            },
        }
    }

    /// Return what this failure means for the caller.
    #[must_use]
    pub fn kind(&self) -> ErrorKind {
        match self {
            Self::CaptureRangeChanged => ErrorKind::Refused,
            Self::ControlGap { .. } => ErrorKind::Transport,
            Self::ControlProtocol { fault } => match fault {
                crate::control::ControlFault::Busy { .. } => ErrorKind::Refused,
                crate::control::ControlFault::Deadline => ErrorKind::Timeout,
                crate::control::ControlFault::Closed
                | crate::control::ControlFault::Disconnected
                | crate::control::ControlFault::Cancelled => ErrorKind::Transport,
                _ => ErrorKind::Decode,
            },
            Self::PaneOutputEnded { cause } => match cause {
                crate::control::PaneOutputEnd::PaneGone => ErrorKind::ObjectGone,
                crate::control::PaneOutputEnd::PaneOutsideSession
                | crate::control::PaneOutputEnd::ConnectionEnded => ErrorKind::Transport,
            },
            Self::CoreOperation { source } => super::operation::core_kind(source),
            Self::OperationFailure {
                effect: crate::Effect::Created,
                ..
            } => ErrorKind::PartialEffect,
            Self::OperationFailure { source, .. } | Self::OperationCleanupPending { source } => {
                source.kind()
            }
            Self::OperationAndCleanup { primary, .. } => primary.kind(),
            Self::ControlWrapperFailed { source, .. } => source.kind(),
            Self::AfterEffect { .. } | Self::ScopedCleanupFailed { .. } => ErrorKind::PartialEffect,
            // A replaced daemon reissues ids from the start, so every handle
            // captured from the previous one names something that is not
            // there. That is the same decision as a missing object, and the
            // same branch a caller already writes for one.
            Self::ObjectGone { .. } | Self::ServerGenerationChanged { .. } => ErrorKind::ObjectGone,
            // Not `ObjectGone`: the object may still exist, so a caller must
            // not read this as a reason to drop the handle.
            Self::LinkGone { .. } => ErrorKind::Refused,
            // tmux carried out neither a read nor a change: the client is
            // there but not answering. `Refused` rather than `ObjectGone`
            // so a caller keeps the handle.
            Self::ClientSuspended { .. } => ErrorKind::Refused,
            Self::ServerGone { .. } => ErrorKind::ServerGone,
            Self::CommandFailed { .. }
            | Self::NoEffect { .. }
            | Self::OutputLimitExceeded { .. }
            | Self::Overloaded { .. }
            | Self::ParkedLimitExceeded { .. }
            | Self::SessionExists { .. }
            | Self::OptionRejected { .. } => ErrorKind::Refused,
            Self::Timeout { .. } | Self::ShutdownPending => ErrorKind::Timeout,
            Self::ExecutableNotFound { .. } | Self::InvalidServerConfiguration { .. } => {
                ErrorKind::Unreachable
            }
            Self::TemporaryServer { source } => match source.kind() {
                crate::TemporaryServerErrorKind::SocketPathTooLong => ErrorKind::InvalidInput,
                crate::TemporaryServerErrorKind::ExecutableNotFound => ErrorKind::Unreachable,
                crate::TemporaryServerErrorKind::DaemonExited => ErrorKind::ServerGone,
                crate::TemporaryServerErrorKind::StartupTimedOut => ErrorKind::Timeout,
                crate::TemporaryServerErrorKind::FilesystemSetupFailed
                | crate::TemporaryServerErrorKind::DaemonSpawnFailed
                | crate::TemporaryServerErrorKind::ReadinessProbeFailed
                | crate::TemporaryServerErrorKind::DaemonPidMismatch
                | crate::TemporaryServerErrorKind::ShutdownFailed
                | crate::TemporaryServerErrorKind::CleanupFailed => ErrorKind::Transport,
            },
            Self::UnrecognizedLayout | Self::AmbiguousLayout { .. } => ErrorKind::InvalidInput,
            Self::UnsupportedTmuxVersion { .. }
            | Self::UnrecognizedTmuxVersion { .. }
            | Self::UnsupportedCapability { .. }
            | Self::CapabilityDefective { .. } => ErrorKind::UnsupportedVersion,
            Self::InvalidLayout { .. }
            | Self::InvalidCommandInput { .. }
            | Self::InvalidKeyName { .. }
            | Self::ServerMismatch { .. }
            | Self::OptionScopeMismatch { .. }
            | Self::OptionValueRefused { .. } => ErrorKind::InvalidInput,
            #[cfg(feature = "plan")]
            Self::PlanInterrupted { source, .. } => source.kind(),
            #[cfg(feature = "plan")]
            Self::InvalidPlan { .. } => ErrorKind::InvalidInput,
            Self::Spawn { .. }
            | Self::ReadOutput { .. }
            | Self::WaitChild { .. }
            | Self::VersionProbeFailed { .. }
            | Self::ExecutorShutdown { .. }
            | Self::DuplicateRequest { .. }
            | Self::SupervisorLost { .. } => ErrorKind::Transport,
            Self::InvalidVersionOutput { .. }
            | Self::DecodeListing { .. }
            | Self::UnreadableOptionValue { .. }
            | Self::UnreadableFormatValue { .. }
            | Self::UnreadableAccessRule { .. } => ErrorKind::Decode,
            Self::ControlModeFrameTooLarge { .. } => ErrorKind::Decode,
            Self::ControlMode { kind, .. } => match kind {
                ControlModeErrorKind::UnrepresentableCommand
                | ControlModeErrorKind::InvalidSubscriptionName
                | ControlModeErrorKind::BlockingCommand => ErrorKind::InvalidInput,
                // A limit was reached and the command was not carried out,
                // which is what `Refused` says. The connection is fine.
                ControlModeErrorKind::Unread => ErrorKind::Refused,
                ControlModeErrorKind::DispatchTimedOut | ControlModeErrorKind::TimedOut => {
                    ErrorKind::Timeout
                }
                ControlModeErrorKind::Transport
                | ControlModeErrorKind::MissingPipes
                | ControlModeErrorKind::Closed => ErrorKind::Transport,
            },
        }
    }

    /// Report whether tmux no longer has the object the call named.
    ///
    /// The most common branch a caller writes, and the one that is easy to
    /// get wrong: an object disappearing is an ordinary race, not a failure
    /// of the request.
    #[must_use]
    pub fn is_object_gone(&self) -> bool {
        self.kind() == ErrorKind::ObjectGone
    }

    /// Report whether retrying the same call unchanged is safe and may succeed.
    ///
    /// `true` means this error proves that the requested mutation did not run,
    /// or came from an operation that only reads state. The condition may need
    /// to clear first: capacity can become available, a client can resume, a
    /// resource-limited spawn can be retried.
    ///
    /// Ordinary diagnostic text cannot establish this proof. A report that a
    /// server is absent can follow earlier effects and does not make a retry safe.
    ///
    /// `false` does not mean that the handle is unusable. A subprocess timeout,
    /// output-reader failure, child-wait failure, or lost supervisor can leave
    /// the executor ready for another call, but tmux may already have carried
    /// out the first one. Replaying a mutation could duplicate its effect. A
    /// shut down executor and a closed or timed-out control connection are also
    /// false because they require a new server or connection.
    #[must_use]
    pub fn is_transient(&self) -> bool {
        match self {
            Self::ControlWrapperFailed { source, .. } => source.is_transient(),
            Self::CaptureRangeChanged => true,
            Self::ControlGap { .. }
            | Self::ControlProtocol { .. }
            | Self::PaneOutputEnded { .. } => false,
            Self::OperationFailure { effect, source, .. } => {
                matches!(
                    effect,
                    crate::Effect::NotSubmitted | crate::Effect::Observation
                ) && source.is_transient()
            }
            Self::CoreOperation { .. }
            | Self::ShutdownPending
            | Self::ScopedCleanupFailed { .. }
            | Self::OperationAndCleanup { .. }
            | Self::OperationCleanupPending { .. } => false,
            Self::Overloaded { .. }
            | Self::ParkedLimitExceeded { .. }
            | Self::ClientSuspended { .. }
            | Self::Timeout {
                before_dispatch: true,
                ..
            } => true,
            Self::Spawn { source, .. } => matches!(
                source.kind(),
                io::ErrorKind::Interrupted
                    | io::ErrorKind::WouldBlock
                    | io::ErrorKind::OutOfMemory
                    | io::ErrorKind::ResourceBusy
                    | io::ErrorKind::ExecutableFileBusy
            ),
            Self::AfterEffect { .. }
            | Self::InvalidLayout { .. }
            | Self::InvalidServerConfiguration { .. }
            | Self::InvalidVersionOutput { .. }
            | Self::UnsupportedTmuxVersion { .. }
            | Self::UnrecognizedTmuxVersion { .. }
            | Self::OptionRejected { .. }
            | Self::UnreadableFormatValue { .. }
            | Self::ServerGenerationChanged { .. }
            | Self::OutputLimitExceeded { .. }
            | Self::SessionExists { .. }
            | Self::UnsupportedCapability { .. }
            | Self::CapabilityDefective { .. }
            | Self::VersionProbeFailed { .. }
            | Self::InvalidCommandInput { .. }
            | Self::InvalidKeyName { .. }
            | Self::OptionScopeMismatch { .. }
            | Self::OptionValueRefused { .. }
            | Self::ServerMismatch { .. }
            | Self::ExecutableNotFound { .. }
            | Self::ExecutorShutdown { .. }
            | Self::DuplicateRequest { .. }
            | Self::ReadOutput { .. }
            | Self::WaitChild { .. }
            | Self::Timeout {
                before_dispatch: false,
                ..
            }
            | Self::SupervisorLost { .. }
            | Self::ObjectGone { .. }
            | Self::LinkGone { .. }
            | Self::UnrecognizedLayout
            | Self::AmbiguousLayout { .. }
            | Self::ServerGone { .. }
            | Self::CommandFailed { .. }
            | Self::NoEffect { .. }
            | Self::DecodeListing { .. }
            | Self::UnreadableOptionValue { .. }
            | Self::UnreadableAccessRule { .. } => false,
            #[cfg(feature = "plan")]
            Self::PlanInterrupted { source, .. } => source.is_transient(),
            #[cfg(feature = "plan")]
            Self::InvalidPlan { .. } => false,
            Self::ControlMode {
                kind: ControlModeErrorKind::DispatchTimedOut,
                ..
            } => true,
            Self::ControlModeFrameTooLarge { .. }
            | Self::ControlMode { .. }
            | Self::TemporaryServer { .. } => false,
        }
    }
}
