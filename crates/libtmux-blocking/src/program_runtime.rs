use std::{
    fs::File,
    path::PathBuf,
    time::{Duration, Instant},
};

use crate::{CommandChain, CommandResult, ErrorKind, ProgramError, Server, ServerGeneration};

pub(crate) struct Runtime;

impl Runtime {
    pub(crate) const fn new() -> Self {
        Self
    }

    // Keep the generated blocking methods on the same path as the Tokio owner.
    #[allow(clippy::unnecessary_wraps)]
    pub(crate) fn start<T>(operation: impl FnOnce() -> T) -> Result<T, ProgramError> {
        Ok(operation())
    }

    #[allow(clippy::unused_self)]
    pub(crate) fn finish(&self, operation: impl FnOnce()) {
        operation();
    }
}

pub(crate) fn pause(duration: Duration) {
    std::thread::sleep(duration);
}

#[allow(clippy::needless_pass_by_value)]
pub(crate) fn pin(
    socket: PathBuf,
    generation: ServerGeneration,
    terminal: PathBuf,
) -> Result<File, ProgramError> {
    crate::program_terminal::pin(&socket, generation, &terminal)
        .map_err(ProgramError::TerminalUnavailable)
}

pub(crate) fn run_before(
    server: &Server,
    duration: Duration,
    chain: CommandChain,
) -> Result<CommandResult, ProgramError> {
    if duration.is_zero() {
        return Err(ProgramError::TimedOut);
    }
    let deadline = Instant::now().checked_add(duration);
    match server.core.execute_chain_until(chain, deadline) {
        Err(error) if error.kind() == ErrorKind::Timeout => Err(ProgramError::TimedOut),
        result => Ok(result?),
    }
}
