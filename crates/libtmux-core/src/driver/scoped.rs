use std::fmt;

use super::Error;

/// A scoped resource's creation, operation, or cleanup failure.
///
/// Session, window and pane scopes use [`Error`] for creation and cleanup.
/// Their cleanup failures carry [`Error::AfterEffect`] because creation succeeded.
/// A private server scope uses its own lifecycle error for `C`. The operation
/// can return any error `E`, including one with no conversion from `C`.
/// [`Self::Cleanup`] retains the operation's own result too: it already
/// computed `T` when cleanup failed, and matching the variant is the only way
/// to reach it, since the outer `Result` is `Err` either way.
///
/// Match the variants without trait bounds. Formatting needs the corresponding
/// traits on the values shown. Only creation and cleanup failures appear
/// in the error chain.
///
/// [`std::error::Error::source`] exposes the cleanup error in
/// [`Self::Cleanup`] and [`Self::OperationAndCleanup`], and the creation
/// error in [`Self::Creation`]. It never exposes the operation error: `E`
/// need not implement [`std::error::Error`] at all, so there is no
/// `&(dyn Error + 'static)` to hand back even when `Display` can show it.
/// Match the variant to reach it directly.
///
/// # Examples
///
/// A failed body keeps its own error type, and a failed cleanup retains it:
///
/// ```
/// use libtmux_core::driver::{Error, ScopeError};
///
/// let failed: ScopeError<(), &str> = ScopeError::OperationAndCleanup {
///     operation: "build failed",
///     cleanup: Error::ShutdownPending,
/// };
/// match failed {
///     ScopeError::OperationAndCleanup { operation, cleanup } => {
///         assert_eq!(operation, "build failed");
///         assert!(matches!(cleanup, Error::ShutdownPending));
///     }
///     _ => return Err("both causes should remain available".into()),
/// }
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[non_exhaustive]
pub enum ScopeError<T, E, C = Error> {
    /// The resource could not be created; the operation did not run.
    Creation(
        /// The error returned while creating the scoped resource.
        C,
    ),
    /// The operation failed and cleanup succeeded.
    Operation(
        /// The caller's operation error, kept in its original type and value.
        E,
    ),
    /// The operation succeeded, but cleanup failed after creation.
    Cleanup {
        /// The operation's own result, since the caller cannot reach it any
        /// other way once cleanup fails.
        value: T,
        /// The cleanup error.
        cleanup: C,
    },
    /// The operation and cleanup both failed.
    OperationAndCleanup {
        /// The caller's original operation error.
        operation: E,
        /// The cleanup error.
        cleanup: C,
    },
}

impl<T, E, C> ScopeError<T, E, C> {
    /// Combine a completed operation with the result of releasing its resource.
    ///
    /// # Errors
    ///
    /// Preserves the operation result if cleanup fails and both errors if
    /// the operation also failed.
    pub fn after_cleanup(outcome: Result<T, E>, cleanup: Result<(), C>) -> Result<T, Self> {
        match (outcome, cleanup) {
            (outcome, Ok(())) => outcome.map_err(Self::Operation),
            (Ok(value), Err(cleanup)) => Err(Self::Cleanup { value, cleanup }),
            (Err(operation), Err(cleanup)) => Err(Self::OperationAndCleanup { operation, cleanup }),
        }
    }

    /// Take the operation's own error, when the operation is what failed.
    ///
    /// `None` for a creation failure, where the operation never ran, and for
    /// a cleanup-only failure, where it succeeded.
    ///
    /// # Examples
    ///
    /// ```
    /// use libtmux_core::driver::ScopeError;
    ///
    /// let failed: ScopeError<(), _> = ScopeError::Operation("no route");
    /// assert_eq!(failed.into_operation(), Some("no route"));
    /// ```
    pub fn into_operation(self) -> Option<E> {
        match self {
            Self::Operation(operation) | Self::OperationAndCleanup { operation, .. } => {
                Some(operation)
            }
            Self::Creation(_) | Self::Cleanup { .. } => None,
        }
    }

    /// Take the value the operation produced before cleanup failed.
    ///
    /// `None` unless the operation succeeded, which is the one case where a
    /// result would otherwise be lost: the outer `Result` is `Err` either way.
    pub fn into_value(self) -> Option<T> {
        match self {
            Self::Cleanup { value, .. } => Some(value),
            Self::Creation(_) | Self::Operation(_) | Self::OperationAndCleanup { .. } => None,
        }
    }

    /// Borrow the tmux error from creation or cleanup.
    ///
    /// `None` for [`Self::Operation`], whose `E` is the caller's own type.
    ///
    /// # Examples
    ///
    /// ```
    /// use libtmux_core::driver::ScopeError;
    ///
    /// let failed: ScopeError<(), &str> = ScopeError::Operation("no route");
    /// assert!(failed.tmux_error().is_none());
    /// ```
    #[must_use]
    pub const fn tmux_error(&self) -> Option<&C> {
        match self {
            Self::Creation(error)
            | Self::Cleanup { cleanup: error, .. }
            | Self::OperationAndCleanup { cleanup: error, .. } => Some(error),
            Self::Operation(_) => None,
        }
    }
}

impl<T, C: Into<Error>> ScopeError<T, Error, C> {
    /// Flatten a creation, operation, or cleanup failure into [`Error`].
    ///
    /// Use this when the scoped callback already returns [`Error`] and callers
    /// do not need the operation's `T` preserved on cleanup failure.
    ///
    /// # Examples
    ///
    /// ```
    /// use libtmux_core::driver::{Error, ScopeError};
    ///
    /// let error = ScopeError::<(), Error>::Operation(Error::ShutdownPending).into_error();
    /// assert!(matches!(error, Error::ShutdownPending));
    /// ```
    #[must_use]
    pub fn into_error(self) -> Error {
        match self {
            Self::Creation(error) | Self::Cleanup { cleanup: error, .. } => error.into(),
            Self::Operation(error) => error,
            Self::OperationAndCleanup { operation, cleanup } => Error::OperationAndCleanup {
                primary: Box::new(operation),
                cleanup: Box::new(cleanup.into()),
            },
        }
    }
}

impl<T: fmt::Debug, E: fmt::Debug, C: fmt::Debug> fmt::Debug for ScopeError<T, E, C> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Creation(error) => formatter.debug_tuple("Creation").field(error).finish(),
            Self::Operation(error) => formatter.debug_tuple("Operation").field(error).finish(),
            Self::Cleanup { value, cleanup } => formatter
                .debug_struct("Cleanup")
                .field("value", value)
                .field("cleanup", cleanup)
                .finish(),
            Self::OperationAndCleanup { operation, cleanup } => formatter
                .debug_struct("OperationAndCleanup")
                .field("operation", operation)
                .field("cleanup", cleanup)
                .finish(),
        }
    }
}

impl<T, E: fmt::Display, C: fmt::Display> fmt::Display for ScopeError<T, E, C> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Creation(error) => write!(formatter, "scoped resource creation failed: {error}"),
            Self::Operation(error) => write!(formatter, "scoped operation failed: {error}"),
            Self::Cleanup { cleanup, .. } => {
                write!(formatter, "scoped resource cleanup failed: {cleanup}")
            }
            Self::OperationAndCleanup { operation, cleanup } => write!(
                formatter,
                "scoped operation failed: {operation}; cleanup also failed: {cleanup}"
            ),
        }
    }
}

impl<T: fmt::Debug, E: fmt::Debug + fmt::Display, C: std::error::Error + 'static> std::error::Error
    for ScopeError<T, E, C>
{
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Creation(error) => Some(error),
            Self::Cleanup { cleanup, .. } | Self::OperationAndCleanup { cleanup, .. } => {
                Some(cleanup)
            }
            // `E` is not required to implement `Error`, so there is no
            // `&(dyn Error + 'static)` to return here even though `Debug`
            // and `Display` can show it.
            Self::Operation(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{TemporaryServerError, TemporaryServerErrorKind};

    #[test]
    fn into_error_flattens_every_scope_failure_including_temporary_servers() {
        let creation: ScopeError<(), Error, TemporaryServerError> = ScopeError::Creation(
            TemporaryServerError::new(TemporaryServerErrorKind::DaemonExited),
        );
        assert!(matches!(
            creation.into_error(),
            Error::TemporaryServer { source } if source.kind() == TemporaryServerErrorKind::DaemonExited
        ));

        let operation: ScopeError<(), Error> = ScopeError::Operation(Error::ShutdownPending);
        assert!(matches!(operation.into_error(), Error::ShutdownPending));

        let cleanup = ScopeError::Cleanup {
            value: 42_usize,
            cleanup: Error::CaptureRangeChanged,
        };
        assert!(matches!(cleanup.into_error(), Error::CaptureRangeChanged));

        let both: ScopeError<(), Error, TemporaryServerError> = ScopeError::OperationAndCleanup {
            operation: Error::ShutdownPending,
            cleanup: TemporaryServerError::new(TemporaryServerErrorKind::CleanupFailed),
        };
        let Error::OperationAndCleanup { primary, cleanup } = both.into_error() else {
            panic!("expected combined operation and cleanup failure");
        };
        assert!(matches!(*primary, Error::ShutdownPending));
        assert!(matches!(
            *cleanup,
            Error::TemporaryServer { source } if source.kind() == TemporaryServerErrorKind::CleanupFailed
        ));
    }
}
