//! Dispatch onto a control-mode connection instead of a process.
//!
//! Control mode wraps every command in its own `%begin`/`%end` block, so a
//! connection keeps the one property that makes a process worth spawning:
//! each command reports its own outcome. That is what lets the typed API move
//! onto it whole rather than through a separate set of methods.

use std::sync::Arc;

use crate::tokio::command::{CommandRequest, CommandResult, ProcessStatus};
use crate::tokio::control::ControlSender;
use crate::tokio::internal::executor::{DispatchFuture, DispatchSpan, Executor, ShutdownFuture};

/// Runs commands over a connection someone else opened.
pub(in crate::tokio) struct ControlModeExecutor {
    sender: Arc<ControlSender>,
    output_limits: crate::tokio::OutputLimits,
    ordinary: Arc<dyn Executor>,
    native_server: crate::tokio::Server,
}

impl ControlModeExecutor {
    pub(in crate::tokio) fn new(
        sender: ControlSender,
        output_limits: crate::tokio::OutputLimits,
        ordinary: Arc<dyn Executor>,
        native_server: crate::tokio::Server,
    ) -> Self {
        Self {
            sender: Arc::new(sender),
            output_limits,
            ordinary,
            native_server,
        }
    }
}

impl Executor for ControlModeExecutor {
    fn native_server(&self) -> Option<&crate::tokio::Server> {
        Some(&self.native_server)
    }
    fn control_line_limit(&self) -> Option<usize> {
        Some(self.sender.line_limit())
    }
    fn checked_control_version(&self) -> Option<&crate::tokio::TmuxVersion> {
        Some(self.sender.version())
    }
    fn execute(&self, request: CommandRequest) -> DispatchFuture {
        if let Err(error) = request.require_shared_control() {
            return DispatchFuture::new(async move { Err(error) });
        }
        let sender = Arc::clone(&self.sender);
        let ordinary = Arc::clone(&self.ordinary);
        let limits = self.output_limits;
        let span = DispatchSpan::new(&request, "control");
        let request_id = request.request_id();
        let summary = request.summary().clone();
        let sensitive_input = summary.sensitive_argument_count() > 0;
        let commands = request.command_count();
        let line = request.into_control_line();

        span.run(async move {
            if ordinary.is_closed() {
                return Err(crate::tokio::Error::executor_shutdown(
                    request_id.get(),
                    summary,
                ));
            }
            let Some(line) = line else {
                return Err(crate::tokio::Error::control_mode_unrepresentable());
            };
            let block = sender
                .send_line(line, sensitive_input, commands, limits)
                .await?;

            let mut stdout = Vec::new();
            let mut stderr = Vec::new();
            for input in block.blocks() {
                if input.succeeded() {
                    if input.output().len() > limits.stdout_bytes().saturating_sub(stdout.len()) {
                        return Err(crate::tokio::Error::from_output_limit_exceeded(
                            request_id.get(),
                            summary,
                            "stdout",
                            limits.stdout_bytes(),
                        ));
                    }
                    stdout.extend_from_slice(input.output());
                } else {
                    if input.output().len() > limits.stderr_bytes().saturating_sub(stderr.len()) {
                        return Err(crate::tokio::Error::from_output_limit_exceeded(
                            request_id.get(),
                            summary,
                            "stderr",
                            limits.stderr_bytes(),
                        ));
                    }
                    stderr.extend_from_slice(input.output());
                }
            }

            Ok(CommandResult::new(
                request_id,
                summary,
                ProcessStatus::from_block_outcome(block.succeeded()),
                stdout,
                stderr,
            ))
        })
    }

    fn close_admission(&self) {
        self.ordinary.close_admission();
    }

    fn shutdown(&self) -> ShutdownFuture {
        // The borrowed connection keeps its event owner's lifetime.
        self.ordinary.shutdown()
    }

    fn is_closed(&self) -> bool {
        self.ordinary.is_closed()
    }

    fn renders_control_line(&self) -> bool {
        true
    }
}
