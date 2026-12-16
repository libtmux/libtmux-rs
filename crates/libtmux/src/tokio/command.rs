use std::ffi::OsString;
use std::fmt;
use std::sync::Arc;

use tokio::sync::OwnedSemaphorePermit;

pub use libtmux_core::{Command, CommandChain, CommandSummary};

const SEPARATOR_TOKEN: &str = ";";

#[cfg(feature = "control-mode")]
pub(in crate::tokio) fn require_features(
    command: &Command,
    version: &crate::tokio::TmuxVersion,
) -> Result<(), crate::tokio::Error> {
    libtmux_core::driver::feature_policy::require_command(command, version).map_err(Into::into)
}

pub use libtmux_core::driver::CommandResult;
pub(in crate::tokio) use libtmux_core::driver::{ProcessStatus, RequestId};

pub(in crate::tokio) struct CommandRequest {
    request_id: RequestId,
    command: CommandSummary,
    argv: Vec<OsString>,
    client_flags_end: usize,
    logical_subcommand_index: usize,
    pub(in crate::tokio) listing_generation: Option<crate::tokio::ServerGeneration>,
    keep_stdin_open: bool,
    /// The same logical command rendered for a control-mode connection.
    ///
    /// Carried beside the argv rather than derived from it: the argv holds
    /// the server's global flags -- `-S <socket>`, `-f`, `-u` -- which an open
    /// connection has already settled, and its tokens are lowered for
    /// `execve`, where a trailing `;` is escaped as `\;`. Neither survives
    /// re-rendering into a line tmux parses.
    ///
    /// `None` means either that no executor asked for a line or that a token
    /// is not valid UTF-8, which a text protocol cannot carry. The one
    /// executor that reads this field is only handed requests it asked to have
    /// rendered, so for it the two cases are the same: absence is a command
    /// control mode cannot express, and it says so rather than guessing.
    #[cfg(feature = "control-mode")]
    control_line: Option<String>,
    /// Commands in the request, which is how many blocks a connection answers
    /// it with when none fails.
    #[cfg(feature = "control-mode")]
    command_count: usize,
    /// Whether this request runs without a deadline of its own.
    ///
    /// A dispatch is bounded so a caller cannot wait on tmux forever. The
    /// exception is a `wait-for` client, which tmux holds until something
    /// signals or unlocks the channel and cannot withdraw once it is queued:
    /// killing it leaves tmux an entry with no client behind it, which eats
    /// the channel's next signal or its next lock. Such a request ends when
    /// tmux answers or the executor shuts down.
    unbounded: bool,
    parked: Option<Arc<OwnedSemaphorePermit>>,
    /// Whether the client's stdout goes to the null device instead of a pipe.
    ///
    /// tmux 3.1 and older keep a client's stdout open after the client exits,
    /// so a pipe read to its end waits out the deadline. A request whose
    /// answer is on stderr and in the exit status does not need the pipe.
    stdout_discarded: bool,
    requirement: Option<(&'static str, crate::tokio::ReleaseVersion)>,
    refused_intervals: Vec<(
        &'static str,
        crate::tokio::ReleaseVersion,
        crate::tokio::ReleaseVersion,
    )>,
}

impl CommandRequest {
    pub(in crate::tokio) fn require_features(
        &self,
        version: &crate::tokio::TmuxVersion,
    ) -> Result<(), crate::tokio::Error> {
        if let Some((capability, needs)) = self.requirement {
            version.require(capability, needs)?;
        }
        for (capability, broken, fixed) in &self.refused_intervals {
            crate::tokio::internal::feature_policy::refuse_interval(
                version, capability, *broken, *fixed,
            )?;
        }
        for command in self.argv[self.logical_subcommand_index..].split(|word| word == ";") {
            crate::tokio::internal::feature_policy::require(command, version)?;
        }
        Ok(())
    }

    pub(in crate::tokio) fn is_client_diagnostic(&self) -> bool {
        matches!(
            &self.argv[self.logical_subcommand_index..],
            [flag] if flag == "-V" || flag == "-h"
        )
    }

    #[cfg(feature = "control-mode")]
    pub(in crate::tokio) fn require_shared_control(&self) -> Result<(), crate::tokio::Error> {
        for command in self.argv[self.logical_subcommand_index..].split(|word| word == ";") {
            crate::tokio::control::policy::require_shared(command)?;
        }
        Ok(())
    }

    pub(in crate::tokio) fn live_only(mut self) -> Self {
        if self.argv[..self.client_flags_end]
            .last()
            .is_none_or(|arg| arg != "-N")
        {
            self.argv
                .insert(self.client_flags_end, OsString::from("-N"));
            self.client_flags_end += 1;
            self.logical_subcommand_index += 1;
        }
        self
    }

    pub(in crate::tokio) fn for_generation(
        self,
        generation: Option<crate::tokio::ServerGeneration>,
    ) -> Self {
        match generation {
            Some(generation) => self.live_only().prepend_guard(&generation.queue_guard()),
            None => self,
        }
    }

    fn prepend_guard(mut self, guard: &Command) -> Self {
        #[cfg(feature = "control-mode")]
        {
            self.control_line = self.control_line.and_then(|line| {
                guard
                    .control_mode_line()
                    .map(|guard| format!("{guard} ; {line}"))
            });
            self.command_count += 1;
        }
        let mut prefix = Vec::new();
        guard.extend_argv(&mut prefix);
        prefix.push(OsString::from(SEPARATOR_TOKEN));
        let prefix_len = prefix.len();
        self.argv.splice(
            self.logical_subcommand_index..self.logical_subcommand_index,
            prefix,
        );
        self.logical_subcommand_index += prefix_len;
        self
    }

    pub(in crate::tokio) fn fence_ordinary_version(
        mut self,
        version: &crate::tokio::TmuxVersion,
    ) -> Self {
        let arguments = self.argv.split_off(self.logical_subcommand_index);
        let action_length = arguments.len();
        let guarded = version.fence_ordinary_argv(arguments);
        self.logical_subcommand_index += guarded.len() - action_length;
        self.argv.extend(guarded);
        self
    }

    pub(in crate::tokio) fn fence_listing(
        mut self,
        probe: &libtmux_core::OrdinaryGenerationProbe,
        expected: crate::tokio::ServerGeneration,
        version: &crate::tokio::TmuxVersion,
    ) -> Result<Self, crate::tokio::Error> {
        let words = self.argv.split_off(self.logical_subcommand_index);
        let checked = probe.guard_read(expected, &version.fence_ordinary_argv(words))?;
        self.argv.truncate(self.client_flags_end);
        self.logical_subcommand_index = self.client_flags_end;
        self.argv.extend(checked);
        Ok(self)
    }

    pub(in crate::tokio) fn new(request_id: RequestId, command: Command) -> Self {
        Self::with_global_argv(request_id, &[], command)
    }

    #[expect(
        clippy::needless_pass_by_value,
        reason = "request construction consumes the command at the dispatch boundary"
    )]
    pub(in crate::tokio) fn with_global_argv(
        request_id: RequestId,
        global_argv: &[OsString],
        command: Command,
    ) -> Self {
        let summary = command.summary();
        let requirement = command.version_requirement();
        let refused_intervals = command.refused_intervals().to_vec();
        let mut argv = Vec::with_capacity(global_argv.len() + command.logical_words().count());
        argv.extend_from_slice(global_argv);
        let logical_subcommand_index = argv.len();
        command.extend_argv(&mut argv);

        Self {
            request_id,
            command: summary,
            argv,
            client_flags_end: logical_subcommand_index,
            logical_subcommand_index,
            listing_generation: None,
            keep_stdin_open: false,
            #[cfg(feature = "control-mode")]
            control_line: None,
            #[cfg(feature = "control-mode")]
            command_count: 1,
            unbounded: false,
            parked: None,
            stdout_discarded: false,
            requirement,
            refused_intervals,
        }
    }

    /// Preserve the physical argv already rendered by a shared core operation.
    pub(in crate::tokio) fn native_argv(
        request_id: RequestId,
        global_argv: &[OsString],
        arguments: Vec<OsString>,
        summary: CommandSummary,
    ) -> Self {
        let mut argv = Vec::with_capacity(global_argv.len() + arguments.len());
        argv.extend_from_slice(global_argv);
        let client_flags = arguments
            .iter()
            .take_while(|word| *word == "-N" || *word == "-C");
        let keep_stdin_open = client_flags.clone().any(|word| word == "-C");
        let logical_subcommand_index = argv.len() + client_flags.count();
        argv.extend(arguments);
        Self {
            request_id,
            command: summary,
            argv,
            client_flags_end: logical_subcommand_index,
            logical_subcommand_index,
            listing_generation: None,
            keep_stdin_open,
            #[cfg(feature = "control-mode")]
            control_line: None,
            #[cfg(feature = "control-mode")]
            command_count: 1,
            unbounded: false,
            parked: None,
            stdout_discarded: false,
            requirement: None,
            refused_intervals: Vec::new(),
        }
    }

    pub(in crate::tokio) fn chain_with_global_argv(
        request_id: RequestId,
        global_argv: &[OsString],
        chain: CommandChain,
    ) -> Self {
        let command = chain.summary();
        #[cfg(feature = "control-mode")]
        let command_count = chain.command_count();
        let requirement = chain
            .commands()
            .filter_map(Command::version_requirement)
            .max_by_key(|(_, needs)| *needs);
        let refused_intervals = chain
            .commands()
            .flat_map(|command| command.refused_intervals().iter().copied())
            .collect();
        let (argv, logical_subcommand_index) = chain.into_argv(global_argv);

        Self {
            request_id,
            command,
            argv,
            client_flags_end: logical_subcommand_index,
            logical_subcommand_index,
            listing_generation: None,
            keep_stdin_open: false,
            #[cfg(feature = "control-mode")]
            control_line: None,
            #[cfg(feature = "control-mode")]
            command_count,
            unbounded: false,
            parked: None,
            stdout_discarded: false,
            requirement,
            refused_intervals,
        }
    }

    /// Run this request without a deadline of its own.
    pub(in crate::tokio) fn without_deadline(
        mut self,
        reservation: Arc<OwnedSemaphorePermit>,
    ) -> Self {
        self.unbounded = true;
        self.parked = Some(reservation);
        self
    }

    pub(in crate::tokio) fn with_parked_reservation(
        mut self,
        reservation: Arc<OwnedSemaphorePermit>,
    ) -> Self {
        self.parked = Some(reservation);
        self
    }

    pub(in crate::tokio) fn has_parked_reservation(&self) -> bool {
        self.parked.is_some()
    }

    pub(in crate::tokio) fn take_parked_reservation(
        &mut self,
    ) -> Option<Arc<OwnedSemaphorePermit>> {
        self.parked.take()
    }

    pub(in crate::tokio) fn requires_parked_admission(&self) -> bool {
        use libtmux_core::control::arguments::{flags, native};

        self.argv[self.logical_subcommand_index..]
            .split(|word| word == ";")
            .any(|command| {
                let Some((name, arguments)) = command.split_first() else {
                    return false;
                };
                if !native(name.as_encoded_bytes(), b"wait-for", b"wait", 5) {
                    return false;
                }
                let found = flags(arguments, b"");
                found.iter().any(|(flag, _)| *flag == b'L')
                    || !found.iter().any(|(flag, _)| b"SU".contains(flag))
            })
    }

    /// Whether this request runs without a deadline of its own.
    pub(in crate::tokio) const fn is_unbounded(&self) -> bool {
        self.unbounded
    }

    pub(in crate::tokio) const fn keeps_stdin_open(&self) -> bool {
        self.keep_stdin_open
    }

    /// Send the client's stdout to the null device.
    pub(in crate::tokio) const fn discarding_stdout(mut self) -> Self {
        self.stdout_discarded = true;
        self
    }

    /// Whether the client's stdout goes to the null device.
    pub(in crate::tokio) const fn is_stdout_discarded(&self) -> bool {
        self.stdout_discarded
    }

    /// Attach the control-mode rendering of the command this request carries.
    #[cfg(feature = "control-mode")]
    pub(in crate::tokio) fn with_control_line(mut self, line: Option<String>) -> Self {
        self.control_line = line;
        self
    }

    /// Select the route before either executor can submit the request.
    #[cfg(feature = "control-mode")]
    pub(in crate::tokio) fn can_share_control(&self) -> bool {
        self.control_line.is_some() && self.require_shared_control().is_ok()
    }

    #[cfg(feature = "control-mode")]
    pub(in crate::tokio) fn control_line_fits(&self, limit: usize) -> bool {
        self.control_line
            .as_ref()
            .is_some_and(|line| line.len() <= limit)
    }

    /// Take the control-mode line, when one was rendered and representable.
    #[cfg(feature = "control-mode")]
    pub(in crate::tokio) fn into_control_line(self) -> Option<String> {
        self.control_line
    }

    /// How many commands the request carries.
    #[cfg(feature = "control-mode")]
    pub(in crate::tokio) const fn command_count(&self) -> usize {
        self.command_count
    }

    pub(in crate::tokio) const fn request_id(&self) -> RequestId {
        self.request_id
    }

    pub(in crate::tokio) fn summary(&self) -> &CommandSummary {
        &self.command
    }

    pub(in crate::tokio) fn argv(&self) -> &[OsString] {
        &self.argv
    }

    pub(in crate::tokio) const fn logical_subcommand_index(&self) -> usize {
        self.logical_subcommand_index
    }
}

impl fmt::Debug for CommandRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CommandRequest")
            .field("request_id", &self.request_id)
            .field("command", &self.command)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests;
