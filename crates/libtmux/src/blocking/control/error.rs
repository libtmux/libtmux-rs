use std::fmt;
use std::sync::Arc;

use libtmux_core::{
    Effect, Error,
    control::{ControlCommandRefusal, ControlFault},
    supervision::CleanupErrors,
};

/// A persistent-client failure retaining submission and cleanup evidence.
///
/// Reply bytes are never included in this error's diagnostics.
///
/// # Examples
///
/// ```
/// use libtmux::blocking::control::ControlError;
/// use libtmux::{Effect, OperationError};
///
/// let error = ControlError::from(OperationError::BeforeSpawn);
/// assert_eq!(error.effect(), Effect::NotSubmitted);
/// assert!(error.fault().is_none());
/// assert!(!error.is_cleanup_pending());
/// ```
#[derive(Clone, Debug)]
pub struct ControlError(Arc<Failure>);

#[derive(Debug)]
enum Failure {
    Admission(ControlError),
    Core(Arc<Error>),
    GenerationChanged {
        expected: libtmux_core::ServerGeneration,
        found: libtmux_core::ServerGeneration,
    },
    Policy(ControlCommandRefusal),
    Requirement(libtmux_core::driver::feature_policy::RequirementError),
    Native {
        source: Arc<std::io::Error>,
        effect: Effect,
    },
    Protocol {
        fault: ControlFault,
        effect: Effect,
    },
    Cleanup {
        primary: ControlError,
        errors: CleanupErrors,
    },
    CleanupPending(ControlError),
    Wrapper {
        executable: std::path::PathBuf,
        primary: ControlError,
    },
}

impl ControlError {
    /// Whether a caller's command may have reached tmux.
    #[must_use]
    pub fn effect(&self) -> Effect {
        match self.0.as_ref() {
            Failure::Admission(_) | Failure::Policy(_) | Failure::Requirement(_) => {
                Effect::NotSubmitted
            }
            Failure::Core(error) => error.effect(),
            Failure::GenerationChanged { .. } => Effect::NotSubmitted,
            Failure::Native { effect, .. } | Failure::Protocol { effect, .. } => *effect,
            Failure::Cleanup { primary, .. }
            | Failure::CleanupPending(primary)
            | Failure::Wrapper { primary, .. } => primary.effect(),
        }
    }

    /// The protocol or admission cause, if this failure has one.
    #[must_use]
    pub fn fault(&self) -> Option<ControlFault> {
        match self.0.as_ref() {
            Failure::Protocol { fault, .. } => Some(*fault),
            Failure::Admission(primary)
            | Failure::Cleanup { primary, .. }
            | Failure::CleanupPending(primary)
            | Failure::Wrapper { primary, .. } => primary.fault(),
            _ => None,
        }
    }

    /// Why the public command was refused before occupying a request slot.
    #[must_use]
    pub fn policy_refusal(&self) -> Option<ControlCommandRefusal> {
        match self.0.as_ref() {
            Failure::Policy(refusal) => Some(*refusal),
            Failure::Admission(primary)
            | Failure::Cleanup { primary, .. }
            | Failure::CleanupPending(primary)
            | Failure::Wrapper { primary, .. } => primary.policy_refusal(),
            _ => None,
        }
    }

    /// Failed signal and reap operations, when cleanup reported them.
    #[must_use]
    pub fn cleanup_errors(&self) -> Option<&CleanupErrors> {
        fn core(error: &Error) -> Option<&CleanupErrors> {
            match error {
                Error::Cleanup { errors, .. } => Some(errors),
                Error::CleanupPending(source)
                | Error::AdmissionFailed { source }
                | Error::ObservationFailed { source, .. }
                | Error::CreationInterrupted { source, .. } => core(source),
                _ => None,
            }
        }
        match self.0.as_ref() {
            Failure::Cleanup { errors, .. } => Some(errors),
            Failure::Core(error) => core(error),
            Failure::Admission(primary)
            | Failure::CleanupPending(primary)
            | Failure::Wrapper { primary, .. } => primary.cleanup_errors(),
            _ => None,
        }
    }

    /// Whether bounded reporting ended while the child was still being reclaimed.
    #[must_use]
    pub fn is_cleanup_pending(&self) -> bool {
        fn core(error: &Error) -> bool {
            match error {
                Error::CleanupPending(_) => true,
                Error::Cleanup {
                    primary: source, ..
                }
                | Error::AdmissionFailed { source }
                | Error::ObservationFailed { source, .. }
                | Error::CreationInterrupted { source, .. } => core(source),
                _ => false,
            }
        }
        match self.0.as_ref() {
            Failure::CleanupPending(_) => true,
            Failure::Core(error) => core(error),
            Failure::Admission(primary)
            | Failure::Cleanup { primary, .. }
            | Failure::Wrapper { primary, .. } => primary.is_cleanup_pending(),
            _ => false,
        }
    }

    pub(super) fn protocol(fault: ControlFault, submitted: bool) -> Self {
        Self(Arc::new(Failure::Protocol {
            fault,
            effect: stage(submitted),
        }))
    }

    pub(super) fn generation_changed(
        expected: libtmux_core::ServerGeneration,
        found: libtmux_core::ServerGeneration,
    ) -> Self {
        Self(Arc::new(Failure::GenerationChanged { expected, found }))
    }

    pub(super) fn after(
        self,
        primary: crate::blocking::ObjectError,
    ) -> crate::blocking::ObjectError {
        let pending = self.is_cleanup_pending();
        let primary = if self.cleanup_errors().is_some() {
            crate::blocking::ObjectError::OperationAndCleanup {
                primary: Box::new(primary),
                cleanup: Box::new(self.into()),
            }
        } else {
            primary
        };
        if pending {
            crate::blocking::ObjectError::OperationCleanupPending {
                source: Box::new(primary),
            }
        } else {
            primary
        }
    }

    pub(super) fn native(source: std::io::Error, submitted: bool) -> Self {
        Self(Arc::new(Failure::Native {
            source: Arc::new(source),
            effect: stage(submitted),
        }))
    }

    pub(super) fn cleanup(self, errors: CleanupErrors) -> Self {
        Self(Arc::new(Failure::Cleanup {
            primary: self,
            errors,
        }))
    }

    pub(super) fn pending(self) -> Self {
        Self(Arc::new(Failure::CleanupPending(self)))
    }

    pub(super) fn with_wrapper(self, path: Option<&std::path::Path>) -> Self {
        match path {
            Some(executable) => Self(Arc::new(Failure::Wrapper {
                executable: executable.to_owned(),
                primary: self,
            })),
            None => self,
        }
    }

    pub(super) fn before_submission(self) -> Self {
        Self(Arc::new(Failure::Admission(self)))
    }
}

const fn stage(submitted: bool) -> Effect {
    if submitted {
        Effect::Unknown
    } else {
        Effect::NotSubmitted
    }
}

impl From<Error> for ControlError {
    fn from(error: Error) -> Self {
        Self(Arc::new(Failure::Core(Arc::new(error))))
    }
}

impl From<ControlCommandRefusal> for ControlError {
    fn from(refusal: ControlCommandRefusal) -> Self {
        Self(Arc::new(Failure::Policy(refusal)))
    }
}

impl From<libtmux_core::driver::feature_policy::RequirementError> for ControlError {
    fn from(error: libtmux_core::driver::feature_policy::RequirementError) -> Self {
        Self(Arc::new(Failure::Requirement(error)))
    }
}

impl From<ControlError> for crate::blocking::ObjectError {
    fn from(error: ControlError) -> Self {
        fn staged(
            primary: crate::blocking::ObjectError,
            effect: Effect,
        ) -> crate::blocking::ObjectError {
            crate::blocking::ObjectError::OperationFailure {
                effect,
                receipt: None,
                source: Box::new(primary),
            }
        }
        fn cleanup(errors: CleanupErrors) -> crate::blocking::ObjectError {
            Error::Cleanup {
                primary: Box::new(Error::Shutdown("control child cleanup failed".into())),
                errors,
            }
            .into()
        }
        match error.0.as_ref() {
            Failure::Core(source) => Self::CoreOperation {
                source: Arc::clone(source),
            },
            Failure::GenerationChanged { expected, found } => staged(
                Self::ServerGenerationChanged {
                    expected: *expected,
                    found: *found,
                },
                Effect::NotSubmitted,
            ),
            Failure::Admission(primary) => staged(primary.clone().into(), Effect::NotSubmitted),
            Failure::Requirement(error) => error.clone().into(),
            Failure::Policy(refusal) => match refusal {
                ControlCommandRefusal::BlockingCommand => Self::control_mode_blocking(),
                ControlCommandRefusal::InvalidSubscriptionName => {
                    Self::control_mode_invalid_subscription()
                }
                _ => Self::control_mode_unrepresentable(),
            },
            Failure::Native { source, effect } => {
                let cause = source.raw_os_error().map_or_else(
                    || std::io::Error::new(source.kind(), Arc::clone(source)),
                    std::io::Error::from_raw_os_error,
                );
                staged(
                    Self::from_control_mode(
                        crate::blocking::ControlModeErrorKind::Transport,
                        Some(cause),
                    ),
                    *effect,
                )
            }
            Failure::Protocol { fault, effect } => {
                staged(Self::ControlProtocol { fault: *fault }, *effect)
            }
            Failure::Cleanup { primary, errors } => {
                let copy = |error: &std::io::Error| {
                    error.raw_os_error().map_or_else(
                        || std::io::Error::new(error.kind(), "control cleanup failed"),
                        std::io::Error::from_raw_os_error,
                    )
                };
                Self::OperationAndCleanup {
                    primary: Box::new(primary.clone().into()),
                    cleanup: Box::new(cleanup(CleanupErrors {
                        kill: errors.kill.as_ref().map(copy),
                        reap: errors.reap.as_ref().map(copy),
                    })),
                }
            }
            Failure::CleanupPending(primary) => Self::OperationCleanupPending {
                source: Box::new(primary.clone().into()),
            },
            Failure::Wrapper {
                executable,
                primary,
            } => Self::from(primary.clone()).with_control_wrapper(Some(executable)),
        }
    }
}

impl fmt::Display for ControlError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0.as_ref() {
            Failure::Wrapper { .. } => {
                crate::blocking::ObjectError::from(self.clone()).fmt(formatter)
            }
            Failure::Admission(error) => error.fmt(formatter),
            Failure::Core(error) => error.fmt(formatter),
            Failure::GenerationChanged { expected, found } => {
                crate::blocking::ObjectError::ServerGenerationChanged {
                    expected: *expected,
                    found: *found,
                }
                .fmt(formatter)
            }
            Failure::Requirement(error) => error.fmt(formatter),
            Failure::Policy(refusal) => refusal.fmt(formatter),
            Failure::Native { .. } => formatter.write_str("native control transport failed"),
            Failure::Protocol { fault, .. } => fault.fmt(formatter),
            Failure::Cleanup { primary, .. } => {
                write!(formatter, "{primary}; control cleanup failed")
            }
            Failure::CleanupPending(primary) => {
                write!(formatter, "{primary}; control cleanup is still pending")
            }
        }
    }
}

impl std::error::Error for ControlError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(match self.0.as_ref() {
            Failure::Admission(error) => error,
            Failure::Core(error) => error.as_ref(),
            Failure::GenerationChanged { .. } => return None,
            Failure::Requirement(error) => error,
            Failure::Policy(refusal) => refusal,
            Failure::Native { source, .. } => source.as_ref(),
            Failure::Protocol { fault, .. } => fault,
            Failure::Cleanup { primary, .. }
            | Failure::CleanupPending(primary)
            | Failure::Wrapper { primary, .. } => primary,
        })
    }
}
