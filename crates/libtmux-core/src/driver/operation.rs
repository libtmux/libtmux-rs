use crate::{CreatedPane, CreatedSession, CreatedWindow, CreationReceipt, Effect};

use super::{Error, ErrorKind};

impl Error {
    /// Combine an operation result with its completed cleanup result.
    ///
    /// # Errors
    ///
    /// Returns the failed operation or cleanup. If both failed,
    /// [`Self::OperationAndCleanup`] retains both typed causes.
    ///
    /// # Examples
    ///
    /// ```
    /// use libtmux_core::driver::Error;
    ///
    /// let result = Error::after_cleanup::<()>(
    ///     Err(Error::ShutdownPending),
    ///     Err(Error::ShutdownPending),
    /// );
    /// assert!(matches!(result, Err(Error::OperationAndCleanup { .. })));
    /// ```
    pub fn after_cleanup<T>(
        operation: Result<T, Self>,
        cleanup: Result<(), Self>,
    ) -> Result<T, Self> {
        match (operation, cleanup) {
            (result, Ok(())) => result,
            (Ok(_), Err(error)) => Err(error),
            (Err(primary), Err(cleanup)) => Err(Self::OperationAndCleanup {
                primary: Box::new(primary),
                cleanup: Box::new(cleanup),
            }),
        }
    }

    /// Preserve the acknowledged IDs when a later step fails.
    #[must_use]
    pub fn after_creation(self, receipt: impl Into<CreationReceipt>) -> Self {
        Self::OperationFailure {
            effect: Effect::Created,
            receipt: Some(Box::new(receipt.into())),
            source: Box::new(self),
        }
    }

    /// Preserve dispatch evidence when a typed mutation uses the object driver.
    #[doc(hidden)]
    #[must_use]
    pub fn with_mutation_effect(self) -> Self {
        if self.operation_effect().is_some() {
            return self;
        }
        let effect = match self {
            Self::ServerMismatch { .. }
            | Self::ServerGenerationChanged { .. }
            | Self::InvalidCommandInput { .. }
            | Self::InvalidKeyName { .. }
            | Self::Overloaded { .. }
            | Self::ExecutableNotFound { .. }
            | Self::InvalidVersionOutput { .. }
            | Self::VersionProbeFailed { .. }
            | Self::UnrecognizedTmuxVersion { .. }
            | Self::UnsupportedTmuxVersion { .. }
            | Self::UnsupportedCapability { .. }
            | Self::CapabilityDefective { .. }
            | Self::Timeout {
                before_dispatch: true,
                ..
            } => Effect::NotSubmitted,
            _ => Effect::Unknown,
        };
        Self::OperationFailure {
            effect,
            receipt: None,
            source: Box::new(self),
        }
    }

    /// Identify a timeout with no accompanying cleanup failure.
    ///
    /// The caller checks which deadline expired.
    #[doc(hidden)]
    #[must_use]
    pub fn is_wait_timeout(&self) -> bool {
        let mut cause = self;
        while let Self::OperationFailure { source, .. } = cause {
            cause = source;
        }
        let Self::CoreOperation { source } = cause else {
            return matches!(cause, Self::Timeout { .. });
        };
        let mut operation = source.as_ref();
        while let crate::Error::AdmissionFailed { source }
        | crate::Error::ObservationFailed { source, .. } = operation
        {
            operation = source;
        }
        matches!(
            operation,
            crate::Error::Deadline
                | crate::Error::BeforeSpawn
                | crate::Error::LateObservation { .. }
        )
    }

    /// Borrow the core operation failure when the driver received one.
    ///
    /// For a combined operation and cleanup failure this follows the original
    /// operation. The enclosing error retains its independent cleanup evidence.
    #[must_use]
    pub fn operation_error(&self) -> Option<&crate::Error> {
        match self {
            Self::CoreOperation { source } => Some(source),
            Self::OperationFailure { source, .. }
            | Self::ControlWrapperFailed { source, .. }
            | Self::OperationCleanupPending { source }
            | Self::AfterEffect { source, .. } => source.operation_error(),
            Self::OperationAndCleanup { primary, .. } => primary.operation_error(),
            #[cfg(feature = "plan")]
            Self::PlanInterrupted { source, .. } => source.operation_error(),
            _ => None,
        }
    }

    /// Borrow a creation receipt verified before a later failure.
    #[must_use]
    pub fn creation_evidence(&self) -> Option<&CreationReceipt> {
        match self {
            Self::CoreOperation { source } => source.creation_evidence(),
            Self::OperationFailure {
                receipt, source, ..
            } => receipt.as_deref().or_else(|| source.creation_evidence()),
            #[cfg(feature = "plan")]
            Self::PlanInterrupted { source, .. } => source.creation_evidence(),
            Self::OperationAndCleanup { primary, .. } => primary.creation_evidence(),
            Self::OperationCleanupPending { source } | Self::AfterEffect { source, .. } => {
                source.creation_evidence()
            }
            _ => None,
        }
    }

    /// Borrow the receipt for an acknowledged session creation.
    #[must_use]
    pub fn creation_receipt(&self) -> Option<&CreatedSession> {
        self.creation_evidence()
            .and_then(CreationReceipt::as_session)
    }

    /// Borrow the receipt for an acknowledged window creation.
    #[must_use]
    pub fn created_window(&self) -> Option<&CreatedWindow> {
        self.creation_evidence()
            .and_then(CreationReceipt::as_window)
    }

    /// Borrow the receipt for an acknowledged pane split.
    #[must_use]
    pub fn created_pane(&self) -> Option<&CreatedPane> {
        self.creation_evidence().and_then(CreationReceipt::as_pane)
    }

    /// Return the effect evidence for a shared typed operation failure.
    ///
    /// `None` means the error comes from the legacy object API and carries no
    /// shared-operation receipt contract. Unknown or acknowledged mutations
    /// must not be replayed automatically.
    #[must_use]
    pub fn operation_effect(&self) -> Option<Effect> {
        match self {
            Self::CaptureRangeChanged => Some(Effect::Observation),
            Self::CoreOperation { source } => Some(source.effect()),
            Self::OperationFailure { effect, .. } => Some(*effect),
            Self::ControlWrapperFailed { source, .. } => {
                source.operation_effect().or(Some(Effect::NotSubmitted))
            }
            #[cfg(feature = "plan")]
            Self::PlanInterrupted { source, .. } => source.operation_effect(),
            Self::OperationAndCleanup { primary, .. } => primary.operation_effect(),
            Self::OperationCleanupPending { source } | Self::AfterEffect { source, .. } => {
                source.operation_effect()
            }
            _ => None,
        }
    }
}

impl From<crate::Error> for Error {
    fn from(source: crate::Error) -> Self {
        match source {
            crate::Error::CaptureRangeChanged => Self::CaptureRangeChanged,
            source => Self::CoreOperation {
                source: std::sync::Arc::new(source),
            },
        }
    }
}

pub(super) fn core_version(error: &crate::Error) -> Option<&crate::VersionError> {
    use crate::Error as CoreError;
    match error {
        CoreError::Version(version) => Some(version),
        CoreError::CollectionInterrupted { primary, .. }
        | CoreError::Cleanup { primary, .. }
        | CoreError::CleanupPending(primary) => core_version(primary),
        CoreError::AdmissionFailed { source }
        | CoreError::ObservationFailed { source, .. }
        | CoreError::CreationInterrupted { source, .. } => core_version(source),
        _ => None,
    }
}

pub(super) fn core_kind(error: &crate::Error) -> ErrorKind {
    use crate::Error as CoreError;
    if error.effect() == Effect::Created {
        return ErrorKind::PartialEffect;
    }
    match error {
        CoreError::Version(version) => match version.as_ref() {
            crate::VersionError::InvalidVersionOutput { .. } => ErrorKind::Decode,
            _ => ErrorKind::UnsupportedVersion,
        },
        CoreError::Busy { .. }
        | CoreError::Command { .. }
        | CoreError::CaptureRangeChanged
        | CoreError::JoinedCaptureHook
        | CoreError::SessionNameInUse
        | CoreError::WindowIndexInUse { .. } => ErrorKind::Refused,
        CoreError::BeforeSpawn
        | CoreError::Deadline
        | CoreError::LateObservation { .. }
        | CoreError::LateCreation { receipt: None } => ErrorKind::Timeout,
        CoreError::UnsupportedVersion => ErrorKind::UnsupportedVersion,
        CoreError::ServerGone => ErrorKind::ServerGone,
        CoreError::Spawn(_) => ErrorKind::Unreachable,
        CoreError::SnapshotRow(_)
        | CoreError::AfterCreate
        | CoreError::CreationFollowup { receipt: None, .. }
        | CoreError::InvalidKey
        | CoreError::FramedRead
        | CoreError::UnconfirmedCreation { .. } => ErrorKind::Decode,
        CoreError::WrongEndpoint
        | CoreError::InvalidRequestTimeout
        | CoreError::InvalidSessionName
        | CoreError::InvalidSessionOperand => ErrorKind::InvalidInput,
        CoreError::PaneNotFound(_) | CoreError::StalePane => ErrorKind::ObjectGone,
        CoreError::ObservationFailed { source, .. } | CoreError::AdmissionFailed { source } => {
            core_kind(source)
        }
        CoreError::CollectionInterrupted { primary, .. }
        | CoreError::Cleanup { primary, .. }
        | CoreError::CleanupPending(primary) => core_kind(primary),
        _ => ErrorKind::Transport,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn wait_timeouts_preserve_cleanup_and_decode_failures() {
        use crate::{CommandKind, Error as CoreError};

        let observed = |source| {
            Error::from(CoreError::ObservationFailed {
                operation: CommandKind::ServerGeneration,
                source: Box::new(source),
            })
        };
        for elapsed in [
            CoreError::BeforeSpawn,
            CoreError::Deadline,
            CoreError::LateObservation {
                operation: CommandKind::ServerGeneration,
            },
        ] {
            assert!(observed(elapsed).is_wait_timeout());
        }
        assert!(!observed(CoreError::FramedRead).is_wait_timeout());
        let pending = observed(CoreError::CleanupPending(Box::new(CoreError::Deadline)));
        assert_eq!(pending.kind(), ErrorKind::Timeout);
        assert!(!pending.is_wait_timeout());
        let combined = Error::after_cleanup::<()>(
            Err(observed(CoreError::Deadline)),
            Err(Error::ShutdownPending),
        )
        .unwrap_err();
        assert!(!combined.is_wait_timeout());
    }

    #[test]
    fn unidentified_creation_never_becomes_a_partial_effect_or_transient_error() {
        use crate::Error as CoreError;

        for (source, kind) in [
            (CoreError::AfterCreate, ErrorKind::Decode),
            (CoreError::SessionNameInUse, ErrorKind::Refused),
            (CoreError::WindowIndexInUse { index: 7 }, ErrorKind::Refused),
            (
                CoreError::CreationFollowup {
                    receipt: None,
                    status: Some(1),
                    late: false,
                },
                ErrorKind::Decode,
            ),
            (
                CoreError::LateCreation { receipt: None },
                ErrorKind::Timeout,
            ),
        ] {
            let error = Error::from(source);
            assert_eq!(error.kind(), kind);
            assert_eq!(error.operation_effect(), Some(Effect::Unknown));
            assert!(error.creation_receipt().is_none());
            assert!(!error.is_transient());
        }
    }

    #[test]
    fn completed_cleanup_retains_each_typed_failure_and_creation_receipt() {
        assert_eq!(Error::after_cleanup(Ok(7), Ok(())).unwrap(), 7);
        assert!(matches!(
            Error::after_cleanup::<()>(Ok(()), Err(Error::ShutdownPending)),
            Err(Error::ShutdownPending)
        ));
        let receipt = crate::NewSession::new("work")
            .decode(Path::new("/example/socket"), b"123 456 %7 $8 @9\n")
            .unwrap();
        let primary = || {
            Error::from(crate::Error::CreationFollowup {
                receipt: Some(Box::new(receipt.clone().into())),
                status: Some(1),
                late: false,
            })
        };
        let original = Error::after_cleanup::<()>(Err(primary()), Ok(())).unwrap_err();
        assert_eq!(original.creation_receipt(), Some(&receipt));
        assert!(matches!(original, Error::CoreOperation { .. }));
        let combined =
            Error::after_cleanup::<()>(Err(primary()), Err(Error::ShutdownPending)).unwrap_err();
        assert_eq!(combined.creation_receipt(), Some(&receipt));
        let Error::OperationAndCleanup { primary, cleanup } = combined else {
            panic!("both failures must survive");
        };
        assert!(matches!(*primary, Error::CoreOperation { .. }));
        assert!(matches!(*cleanup, Error::ShutdownPending));
    }

    #[test]
    fn error_footprints_stay_within_64_bytes() {
        assert!(size_of::<crate::Error>() <= 64);
        assert!(size_of::<Result<(), crate::Error>>() <= 64);
    }

    #[test]
    fn temporary_server_errors_convert_via_question_mark_and_redact_paths() {
        use crate::{TemporaryServerError, TemporaryServerErrorKind};
        use std::error::Error as StdError;

        fn propagate(error: TemporaryServerError) -> Result<(), Error> {
            Err(error)?;
            Ok(())
        }

        let cases = [
            (
                TemporaryServerErrorKind::FilesystemSetupFailed,
                ErrorKind::Transport,
            ),
            (
                TemporaryServerErrorKind::SocketPathTooLong,
                ErrorKind::InvalidInput,
            ),
            (
                TemporaryServerErrorKind::ExecutableNotFound,
                ErrorKind::Unreachable,
            ),
            (
                TemporaryServerErrorKind::DaemonSpawnFailed,
                ErrorKind::Transport,
            ),
            (
                TemporaryServerErrorKind::DaemonExited,
                ErrorKind::ServerGone,
            ),
            (
                TemporaryServerErrorKind::ReadinessProbeFailed,
                ErrorKind::Transport,
            ),
            (
                TemporaryServerErrorKind::DaemonPidMismatch,
                ErrorKind::Transport,
            ),
            (
                TemporaryServerErrorKind::StartupTimedOut,
                ErrorKind::Timeout,
            ),
            (
                TemporaryServerErrorKind::ShutdownFailed,
                ErrorKind::Transport,
            ),
            (
                TemporaryServerErrorKind::CleanupFailed,
                ErrorKind::Transport,
            ),
        ];

        assert!(size_of::<TemporaryServerError>() <= 16);
        assert!(size_of::<Error>() <= 64);
        assert!(size_of::<Result<(), Error>>() <= 64);

        let socket = Path::new("/tmp/libtmux-rs-test/sentinel-private-dir/socket");
        for (temp_kind, expected_kind) in cases {
            let inner = TemporaryServerError::at(temp_kind, "sentinel-stage").retained_at(socket);
            let outer = propagate(inner).unwrap_err();
            assert_eq!(outer.kind(), expected_kind);
            assert!(!outer.is_transient());
            assert!(!outer.is_object_gone());

            let source = StdError::source(&outer)
                .and_then(|source| source.downcast_ref::<TemporaryServerError>())
                .expect("driver::Error exposes TemporaryServerError via source()");
            assert_eq!(source.kind(), temp_kind);
            assert_eq!(source.stage(), Some("sentinel-stage"));
            assert_eq!(
                source.retained_directory(),
                Some(Path::new("/tmp/libtmux-rs-test/sentinel-private-dir"))
            );
            for rendered in [outer.to_string(), format!("{outer:?}")] {
                assert!(!rendered.contains("sentinel-private-dir"), "{rendered}");
            }
        }
    }
}
