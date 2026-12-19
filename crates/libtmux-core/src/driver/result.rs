use crate::CommandSummary;
use std::borrow::Cow;
use std::fmt;
use std::os::unix::process::ExitStatusExt as _;
use std::process::ExitStatus;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
#[doc(hidden)]
pub struct RequestId(u64);

impl RequestId {
    #[doc(hidden)]
    #[must_use]
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    #[doc(hidden)]
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[doc(hidden)]
pub struct ProcessStatus {
    success: bool,
    code: Option<i32>,
    signal: Option<i32>,
}

impl ProcessStatus {
    #[doc(hidden)]
    #[must_use]
    pub fn from_exit_status(status: ExitStatus) -> Self {
        Self {
            success: status.success(),
            code: status.code(),
            signal: status.signal(),
        }
    }

    /// Report an outcome a transport observed without running a process.
    ///
    /// Control mode closes a block with `%end` or `%error` and never with an
    /// exit status, and a test double never had one either. The code is
    /// synthesized so callers that read one see the shape tmux would have
    /// exited with. Already-absent cleanup also succeeds without a process.
    #[doc(hidden)]
    #[must_use]
    pub const fn from_block_outcome(succeeded: bool) -> Self {
        Self {
            success: succeeded,
            code: Some(if succeeded { 0 } else { 1 }),
            signal: None,
        }
    }

    #[doc(hidden)]
    #[must_use]
    pub const fn success(self) -> bool {
        self.success
    }

    #[doc(hidden)]
    #[must_use]
    pub const fn code(self) -> Option<i32> {
        self.code
    }

    #[doc(hidden)]
    #[must_use]
    pub const fn signal(self) -> Option<i32> {
        self.signal
    }
}

/// The exact status and output captured for one tmux command.
///
/// A non-zero exit status is returned as data. Output bytes are never trimmed,
/// decoded, or mirrored between streams.
///
/// # Examples
///
/// Check refusal separately from transport failure, then preserve exact bytes:
///
/// ```no_run
/// use libtmux_core::driver::CommandResult;
/// use std::io::{self, Write};
///
/// fn print_capture(result: CommandResult) -> Result<(), Box<dyn std::error::Error>> {
///     if let Some(error) = result.refusal_for("capture-pane") {
///         return Err(error.into());
///     }
///     io::stdout().lock().write_all(result.stdout())?;
///     Ok(())
/// }
/// ```
#[must_use = "check whether tmux accepted the command with success() or refusal_for()"]
pub struct CommandResult {
    request_id: RequestId,
    command: CommandSummary,
    status: ProcessStatus,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

impl CommandResult {
    #[doc(hidden)]
    pub fn new(
        request_id: RequestId,
        command: CommandSummary,
        status: ProcessStatus,
        stdout: Vec<u8>,
        stderr: Vec<u8>,
    ) -> Self {
        Self {
            request_id,
            command,
            status,
            stdout,
            stderr,
        }
    }

    /// Return the Core-scoped dispatch-request identity.
    ///
    /// The Core allocates this value before validation, so an error can expose
    /// an ID even when no process was spawned. Clones of one `Server`
    /// share the allocating Core. The ID is not globally unique, a process ID,
    /// an internal attempt ID, or a control-mode protocol-block ID.
    #[must_use]
    pub const fn request_id(&self) -> u64 {
        self.request_id.get()
    }

    /// Return the sanitized logical command summary.
    #[must_use]
    pub const fn command(&self) -> &CommandSummary {
        &self.command
    }

    /// Return stdout exactly as captured.
    #[must_use]
    pub fn stdout(&self) -> &[u8] {
        &self.stdout
    }

    /// Return stderr exactly as captured.
    #[must_use]
    pub fn stderr(&self) -> &[u8] {
        &self.stderr
    }

    /// Consume the result and return its exact stdout and stderr buffers.
    #[must_use]
    pub fn into_streams(self) -> (Vec<u8>, Vec<u8>) {
        (self.stdout, self.stderr)
    }

    /// Borrow stdout as UTF-8 without copying or replacement.
    ///
    /// # Errors
    ///
    /// Returns the borrowed decoding error when stdout is not valid UTF-8.
    pub fn stdout_utf8(&self) -> Result<&str, std::str::Utf8Error> {
        std::str::from_utf8(&self.stdout)
    }

    /// Borrow stderr as UTF-8 without copying or replacement.
    ///
    /// # Errors
    ///
    /// Returns the borrowed decoding error when stderr is not valid UTF-8.
    pub fn stderr_utf8(&self) -> Result<&str, std::str::Utf8Error> {
        std::str::from_utf8(&self.stderr)
    }

    /// Return a named lossy UTF-8 view of stdout.
    #[must_use]
    pub fn stdout_lossy(&self) -> Cow<'_, str> {
        String::from_utf8_lossy(&self.stdout)
    }

    /// Return a named lossy UTF-8 view of stderr.
    #[must_use]
    pub fn stderr_lossy(&self) -> Cow<'_, str> {
        String::from_utf8_lossy(&self.stderr)
    }

    /// Return whether the process exited successfully.
    #[must_use]
    pub const fn success(&self) -> bool {
        self.status.success()
    }

    /// Classify a nonzero status as a refusal for a named operation.
    ///
    /// Use a fixed operation name without targets or argument values. The
    /// result keeps no original target, so classification uses only what tmux
    /// echoed in stderr. Sensitive command output is withheld from the
    /// returned error.
    ///
    /// Returns `None` when the command succeeded.
    #[must_use]
    pub fn refusal_for(&self, operation: &'static str) -> Option<super::Error> {
        if self.success() {
            None
        } else {
            Some(super::Error::from_refused_result(operation, self, None))
        }
    }

    /// Return the process exit code, or `None` when it ended by signal.
    #[must_use]
    pub const fn exit_code(&self) -> Option<i32> {
        self.status.code()
    }

    /// Return the terminating signal, or `None` for an ordinary exit.
    #[must_use]
    pub const fn signal(&self) -> Option<i32> {
        self.status.signal()
    }
}

impl fmt::Debug for CommandResult {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CommandResult")
            .field("request_id", &self.request_id)
            .field("command", &self.command)
            .field("status", &self.status)
            .field("stdout_len", &self.stdout.len())
            .field("stderr_len", &self.stderr.len())
            .finish()
    }
}

impl CommandResult {
    /// Decode a named `show-buffer` reply without converting the name to UTF-8.
    ///
    /// # Errors
    ///
    /// A failed command means absence only when tmux reports this exact name.
    /// Return every other failure to the caller.
    #[doc(hidden)]
    pub fn into_named_buffer(self, name: &[u8]) -> Result<Option<Vec<u8>>, super::Error> {
        if self.success() {
            return Ok(Some(self.stdout));
        }
        let missing = self
            .stderr
            .strip_prefix(b"no buffer ")
            .and_then(|message| message.strip_suffix(b"\n"));
        if self.exit_code() == Some(1) && self.stdout.is_empty() && missing == Some(name) {
            return Ok(None);
        }
        Err(super::Error::from_refused_result(
            "show-buffer",
            &self,
            None,
        ))
    }

    /// Classify a timely missing-socket diagnostic from a native observation.
    #[doc(hidden)]
    #[must_use]
    pub fn server_gone_for_observation(
        socket: &std::path::Path,
        command: &'static str,
        result: &CommandResult,
        late: bool,
    ) -> Option<super::Error> {
        use crate::error::{ColdEndpoint, observation_socket_failure};

        let kind = match observation_socket_failure(
            socket,
            result.exit_code(),
            result.stdout(),
            result.stderr(),
            late,
        )? {
            ColdEndpoint::Absent => super::ServerGoneKind::NotRunning,
            ColdEndpoint::Stale => super::ServerGoneKind::Unreachable,
        };
        Some(super::Error::ServerGone { command, kind })
    }
}

/// Validate Unix process inputs before probing the daemon.
///
/// # Errors
///
/// Identifies the position of a NUL-containing operand without exposing its bytes.
#[doc(hidden)]
pub fn validate_argv<'a>(
    request_id: RequestId,
    executable: &std::ffi::OsStr,
    args: impl IntoIterator<Item = &'a std::ffi::OsStr>,
    subcommand_index: usize,
) -> Result<(), super::Error> {
    use std::os::unix::ffi::OsStrExt as _;
    if executable.as_bytes().contains(&0) {
        return Err(super::Error::invalid_command_input(
            request_id.get(),
            "tmux executable",
        ));
    }
    for (index, arg) in args.into_iter().enumerate() {
        if arg.as_bytes().contains(&0) {
            let field = match index.cmp(&subcommand_index) {
                std::cmp::Ordering::Less => "tmux global argument",
                std::cmp::Ordering::Equal => "tmux subcommand",
                std::cmp::Ordering::Greater => "tmux argument",
            };
            return Err(super::Error::invalid_command_input(request_id.get(), field));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_incomplete_or_unrelated_refusal_cannot_prove_buffer_absence() {
        let failure = ProcessStatus::from_block_outcome(false);
        let killed = ProcessStatus::from_exit_status(ExitStatus::from_raw(9));
        for (status, output, diagnostic) in [
            (failure, &b""[..], &b"no buffer other\n"[..]),
            (failure, b"", b"no buffer x"),
            (failure, b"", b"no buffer x\nhook\n"),
            (failure, b"partial", b"no buffer x\n"),
            (killed, b"", b"no buffer x\n"),
        ] {
            let reply = CommandResult::new(
                RequestId::new(1),
                crate::Command::new("show-buffer").summary(),
                status,
                output.to_vec(),
                diagnostic.to_vec(),
            );
            assert!(reply.into_named_buffer(b"x").is_err());
        }
    }
}
