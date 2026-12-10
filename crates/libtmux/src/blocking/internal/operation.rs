//! Native execution of ordinary, daemon-bound observations.

use std::ffi::OsString;
use std::time::Instant;

use libtmux_core::driver::ProcessStatus;
use libtmux_core::{Command, CommandKind, CommandSummary, CreationNonce};

use super::core::Core;
use crate::blocking::{ActiveRequest, CommandResult, ObjectError};

#[derive(Clone, Copy)]
pub(in crate::blocking) struct OperationContext {
    deadline: Option<Instant>,
}

impl OperationContext {
    pub(in crate::blocking) const fn observation(deadline: Option<Instant>) -> Self {
        Self { deadline }
    }
}

pub(in crate::blocking) fn nonce() -> Result<CreationNonce, ObjectError> {
    crate::blocking::random_nonce().map_err(Into::into)
}

impl Core {
    pub(in crate::blocking) fn require_same_server(
        &self,
        other: &libtmux_core::ServerIdentity,
        operation: &'static str,
    ) -> Result<(), ObjectError> {
        if other == self.configuration().identity() {
            Ok(())
        } else {
            Err(ObjectError::server_mismatch(operation))
        }
    }

    pub(in crate::blocking) fn execute_operation(
        &self,
        arguments: Vec<OsString>,
        summary: CommandSummary,
        operation: OperationContext,
    ) -> Result<(CommandResult, bool), ObjectError> {
        let options = self.request(operation.deadline)?;
        let (version, _) = self
            .qualified_version(&options, false)
            .map_err(|error| error.during_read(observation_kind(&summary)))?;
        self.collect_observation(
            version.fence_ordinary_argv(self.fence_generation(arguments)),
            summary,
            options,
        )
    }

    pub(in crate::blocking) fn fence_generation(&self, arguments: Vec<OsString>) -> Vec<OsString> {
        let Some(generation) = self.expected_generation() else {
            return arguments;
        };
        let mut args = vec!["-N".into()];
        let (flags, commands) = arguments.split_at(
            arguments
                .iter()
                .take_while(|arg| *arg == "-N" || *arg == "-C")
                .count(),
        );
        args.extend(flags.iter().filter(|arg| *arg != "-N").cloned());
        generation.queue_guard().extend_argv(&mut args);
        args.push(";".into());
        args.extend_from_slice(commands);
        args
    }

    pub(in crate::blocking) fn execute_guarded_observation(
        &self,
        arguments: Vec<OsString>,
        summary: CommandSummary,
        operation: OperationContext,
    ) -> Result<(CommandResult, bool), ObjectError> {
        self.collect_observation(arguments, summary, self.request(operation.deadline)?)
    }

    fn collect_observation(
        &self,
        arguments: Vec<OsString>,
        summary: CommandSummary,
        options: ActiveRequest,
    ) -> Result<(CommandResult, bool), ObjectError> {
        let request = self.next_request_id();
        let kind = observation_kind(&summary);
        let (out, late) = self
            .output(arguments, options, None)
            .map_err(|error| error.during_read(kind))?;
        Ok((
            CommandResult::new(
                request,
                summary,
                ProcessStatus::from_exit_status(out.status),
                out.stdout,
                out.stderr,
            ),
            late,
        ))
    }

    pub(in crate::blocking) fn kill_server(&self) -> Result<CommandResult, ObjectError> {
        let options = self.request(self.operation_deadline())?;
        let command = Command::new("kill-server");
        let version = match self.qualified_version(&options, false) {
            Ok((version, _)) => version,
            Err(libtmux_core::Error::ServerGone) if self.expected_generation().is_none() => {
                return Ok(CommandResult::new(
                    self.next_request_id(),
                    command.summary(),
                    ProcessStatus::from_block_outcome(true),
                    Vec::new(),
                    Vec::new(),
                ));
            }
            Err(error) => return Err(error.into()),
        };
        let mut args = vec!["-N".into()];
        if let Some(generation) = self.expected_generation() {
            generation.queue_guard().extend_argv(&mut args);
            args.push(";".into());
        }
        command.extend_argv(&mut args);
        let request = self.next_request_id();
        let (out, late) = self.output(version.fence_ordinary_argv(args), options, None)?;
        if late {
            return Err(libtmux_core::Error::Deadline.into());
        }
        Ok(CommandResult::new(
            request,
            command.summary(),
            ProcessStatus::from_exit_status(out.status),
            out.stdout,
            out.stderr,
        ))
    }
}

fn observation_kind(summary: &CommandSummary) -> CommandKind {
    if summary.subcommand() == "capture-pane" {
        CommandKind::CapturePane
    } else {
        CommandKind::ListPanes
    }
}
