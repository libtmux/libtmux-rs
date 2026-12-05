//! Own an application and the terminal tmux created for it.

use std::os::unix::ffi::OsStringExt as _;
use std::{
    ffi::OsString, fmt, fs::File, num::NonZeroU32, path::PathBuf, sync::Arc, time::Duration,
};

use libtmux_core::ProgramLease;

use crate::internal::{core::Core, operation::nonce};
use crate::program_runtime::{Runtime, run_before};
use crate::{CommandChain, CommandResult, Error, PaneId, PaneKey, ProgramCompletion, ProgramExit};
use crate::{ProgramRequest, Server, SessionId, TmuxText};

/// A live or retained program in its own detached tmux session.
///
/// Wait borrows this owner and leaves the terminal available for explicit
/// cleanup. Dropping the owner attempts cleanup. Use [`Self::cleanup`] to
/// confirm that tmux accepted it. A process or runtime exit can leave the
/// session behind. Descendants that detached from the terminal can outlive
/// its hangup.
///
/// # Examples
///
/// ```no_run
/// # async fn example(server: &libtmux_tokio::Server) -> Result<(), Box<dyn std::error::Error>> {
/// use std::time::Duration;
/// use libtmux_tokio::{PaneProgram, ProgramRequest};
///
/// let request = ProgramRequest::new(PaneProgram::new("printf")?.args(["%s\\n", "done"]));
/// let mut program = server.spawn_program(request).await?;
/// let completion = program.wait(Duration::from_secs(5)).await?;
/// assert_eq!(completion.screen[0].as_bytes(), b"done");
/// program.cleanup().await?;
/// # Ok(())
/// # }
/// ```
#[must_use = "the owner can wait for or clean up the program"]
pub struct Program {
    server: Server,
    lease: ProgramLease,
    runtime: Runtime,
    state: State,
}

enum State {
    Preparing,
    Gated,
    Pinned { _terminal: File },
    Cleaned,
}

impl fmt::Debug for Program {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Program")
            .field("pane", self.pane_key())
            .finish_non_exhaustive()
    }
}

impl Program {
    /// Identify the terminal; input and cleanup use the additional launch guard.
    #[must_use]
    pub const fn pane_key(&self) -> &PaneKey {
        self.lease.pane()
    }

    /// Identify the dedicated session created for this program.
    #[must_use]
    pub fn session_id(&self) -> SessionId {
        self.lease.session()
    }

    /// Type literal text followed by Enter while this application owns the pane.
    ///
    /// # Errors
    ///
    /// Returns a lost identity or a dispatch refusal.
    ///
    /// # Cancel safety
    ///
    /// Dropping the future can leave text on the input line before Enter.
    pub async fn send_line(&self, text: impl Into<OsString>) -> Result<(), ProgramError> {
        checked(&self.server, &self.lease, self.lease.send_line(text.into())).await?;
        Ok(())
    }

    /// Resize the owned terminal in columns and rows.
    ///
    /// # Errors
    ///
    /// Returns a lost identity or a dispatch refusal.
    pub async fn resize(&self, columns: u32, rows: u32) -> Result<(), ProgramError> {
        checked(&self.server, &self.lease, self.lease.resize(columns, rows)).await?;
        Ok(())
    }

    /// Wait for the exit marker and capture the retained visible screen.
    ///
    /// The timeout covers observation and capture. Multiple waits may observe
    /// the same retained terminal concurrently.
    ///
    /// # Errors
    ///
    /// Returns a timeout, loss of identity or failure to read the outcome.
    ///
    /// # Cancel safety
    ///
    /// Dropping this future stops observation. The owner remains available
    /// to wait again or to clean up.
    pub async fn wait(&self, timeout: Duration) -> Result<ProgramCompletion, ProgramError> {
        let start = std::time::Instant::now();
        let mut interval = Duration::from_millis(10);
        loop {
            let remaining = || timeout.saturating_sub(start.elapsed());
            let result = run_before(
                &self.server,
                remaining(),
                CommandChain::new(self.lease.observation()),
            )
            .await?;
            let result = validate(&self.lease, result)?;
            if let Some((exit, height)) = exit_status(&self.lease, result.stdout())? {
                let capture =
                    run_before(&self.server, remaining(), self.lease.capture(height.get())).await?;
                if self.lease.capture_height_changed(&capture) {
                    continue;
                }
                let capture = validate(&self.lease, capture)?;
                let screen = ProgramLease::decode_screen(height, capture).map_err(Error::from)?;
                return Ok(ProgramCompletion { exit, screen });
            }
            crate::program_runtime::pause(interval.min(remaining())).await;
            interval = (interval * 2).min(Duration::from_millis(250));
        }
    }

    /// Remove the owned terminal, including a running application.
    ///
    /// If the same daemon has already removed the pane, cleanup is complete.
    ///
    /// # Errors
    ///
    /// Returns a lost identity or a cleanup failure. The handle remains
    /// available for inspection and retry.
    ///
    /// # Cancel safety
    ///
    /// tmux may accept the removal before the future is dropped. Retry using
    /// this same owner to confirm the terminal is absent.
    pub async fn cleanup(&mut self) -> Result<(), ProgramError> {
        if !matches!(self.state, State::Cleaned) {
            cleanup(&self.server, &self.lease, &self.state).await?;
            self.state = State::Cleaned;
        }
        Ok(())
    }
}

impl Drop for Program {
    fn drop(&mut self) {
        if matches!(self.state, State::Cleaned) {
            return;
        }
        let server = self.server.clone();
        let lease = self.lease.clone();
        let state = std::mem::replace(&mut self.state, State::Cleaned);
        self.runtime.finish(async move {
            let outcome = cleanup(&server, &lease, &state).await;
            #[cfg(feature = "tracing")]
            if let Err(error) = &outcome {
                tracing::debug!(%error, "owned program cleanup failed");
            }
            let _ = outcome;
        });
    }
}

/// A completed run with its optional retained program owner.
///
/// # Examples
///
/// ```
/// # fn inspect(result: libtmux_tokio::ProgramRun) {
/// println!("{:?}", result.completion.exit);
/// # }
/// # let _ = inspect;
/// ```
#[derive(Debug)]
pub struct ProgramRun {
    /// The exit and final visible terminal screen.
    pub completion: ProgramCompletion,
    /// Present when retention was requested.
    pub retained: Option<Program>,
}

/// Why an owned program operation could not complete.
///
/// # Examples
///
/// ```
/// use libtmux_tokio::ProgramError;
///
/// assert!(matches!(ProgramError::TimedOut, ProgramError::TimedOut));
/// ```
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ProgramError {
    /// The native client or tmux refused the operation.
    #[error(transparent)]
    Driver(Box<Error>),
    /// The pane no longer hosts this launch.
    #[error("pane {0} no longer matches the owned program")]
    LostIdentity(PaneId),
    /// The launch gate or completion deadline elapsed.
    #[error("the owned program operation exceeded its deadline")]
    TimedOut,
    /// The response did not identify a single process outcome.
    #[error("tmux returned an incomplete program outcome")]
    InvalidObservation,
    /// The client could not retain a descriptor for the launched terminal.
    #[error("could not retain the owned terminal ({0})")]
    TerminalUnavailable(#[source] std::io::Error),
    /// tmux may have accepted creation or launch before dispatch failed.
    #[error("the program launch outcome is unknown")]
    IndeterminateDispatch(#[source] Box<Error>),
    /// The setup task stopped before reporting an outcome.
    #[error("the program setup supervisor stopped")]
    SetupInterrupted,
}

impl From<Error> for ProgramError {
    fn from(error: Error) -> Self {
        Self::Driver(Box::new(error))
    }
}

/// A failed setup or run, with evidence retained from later stages.
///
/// # Examples
///
/// ```
/// # fn inspect(failure: libtmux_tokio::ProgramFailure) {
/// eprintln!("{}", failure.error);
/// if let Some(cleanup) = failure.cleanup_error {
///     eprintln!("{cleanup}");
/// }
/// # }
/// # let _ = inspect;
/// ```
#[derive(Debug, thiserror::Error)]
#[error("{error}")]
pub struct ProgramFailure {
    /// The first failure, or the cleanup failure after a successful wait.
    #[source]
    pub error: ProgramError,
    /// A cleanup failure after the first failure.
    pub cleanup_error: Option<ProgramError>,
    /// Terminal output and exit status obtained before cleanup failed.
    pub completion: Option<ProgramCompletion>,
    /// The owner remains available when cleanup failed.
    pub program: Option<Box<Program>>,
}

impl From<ProgramError> for ProgramFailure {
    fn from(error: ProgramError) -> Self {
        Self {
            error,
            cleanup_error: None,
            completion: None,
            program: None,
        }
    }
}

impl From<Error> for ProgramFailure {
    fn from(error: Error) -> Self {
        ProgramError::from(error).into()
    }
}

impl Server {
    /// Start a literal program on the connected tmux daemon.
    ///
    /// Uses a detached session and requires tmux 3.8. The client holds the
    /// terminal descriptor until cleanup. On Linux, the daemon's terminal
    /// must be accessible through its process directory in `/proc`.
    ///
    /// # Errors
    ///
    /// Refuses an absent, replaced or unsupported daemon before pane creation
    /// and reports terminal access, setup, launch and cleanup errors.
    ///
    /// # Cancel safety
    ///
    /// Setup runs on a supervised task. If the caller drops the future, the
    /// task attempts cleanup for a verified creation while the runtime lives.
    pub async fn spawn_program(&self, request: ProgramRequest) -> Result<Program, ProgramFailure> {
        let server = self.clone();
        Runtime::start(async move { server.setup_program(request).await }).await?
    }

    async fn setup_program(&self, request: ProgramRequest) -> Result<Program, ProgramFailure> {
        let generation = self.generation().await?;
        let bound = self.bound_to(generation)?;
        let version = bound.daemon_version().await?;
        version
            .require("owned pane programs", crate::since::OWNED_PROGRAM)
            .map_err(Error::from)?;
        let server = Server::from_core(Arc::new(Core::new(self.core.configuration().clone())))
            .bound_to(generation)?;
        let nonce = nonce()?;
        let (receipt, creation_error) = match server.new_session(request.session(nonce)).await {
            Ok(receipt) => (receipt, None),
            Err(error) => {
                let Some(receipt) = error.creation_receipt().cloned() else {
                    let error =
                        if error.operation_effect() == Some(libtmux_core::Effect::NotSubmitted) {
                            error.into()
                        } else {
                            ProgramError::IndeterminateDispatch(Box::new(error))
                        };
                    return Err(error.into());
                };
                (receipt, Some(error))
            }
        };
        let mut program = Program {
            server,
            lease: ProgramLease::new(receipt, nonce),
            runtime: Runtime::new(),
            state: State::Preparing,
        };
        if let Some(error) = creation_error {
            return Err(fail(program, error.into()).await);
        }
        if let Err(error) = checked(&program.server, &program.lease, program.lease.prepare()).await
        {
            return Err(fail(program, error).await);
        }
        if let Err(error) = program.launch(request.program()).await {
            return Err(fail(program, error).await);
        }
        Ok(program)
    }

    /// Run a literal program to exit using the same owner as [`Self::spawn_program`].
    ///
    /// The timeout begins after setup. The method attempts cleanup after a
    /// timeout or an observation failure. Retention applies to successful
    /// completion and returns the owner for later cleanup.
    ///
    /// # Errors
    ///
    /// Returns the failed stage, retaining any completion or owner after a
    /// cleanup failure.
    ///
    /// # Cancel safety
    ///
    /// Dropping this future schedules cleanup while the runtime stays alive.
    pub async fn run_program(
        &self,
        request: ProgramRequest,
        timeout: Duration,
    ) -> Result<ProgramRun, ProgramFailure> {
        let retain = request.retained();
        let mut program = self.spawn_program(request).await?;
        let completion = match program.wait(timeout).await {
            Ok(completion) => completion,
            Err(error) => return Err(fail(program, error).await),
        };
        if retain {
            return Ok(ProgramRun {
                completion,
                retained: Some(program),
            });
        }
        if let Err(error) = program.cleanup().await {
            return Err(ProgramFailure {
                error,
                cleanup_error: None,
                completion: Some(completion),
                program: Some(Box::new(program)),
            });
        }
        Ok(ProgramRun {
            completion,
            retained: None,
        })
    }
}

impl Program {
    async fn launch(&mut self, program: crate::PaneProgram) -> Result<(), ProgramError> {
        let socket = self.server.socket_path().to_path_buf();
        let tmux = self
            .server
            .resolved_tmux_executable()
            .unwrap_or_else(|| PathBuf::from(self.server.tmux_executable()));
        self.state = State::Gated;
        let result = checked(
            &self.server,
            &self.lease,
            self.lease.launch(program, tmux.as_os_str(), &socket),
        )
        .await
        .map_err(|error| match error {
            ProgramError::Driver(error) => ProgramError::IndeterminateDispatch(error),
            error => error,
        })?;
        let path = self
            .lease
            .observation_row(result.stdout())
            .ok_or(ProgramError::InvalidObservation)?;
        let path = PathBuf::from(OsString::from_vec(path.to_vec()));
        let terminal =
            crate::program_runtime::pin(socket, self.pane_key().generation(), path).await?;
        let timeout = self.server.default_timeout();
        let start = std::time::Instant::now();
        let remaining = || timeout.saturating_sub(start.elapsed());
        let waiter = loop {
            let result = run_before(&self.server, remaining(), self.lease.gate_waiter()).await?;
            let result = validate(&self.lease, result)?;
            if !result.stdout().is_empty() {
                break native_row(result.stdout())?;
            }
            crate::program_runtime::pause(Duration::from_millis(10).min(remaining())).await;
        };
        run_before(&self.server, remaining(), self.lease.release_gate(waiter))
            .await
            .and_then(|result| validate(&self.lease, result))?;
        // The gate verifies the originally launched PID still owns this terminal.
        self.state = State::Pinned {
            _terminal: terminal,
        };
        Ok(())
    }
}

fn native_row(bytes: &[u8]) -> Result<OsString, ProgramError> {
    bytes
        .strip_suffix(b"\n")
        .filter(|row| !row.contains(&b'\n'))
        .map(|row| OsString::from_vec(row.to_vec()))
        .ok_or(ProgramError::InvalidObservation)
}

async fn fail(mut program: Program, error: ProgramError) -> ProgramFailure {
    match program.cleanup().await {
        Ok(()) => error.into(),
        Err(cleanup_error) => ProgramFailure {
            error,
            cleanup_error: Some(cleanup_error),
            completion: None,
            program: Some(Box::new(program)),
        },
    }
}

async fn checked(
    server: &Server,
    lease: &ProgramLease,
    chain: CommandChain,
) -> Result<CommandResult, ProgramError> {
    let result = server.chain(chain).await?;
    validate(lease, result)
}

fn validate(lease: &ProgramLease, result: CommandResult) -> Result<CommandResult, ProgramError> {
    if result.success() {
        return Ok(result);
    }
    if result.stderr().ends_with(b"syntax error\n") {
        return Err(ProgramError::LostIdentity(lease.pane_id()));
    }
    let error = Error::from_refused_result(
        "owned pane program",
        &result,
        Some(std::ffi::OsStr::new(lease.pane_id().as_ref())),
    );
    Err(error.into())
}

async fn cleanup(server: &Server, lease: &ProgramLease, state: &State) -> Result<(), ProgramError> {
    let chain = match state {
        State::Preparing => lease.cleanup_preparation(),
        State::Gated => lease.cleanup_gate(),
        State::Pinned { .. } => lease.cleanup(),
        State::Cleaned => return Ok(()),
    };
    match checked(server, lease, chain).await {
        Ok(_) => Ok(()),
        Err(lost @ ProgramError::LostIdentity(_)) => {
            match server.pane_by_id(&lease.pane_id()).await {
                Ok(None) => Ok(()),
                Ok(Some(_)) => Err(lost),
                Err(error)
                    if error.is_object_gone()
                        || matches!(
                            error, Error::CommandFailed { ref stderr, .. } if stderr == "syntax error\n"
                        ) =>
                {
                    Err(lost)
                }
                Err(error) => Err(error.into()),
            }
        }
        Err(error) => Err(error),
    }
}

fn exit_status(
    lease: &ProgramLease,
    response: &[u8],
) -> Result<Option<(ProgramExit, NonZeroU32)>, ProgramError> {
    let row = lease
        .observation_row(response)
        .ok_or(ProgramError::InvalidObservation)?;
    let fields: Vec<_> = row.split(|byte| *byte == b'|').collect();
    match fields.as_slice() {
        [b"1", _, b"1", _, height, status, signal] => {
            let height = std::str::from_utf8(height)
                .ok()
                .and_then(|text| text.parse().ok())
                .ok_or(ProgramError::InvalidObservation)?;
            let exit = match (*status, *signal) {
                (status, b"") => ProgramExit::Status(
                    std::str::from_utf8(status)
                        .ok()
                        .and_then(|text| text.parse().ok())
                        .ok_or(ProgramError::InvalidObservation)?,
                ),
                (b"", signal) => ProgramExit::Signal(TmuxText::from(signal.to_vec())),
                _ => return Err(ProgramError::InvalidObservation),
            };
            Ok(Some((exit, height)))
        }
        [b"1", b"1", b"0", ..] | [b"1", b"0", b"0", b"", ..] => Ok(None),
        [b"0", ..] | [b"1", b"0", b"0", ..] => Err(ProgramError::LostIdentity(lease.pane_id())),
        _ => Err(ProgramError::InvalidObservation),
    }
}
