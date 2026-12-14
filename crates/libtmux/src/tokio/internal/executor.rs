use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};

use crate::tokio::Error;
use crate::tokio::command::{CommandRequest, CommandResult};

type BoxedDispatch = Pin<Box<dyn Future<Output = Result<CommandResult, Error>> + Send + 'static>>;
type BoxedShutdown = Pin<Box<dyn Future<Output = Result<(), Error>> + Send + 'static>>;

#[must_use = "dispatch futures do nothing unless awaited"]
pub(in crate::tokio) struct DispatchFuture(BoxedDispatch);

impl DispatchFuture {
    pub(in crate::tokio) fn new(
        future: impl Future<Output = Result<CommandResult, Error>> + Send + 'static,
    ) -> Self {
        Self(Box::pin(future))
    }
}

impl Future for DispatchFuture {
    type Output = Result<CommandResult, Error>;

    fn poll(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Self::Output> {
        self.0.as_mut().poll(context)
    }
}

/// The span one dispatch runs in, from admission to its outcome.
///
/// No field may carry an argument: a sensitive one would reach every
/// subscriber. Without the `tracing` feature this is empty and [`Self::run`]
/// adds nothing to the dispatch.
pub(in crate::tokio) struct DispatchSpan {
    #[cfg(feature = "tracing")]
    span: tracing::Span,
}

impl DispatchSpan {
    /// Open the span before `request` is consumed.
    pub(in crate::tokio) fn new(request: &CommandRequest, transport: &'static str) -> Self {
        #[cfg(not(feature = "tracing"))]
        let _ = (request, transport);
        Self {
            #[cfg(feature = "tracing")]
            span: tracing::debug_span!(
                "tmux_command",
                request_id = request.request_id().get(),
                subcommand = request.summary().subcommand(),
                transport,
                outcome = tracing::field::Empty,
                error_kind = tracing::field::Empty,
                submission = tracing::field::Empty,
                effect = tracing::field::Empty,
            ),
        }
    }

    /// Run `future` inside the span and record how it ended.
    #[cfg_attr(
        not(feature = "tracing"),
        allow(clippy::unused_self, reason = "the span is compiled out")
    )]
    pub(in crate::tokio) fn run(
        self,
        future: impl Future<Output = Result<CommandResult, Error>> + Send + 'static,
    ) -> DispatchFuture {
        #[cfg(feature = "tracing")]
        {
            use tracing::Instrument as _;

            let mut outcome = OutcomeRecorder {
                span: self.span.clone(),
                recorded: false,
            };
            DispatchFuture::new(
                async move {
                    let result = future.await;
                    outcome.record(&result);
                    result
                }
                .instrument(self.span),
            )
        }
        #[cfg(not(feature = "tracing"))]
        DispatchFuture::new(future)
    }
}

/// Records a dispatch's outcome once, or `cancelled` if it is dropped first.
#[cfg(feature = "tracing")]
struct OutcomeRecorder {
    span: tracing::Span,
    recorded: bool,
}

#[cfg(feature = "tracing")]
impl OutcomeRecorder {
    fn record(&mut self, result: &Result<CommandResult, Error>) {
        match result {
            Ok(result) if result.success() => self.span.record("outcome", "success"),
            Ok(_) => self.span.record("outcome", "exit"),
            Err(error) => self
                .span
                .record("outcome", "error")
                .record("error_kind", tracing::field::debug(error.kind())),
        };
        match result {
            Ok(_) => self.span.record("submission", "acknowledged"),
            Err(error) => {
                let effect = error.operation_effect();
                if let Some(effect) = effect {
                    self.span.record("effect", tracing::field::debug(effect));
                }
                let before_dispatch = effect == Some(libtmux_core::Effect::NotSubmitted)
                    || matches!(
                        error,
                        Error::InvalidCommandInput { .. }
                            | Error::ParkedLimitExceeded { .. }
                            | Error::Timeout {
                                before_dispatch: true,
                                ..
                            }
                    );
                self.span.record(
                    "submission",
                    if before_dispatch {
                        "not_submitted"
                    } else {
                        "unknown"
                    },
                )
            }
        };
        self.recorded = true;
    }
}

#[cfg(feature = "tracing")]
impl Drop for OutcomeRecorder {
    fn drop(&mut self) {
        if !self.recorded {
            self.span
                .record("outcome", "cancelled")
                .record("submission", "unknown");
        }
    }
}

#[must_use = "shutdown futures do nothing unless awaited"]
pub(in crate::tokio) struct ShutdownFuture(BoxedShutdown);

impl ShutdownFuture {
    pub(in crate::tokio) fn new(
        future: impl Future<Output = Result<(), Error>> + Send + 'static,
    ) -> Self {
        Self(Box::pin(future))
    }
}

impl Future for ShutdownFuture {
    type Output = Result<(), Error>;

    fn poll(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Self::Output> {
        self.0.as_mut().poll(context)
    }
}

/// How a built command reaches tmux.
///
/// Not every path to tmux comes through here, and the exception matters when
/// reasoning about what installing an executor changes:
/// [`crate::tokio::internal::core::Core::spawn_control`] builds a `CommandRequest`
/// and then hands it to [`crate::tokio::internal::process::PersistentChild::spawn`]
/// directly, using the launch context rather than this trait. A control-mode
/// connection is a long-lived child with its own protocol on its pipes, not a
/// request with one answer, so it has nothing to return through
/// `DispatchFuture`. The consequence: opening a connection always forks tmux,
/// including the connection that a `ControlModeExecutor` then dispatches over.
pub(in crate::tokio) trait Executor: Send + Sync + 'static {
    #[cfg(feature = "control-mode")]
    fn native_server(&self) -> Option<&crate::tokio::Server> {
        None
    }
    #[cfg(feature = "control-mode")]
    fn control_line_limit(&self) -> Option<usize> {
        None
    }
    #[cfg(feature = "control-mode")]
    fn checked_control_version(&self) -> Option<&crate::tokio::TmuxVersion> {
        None
    }
    fn execute(&self, request: CommandRequest) -> DispatchFuture;

    fn execute_until(
        &self,
        request: CommandRequest,
        deadline: Option<tokio::time::Instant>,
        budget: std::time::Duration,
    ) -> DispatchFuture {
        let id = request.request_id();
        let summary = request.summary().clone();
        let dispatch = self.execute(request);
        DispatchFuture::new(async move {
            super::support::versions::within(dispatch, deadline, id, &summary, budget, false).await
        })
    }

    fn execute_operation(
        &self,
        request: CommandRequest,
        _operation: super::operation::OperationContext,
    ) -> DispatchFuture {
        DispatchSpan::new(&request, "typed-operation").run(async move {
            Err(super::operation::OperationContext::before_dispatch(
                Error::invalid_command_input(
                    request.request_id().get(),
                    "typed operation requires native subprocess dispatch",
                ),
            ))
        })
    }

    fn scope_tracker(&self) -> Option<&std::sync::Arc<super::scoped::ScopeTracker>> {
        None
    }

    /// Reject new work without waiting for running clients to exit.
    #[cfg(not(test))]
    fn close_admission(&self);

    #[cfg(test)]
    fn close_admission(&self) {}

    fn shutdown(&self) -> ShutdownFuture;

    #[cfg(feature = "control-mode")]
    fn is_closed(&self) -> bool {
        false
    }

    /// Whether this executor dispatches a text line rather than an argv.
    ///
    /// Asked before a request is built, so the line is rendered only for the
    /// one transport that reads it. A subprocess executor pays nothing.
    #[cfg(feature = "control-mode")]
    fn renders_control_line(&self) -> bool {
        false
    }
}
