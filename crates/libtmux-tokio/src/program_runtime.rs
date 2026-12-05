use std::{fs::File, future::Future, path::PathBuf, time::Duration};

use crate::{CommandChain, CommandResult, ProgramError, Server, ServerGeneration};

pub(crate) struct Runtime(tokio::runtime::Handle);

impl Runtime {
    pub(crate) fn new() -> Self {
        Self(tokio::runtime::Handle::current())
    }

    pub(crate) async fn start<T: Send + 'static>(
        operation: impl Future<Output = T> + Send + 'static,
    ) -> Result<T, ProgramError> {
        tokio::spawn(operation)
            .await
            .map_err(|_| ProgramError::SetupInterrupted)
    }

    pub(crate) fn finish(&self, operation: impl Future<Output = ()> + Send + 'static) {
        self.0.spawn(operation);
    }
}

pub(crate) async fn pause(duration: Duration) {
    tokio::time::sleep(duration).await;
}

pub(crate) async fn pin(
    socket: PathBuf,
    generation: ServerGeneration,
    terminal: PathBuf,
) -> Result<File, ProgramError> {
    tokio::task::spawn_blocking(move || {
        crate::program_terminal::pin(&socket, generation, &terminal)
    })
    .await
    .map_err(|_| ProgramError::SetupInterrupted)?
    .map_err(ProgramError::TerminalUnavailable)
}

pub(crate) async fn run_before(
    server: &Server,
    duration: Duration,
    chain: CommandChain,
) -> Result<CommandResult, ProgramError> {
    if duration.is_zero() {
        return Err(ProgramError::TimedOut);
    }
    Ok(tokio::time::timeout(duration, server.chain(chain))
        .await
        .map_err(|_| ProgramError::TimedOut)??)
}
