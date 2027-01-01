use std::fmt;

use super::{Error, ObjectKind, exit_code_text};

impl From<crate::TemporaryServerError> for Error {
    fn from(source: crate::TemporaryServerError) -> Self {
        Self::TemporaryServer { source }
    }
}

impl fmt::Display for Error {
    #[expect(
        clippy::too_many_lines,
        reason = "exhaustive Display over every Error variant"
    )]
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ControlGap {
                dropped,
                included_pause,
            } => write!(
                formatter,
                "control subscriber missed {dropped} notifications (pause included: {included_pause})"
            ),
            Self::ControlProtocol { fault } => write!(formatter, "{fault}"),
            Self::PaneOutputEnded { cause } => write!(formatter, "pane output ended ({cause:?})"),
            Self::CoreOperation { source } => write!(formatter, "{source}"),
            Self::CaptureRangeChanged => {
                formatter.write_str("pane scrollback changed before the ranged capture")
            }
            Self::OperationFailure { effect, source, .. } => {
                write!(formatter, "typed operation failed ({effect:?}): {source}")
            }
            Self::OperationAndCleanup { primary, cleanup } => {
                write!(formatter, "{primary}; cleanup also failed: {cleanup}")
            }
            Self::OperationCleanupPending { source } => {
                write!(formatter, "{source}; child cleanup has not been confirmed")
            }
            Self::ShutdownPending => formatter.write_str("shutdown is still waiting for cleanup"),
            Self::ScopedCleanupFailed { operation, cause } => write!(
                formatter,
                "shutdown could not confirm {operation} cleanup ({cause:?})"
            ),
            Self::InvalidLayout { reason } => write!(formatter, "invalid tmux layout: {reason}"),
            Self::AfterEffect { operation, source } => write!(
                formatter,
                "tmux accepted an effect in {operation} before a later step failed: {source}"
            ),
            Self::InvalidServerConfiguration { kind } => {
                write!(formatter, "invalid server configuration: {kind}")
            }
            Self::InvalidVersionOutput { .. } => formatter.write_str("invalid tmux version output"),
            Self::UnsupportedTmuxVersion { found, minimum } => write!(
                formatter,
                "tmux {found} is not supported; libtmux requires tmux {minimum} or newer. Upgrade tmux and restart the server, or pin the previous release of libtmux"
            ),
            Self::UnrecognizedTmuxVersion { found } => write!(
                formatter,
                "tmux reports the version \"{found}\", which names no release libtmux can compare with the supported minimum; run a released tmux build and restart the server"
            ),
            Self::OptionRejected { detail, .. } => {
                write!(formatter, "tmux rejected the option: {detail}")
            }
            Self::UnreadableOptionValue { option } => write!(
                formatter,
                "cannot decode the tmux value for {option}. For arrays, read individual entries"
            ),
            Self::OptionScopeMismatch {
                option,
                requested,
                declared,
            } => write!(
                formatter,
                "tmux keeps {option} in {declared:?}. A {requested:?} handle gives the wrong scope"
            ),
            Self::OptionValueRefused { option, reason } => write!(
                formatter,
                "refused to write {option} before sending it: {reason}"
            ),
            Self::UnreadableFormatValue { format, detail } => write!(
                formatter,
                "tmux answered {format} with a value that is not an id: {detail}"
            ),
            Self::ServerGenerationChanged { expected, found } => write!(
                formatter,
                "the tmux server was replaced: expected {expected}, found {found}"
            ),
            Self::ParkedLimitExceeded { limit } => write!(
                formatter,
                "the parked tmux limit of {limit} is full; nothing was sent"
            ),
            Self::OutputLimitExceeded {
                request_id,
                command,
                stream,
                limit,
            } => write!(
                formatter,
                "{command} produced more than {limit} bytes on {stream} (request {request_id})"
            ),
            Self::Overloaded {
                request_id,
                command,
                in_flight,
            } => write!(
                formatter,
                "work was not admitted: {in_flight} already running is this kind's limit, and nothing was sent, so retrying is safe (request {request_id}, {command})"
            ),
            Self::ControlModeFrameTooLarge { frame, limit } => {
                write!(
                    formatter,
                    "control-mode {frame} exceeded its limit of {limit}"
                )
            }
            Self::SessionExists { name } => write!(
                formatter,
                "tmux reports that a session named {name} already exists"
            ),
            Self::UnsupportedCapability {
                capability,
                needs,
                found,
            } => write!(
                formatter,
                "{capability} needs tmux {needs} or newer, and this is {found}"
            ),
            Self::CapabilityDefective {
                capability,
                found,
                broken_in,
                fixed_in,
            } => write!(
                formatter,
                "tmux {found} does not implement {capability} correctly; releases from {broken_in} up to but not including {fixed_in} are affected"
            ),
            Self::VersionProbeFailed {
                request_id,
                command,
                exit_code,
                signal,
            } => write!(
                formatter,
                "tmux version probe request {request_id} ({command}) failed with exit code {exit_code:?} and signal {signal:?}"
            ),
            Self::InvalidCommandInput { request_id, input } => {
                write!(formatter, "invalid {input} for tmux request {request_id}")
            }
            Self::InvalidKeyName { index } => {
                write!(formatter, "unrecognised tmux key name at index {index}")
            }
            Self::ServerMismatch { operation } => write!(
                formatter,
                "{operation} requires handles from the same tmux server endpoint"
            ),
            Self::UnrecognizedLayout => {
                formatter.write_str("select-layout needs a preset name or a layout tmux reported")
            }
            Self::AmbiguousLayout { input, candidates } => write!(
                formatter,
                "layout {input:?} names more than one preset: {}",
                candidates.join(", ")
            ),
            #[cfg(feature = "plan")]
            Self::PlanInterrupted { completed, source } => write!(
                formatter,
                "plan stopped after {} completed operations: {source}",
                completed.len()
            ),
            #[cfg(feature = "plan")]
            Self::InvalidPlan { source } => write!(formatter, "invalid plan: {source}"),
            Self::ExecutableNotFound {
                request_id,
                command,
                ..
            } => write!(
                formatter,
                "tmux executable was not found for request {request_id} ({command})"
            ),
            Self::Spawn {
                request_id,
                command,
                ..
            } => write!(
                formatter,
                "failed to start tmux request {request_id} ({command})"
            ),
            Self::ReadOutput {
                request_id,
                command,
                stream,
                ..
            } => write!(
                formatter,
                "failed to read {stream} for tmux request {request_id} ({command})"
            ),
            Self::WaitChild {
                request_id,
                command,
                ..
            } => write!(
                formatter,
                "child supervision failed for tmux request {request_id} ({command})"
            ),
            Self::Timeout {
                request_id,
                command,
                timeout,
                before_dispatch,
            } => write!(
                formatter,
                "tmux request {request_id} ({command}) timed out after {timeout:?}{}",
                if *before_dispatch {
                    "; nothing was sent"
                } else {
                    ""
                }
            ),
            Self::ExecutorShutdown {
                request_id,
                command,
            } => write!(
                formatter,
                "tmux executor is shut down for request {request_id} ({command})"
            ),
            Self::DuplicateRequest {
                request_id,
                command,
            } => write!(
                formatter,
                "tmux request {request_id} is already active ({command})"
            ),
            Self::SupervisorLost {
                request_id,
                command,
            } => write!(
                formatter,
                "tmux supervisor was lost for request {request_id} ({command})"
            ),
            Self::ObjectGone { kind, id } => write!(formatter, "tmux no longer has {kind} {id}"),
            Self::LinkGone { kind, target } => write!(formatter, "tmux has no {kind} at {target}"),
            Self::ClientSuspended { name } => {
                write!(formatter, "client {name} is suspended, not gone")
            }
            Self::ControlMode { kind, .. } => {
                write!(formatter, "control mode connection failed ({kind:?})")
            }
            Self::ControlWrapperFailed { executable, source } => {
                #[expect(
                    clippy::unnecessary_debug_formatting,
                    reason = "preserve exact quoted path formatting from prior Display"
                )]
                let result = write!(
                    formatter,
                    "pinned tmux wrapper {executable:?} failed control qualification. Use an absolute helper path if the wrapper locates its helper beside the script. {source}"
                );
                result
            }
            Self::ServerGone { command, kind } => {
                write!(formatter, "tmux found no server for {command}: {kind}")
            }
            Self::CommandFailed {
                command,
                exit_code,
                stderr,
            } => write!(
                formatter,
                "tmux rejected {command} (exit {}): {stderr}",
                exit_code_text(*exit_code)
            ),
            Self::NoEffect { command, stderr } => {
                write!(formatter, "{command} had no effect: {stderr}")
            }
            Self::DecodeListing {
                list_command,
                detail,
            } => write!(
                formatter,
                "failed to decode {list_command} output: {detail}"
            ),
            Self::TemporaryServer { source } => write!(formatter, "{source}"),
            Self::UnreadableAccessRule { marker } => write!(
                formatter,
                "server-access -l printed an entry this crate does not recognize: {marker}"
            ),
        }
    }
}

impl fmt::Display for ObjectKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Session => "session",
            Self::Window => "window",
            Self::Pane => "pane",
            Self::Client => "client",
            Self::Program => "the program in pane",
        })
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::CoreOperation { source } => Some(source.as_ref()),
            Self::OperationFailure { source, .. }
            | Self::OperationCleanupPending { source }
            | Self::AfterEffect { source, .. }
            | Self::ControlWrapperFailed { source, .. } => Some(source),
            Self::OperationAndCleanup { primary, .. } => Some(primary),
            #[cfg(feature = "plan")]
            Self::PlanInterrupted { source, .. } => Some(source),
            #[cfg(feature = "plan")]
            Self::InvalidPlan { source } => Some(source),
            Self::ExecutableNotFound { source, .. }
            | Self::Spawn { source, .. }
            | Self::WaitChild { source, .. } => Some(source),
            Self::ControlMode { source, .. } => {
                source.as_ref().map(|err| err as &dyn std::error::Error)
            }
            Self::TemporaryServer { source } => Some(source),
            _ => None,
        }
    }
}

#[cfg(test)]
mod display_source_parity_tests {
    use super::*;
    use crate::driver::ControlModeErrorKind;
    use std::error::Error as _;
    use std::io;
    use std::time::Duration;

    #[test]
    fn golden_display_and_source_chains_match_thiserror() {
        let cmd = crate::Command::new("list-sessions").summary();
        let cases: Vec<(Error, &str, bool)> = vec![
            (
                Error::ControlGap {
                    dropped: 3,
                    included_pause: true,
                },
                "control subscriber missed 3 notifications (pause included: true)",
                false,
            ),
            (
                Error::ControlProtocol {
                    fault: crate::control::ControlFault::LineLimit { limit: 64 },
                },
                "control record exceeded 64 bytes",
                false,
            ),
            (
                Error::ShutdownPending,
                "shutdown is still waiting for cleanup",
                false,
            ),
            (
                Error::OperationAndCleanup {
                    primary: Box::new(Error::ShutdownPending),
                    cleanup: Box::new(Error::CaptureRangeChanged),
                },
                "shutdown is still waiting for cleanup; cleanup also failed: pane scrollback changed before the ranged capture",
                true,
            ),
            (
                Error::OperationCleanupPending {
                    source: Box::new(Error::ShutdownPending),
                },
                "shutdown is still waiting for cleanup; child cleanup has not been confirmed",
                true,
            ),
            (
                Error::timeout_before_dispatch(7, cmd.clone(), Duration::from_secs(2)),
                "tmux request 7 (\"list-sessions\") timed out after 2s; nothing was sent",
                false,
            ),
            (
                Error::from_command_failed("kill-pane", Some(1), "can't find pane".to_owned()),
                "tmux rejected kill-pane (exit status 1): can't find pane",
                false,
            ),
            (
                Error::from_ambiguous_layout(
                    "main-h".to_owned(),
                    vec!["main-horizontal", "main-horizontal-mirrored"],
                ),
                "layout \"main-h\" names more than one preset: main-horizontal, main-horizontal-mirrored",
                false,
            ),
            (
                Error::CoreOperation {
                    source: std::sync::Arc::new(crate::Error::ServerGone),
                },
                "no tmux server is listening at the selected endpoint",
                true,
            ),
            (
                Error::from(crate::TemporaryServerError::new(
                    crate::TemporaryServerErrorKind::StartupTimedOut,
                )),
                "temporary server startup timed out",
                true,
            ),
            (
                Error::Spawn {
                    request_id: 9,
                    command: cmd,
                    source: io::Error::other("boom"),
                },
                "failed to start tmux request 9 (\"list-sessions\")",
                true,
            ),
            (
                Error::from_control_mode(
                    ControlModeErrorKind::Transport,
                    Some(io::Error::other("pipe")),
                ),
                "control mode connection failed (Transport)",
                true,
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
        assert_eq!(
            crate::control::ControlCommandRefusal::BlockingCommand.to_string(),
            "command may wait on the shared control queue; use an ordinary client"
        );
    }
}
