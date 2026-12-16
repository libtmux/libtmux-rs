//! A private daemon whose lifetime is bounded by its owner.

mod runtime;

use std::fmt;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command as ProcessCommand, Stdio};
use std::time::{Duration, Instant};

use crate::owned_socket::{CONFIG_NAME, SOCKET_NAME, SocketFiles};
use crate::tokio::{Error, Server, ServerBuilder};
use crate::{ScopeError, TemporaryServerError, TemporaryServerErrorKind};
use rustix::io::Errno;
use rustix::process::{Pid, Signal, getpgid, kill_process, kill_process_group};

pub(super) const CLEANUP_POLL_INTERVAL: Duration = Duration::from_millis(1);
const STARTUP_TIMEOUT: Duration = Duration::from_secs(5);

#[cfg(any(
    target_os = "cygwin",
    target_os = "horizon",
    target_os = "openbsd",
    target_os = "redox",
    target_os = "wasi"
))]
const FALLBACK_GRACE_CEILING: Duration = Duration::from_secs(5);

#[cfg(any(
    target_os = "cygwin",
    target_os = "horizon",
    target_os = "openbsd",
    target_os = "redox",
    target_os = "wasi"
))]
pub(super) const PLATFORM_FALLBACK_GRACE_CEILING: Option<Duration> = Some(FALLBACK_GRACE_CEILING);

#[cfg(not(any(
    target_os = "cygwin",
    target_os = "horizon",
    target_os = "openbsd",
    target_os = "redox",
    target_os = "wasi"
)))]
pub(super) const PLATFORM_FALLBACK_GRACE_CEILING: Option<Duration> = None;

// The observer travels with the child owner so startup and graceful cleanup
// preserve the same non-reaping result on every supported Unix target.
pub(super) type LeaderObserver = fn(Pid) -> LeaderObservation;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum LeaderObservation {
    Running,
    ExitedUnreaped,
    ExternallyReaped,
    Failed,
}

/// An isolated tmux daemon and its private socket directory.
///
/// The daemon starts without sessions and stays up when the last session ends.
/// An explicit [`shutdown`](Self::shutdown) reports cleanup failures. Dropping
/// the guard synchronously stops the daemon and removes its files on a
/// best-effort basis. A live control client can delay directory removal.
/// Exiting the process without running destructors skips this cleanup.
///
/// # Examples
///
/// ```no_run
/// use libtmux::tokio::Server;
///
/// # async fn example(root: &std::path::Path) -> Result<(), Box<dyn std::error::Error>> {
/// let guard = Server::temporary_in(root).await?;
/// let server = guard.server();
/// server.new_session("work").await?;
/// guard.shutdown().await?;
/// # Ok(())
/// # }
/// ```
#[must_use = "keep the guard alive until you finish using the daemon"]
pub struct TemporaryServer {
    server: Server,
    pub(super) daemon_pid: u32,
    lifecycle_timeout: Duration,
    pub(super) lifecycle: Option<Lifecycle>,
}

impl fmt::Debug for TemporaryServer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TemporaryServer")
            .field("daemon_pid", &self.daemon_pid)
            .finish_non_exhaustive()
    }
}

impl Server {
    /// Start a private tmux server under `TMUX_TMPDIR`, or the system temporary
    /// directory when the variable is unset or empty.
    ///
    /// The daemon starts empty and ignores the user's tmux configuration.
    /// Use [`Self::temporary_in`] to choose a shorter root.
    ///
    /// # Examples
    ///
    /// ```
    /// use libtmux::tokio::Server;
    ///
    /// # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    /// # runtime.block_on(async {
    /// let guard = Server::temporary().await?;
    /// let session = guard.server().new_session("work").await?;
    /// println!("{}", session.session());
    /// guard.shutdown().await?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// # })?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// # Errors
    ///
    /// Returns [`TemporaryServerError`] if setup, startup or readiness fails.
    pub async fn temporary() -> Result<TemporaryServer, TemporaryServerError> {
        let root = std::env::var_os("TMUX_TMPDIR")
            .filter(|value| !value.is_empty())
            .map_or_else(std::env::temp_dir, PathBuf::from);
        Self::temporary_in(root).await
    }

    /// Run an operation on a private server and wait for it to shut down.
    ///
    /// The server starts empty. The operation may use any number of sessions.
    /// If the operation panics, the guard attempts cleanup during unwinding.
    ///
    /// # Examples
    ///
    /// ```
    /// use libtmux::tokio::Server;
    ///
    /// # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    /// # runtime.block_on(async {
    /// let receipt = Server::with_temporary(async |server| {
    ///     server.new_session("work").await
    /// }).await?;
    /// println!("Closed session {}", receipt.session());
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// # })?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// # Errors
    ///
    /// Flattens startup, operation, and shutdown errors into [`Error`]. Use
    /// [`Self::try_with_temporary`] when returning a custom error type `E` or
    /// recovering `T` after a cleanup failure.
    /// [`TemporaryServerError::retained_directory`] locates leftover files via
    /// [`std::error::Error::source`] on startup or shutdown failure, or on the
    /// cleanup half of [`Error::OperationAndCleanup`] when both operation and
    /// cleanup fail.
    ///
    /// # Cancel safety
    ///
    /// Dropping the future triggers the guard's fallback cleanup. Shutdown
    /// errors are available only when the operation runs to completion.
    pub async fn with_temporary<T>(
        operation: impl AsyncFnOnce(&Server) -> Result<T, Error>,
    ) -> Result<T, Error> {
        Self::try_with_temporary(operation)
            .await
            .map_err(ScopeError::into_error)
    }

    /// Run an operation with a custom error type on a private server.
    ///
    /// [`ScopeError`] preserves `E` without converting into [`Error`], retains
    /// `T` when cleanup fails after a successful operation, and separates
    /// startup, operation, and cleanup failures.
    ///
    /// # Examples
    ///
    /// ```
    /// use libtmux::tokio::Server;
    ///
    /// # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    /// # runtime.block_on(async {
    /// let count = Server::try_with_temporary(async |server| {
    ///     Ok::<_, &'static str>(server.sessions().await.map_err(|_| "list failed")?.len())
    /// }).await?;
    /// assert_eq!(count, 0);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// # })?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// # Errors
    ///
    /// [`ScopeError`] preserves the operation result if cleanup fails. Use
    /// [`TemporaryServerError::retained_directory`] to locate leftover files.
    ///
    /// # Cancel safety
    ///
    /// Dropping the future triggers the guard's fallback cleanup. Shutdown
    /// errors are available only when the operation runs to completion.
    pub async fn try_with_temporary<T, E>(
        operation: impl AsyncFnOnce(&Server) -> Result<T, E>,
    ) -> Result<T, ScopeError<T, E, TemporaryServerError>> {
        let guard = Self::temporary().await.map_err(ScopeError::Creation)?;
        let result = operation(guard.server()).await;
        ScopeError::after_cleanup(result, guard.shutdown().await)
    }

    /// Start a private tmux daemon in a new directory under an existing `root`.
    ///
    /// The daemon uses `tmux` from `PATH` and skips the user's tmux configuration.
    /// Panes inherit the caller's environment and use tmux's default shell.
    /// The guard owns the daemon and its process group. Processes that leave
    /// the group and ignore terminal hangup may outlive it.
    /// Choose a short root that other users cannot rename or replace.
    ///
    /// # Errors
    ///
    /// Returns [`TemporaryServerError`] when setup, startup, readiness or
    /// rollback fails. Shorten `root` if the generated socket path is too long.
    ///
    /// # Cancel safety
    ///
    /// Cancelling a queued launch prevents it from running. A launch already
    /// running on a worker may finish after cancellation. Its owner stops
    /// the daemon and removes its files. Cleanup errors go unreported.
    pub async fn temporary_in(
        root: impl AsRef<Path>,
    ) -> Result<TemporaryServer, TemporaryServerError> {
        let root = root.as_ref().to_owned();
        TemporaryServer::start(
            Self::builder(),
            move || OwnedFiles::create_in(&root, None, |_| {}),
            STARTUP_TIMEOUT,
            leader_exited_unreaped,
            PLATFORM_FALLBACK_GRACE_CEILING,
            |command| {
                for name in [
                    "TMUX",
                    "TMUX_PANE",
                    "LIBTMUX_SOCKET",
                    "LIBTMUX_SOCKET_PATH",
                    "LIBTMUX_SOCKET_NAME",
                ] {
                    command.env_remove(name);
                }
            },
        )
        .await
    }
}

impl TemporaryServer {
    /// Borrow the client. Clones stay bound to the same daemon.
    #[must_use]
    pub const fn server(&self) -> &Server {
        &self.server
    }

    pub(super) async fn start(
        builder: ServerBuilder,
        create_files: impl FnOnce() -> Result<OwnedFiles, TemporaryServerError> + Send + 'static,
        lifecycle_timeout: Duration,
        leader_observer: LeaderObserver,
        fallback_grace_ceiling: Option<Duration>,
        configure: impl FnOnce(&mut ProcessCommand) + Send + 'static,
    ) -> Result<Self, TemporaryServerError> {
        let (server, mut lifecycle) = runtime::launch(move || {
            let mut files = create_files()?;
            let server = builder
                .socket_path(&files.socket_path)
                .config_file(&files.config_path)
                .prevent_server_start()
                .build()
                .map_err(|error| files.rollback(TemporaryServerError::configuration(&error)))?;
            let mut command = ProcessCommand::new(server.tmux_executable());
            command
                .arg("-D")
                .arg("-S")
                .arg(&files.socket_path)
                .arg("-f")
                .arg(&files.config_path)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .process_group(0);
            configure(&mut command);
            if let Some(containment) = &files.containment {
                containment.configure(&mut command);
            }
            let child = match command.spawn() {
                Ok(child) => child,
                Err(error) => {
                    let kind = if error.kind() == std::io::ErrorKind::NotFound {
                        TemporaryServerErrorKind::ExecutableNotFound
                    } else {
                        TemporaryServerErrorKind::DaemonSpawnFailed
                    };
                    // No request has reached the client executor yet.
                    return Err(files.rollback(TemporaryServerError::new(kind)));
                }
            };
            let lifecycle = Lifecycle::new_with_leader_observer(
                child,
                files,
                leader_observer,
                fallback_grace_ceiling,
            );
            Ok((server, lifecycle))
        })
        .await?;
        match lifecycle.ready(&server, lifecycle_timeout).await {
            Ok((daemon_pid, server)) => Ok(Self {
                server,
                daemon_pid,
                lifecycle_timeout,
                lifecycle: Some(lifecycle),
            }),
            Err(kind) => {
                let executor = close_executor(&server).await;
                Err(lifecycle.rollback(kind, executor))
            }
        }
    }

    /// Close the shared client, kill all sessions and wait for the daemon.
    ///
    /// # Errors
    ///
    /// Returns [`TemporaryServerErrorKind::ShutdownFailed`] for an executor
    /// failure or if the daemon could not be stopped and reaped. It may have
    /// already exited with any status. [`TemporaryServerErrorKind::CleanupFailed`]
    /// means files remain. Unrelated files in the private directory are preserved.
    ///
    /// # Cancel safety
    ///
    /// If cancelled, the guard or an already started cleanup task finishes
    /// teardown without reporting any errors.
    pub async fn shutdown(mut self) -> Result<(), TemporaryServerError> {
        let executor = close_executor(&self.server).await;
        let lifecycle = self.lifecycle.take().ok_or_else(|| {
            TemporaryServerError::at(
                TemporaryServerErrorKind::CleanupFailed,
                "lifecycle already taken",
            )
        })?;
        let cleanup = runtime::finish(lifecycle, self.lifecycle_timeout).await;
        match executor {
            Ok(()) => cleanup,
            Err(error) => Err(error.after_cleanup(cleanup)),
        }
    }
}

async fn close_executor(server: &Server) -> Result<(), TemporaryServerError> {
    server
        .shutdown()
        .await
        .map_err(|_| TemporaryServerError::at(TemporaryServerErrorKind::ShutdownFailed, "executor"))
}

/// Additional process ownership beyond the daemon's process group.
pub(super) trait Containment: Send + Sync {
    fn configure(&self, command: &mut ProcessCommand);
    fn terminate(&self) -> bool;
}

pub(super) struct OwnedFiles {
    pub(super) socket_path: PathBuf,
    pub(super) config_path: PathBuf,
    directory: SocketFiles,
    pub(super) containment: Option<Box<dyn Containment>>,
    cleanup_armed: bool,
}

impl OwnedFiles {
    pub(super) fn create_in(
        root: &Path,
        config: Option<&[u8]>,
        hook: impl FnOnce(&Path),
    ) -> Result<Self, TemporaryServerError> {
        let (path, directory) = SocketFiles::create_in(root, config.is_some(), hook)?;
        let mut files = Self {
            socket_path: path.join(SOCKET_NAME),
            config_path: if config.is_some() {
                path.join(CONFIG_NAME)
            } else {
                PathBuf::from("/dev/null")
            },
            directory,
            containment: None,
            cleanup_armed: true,
        };
        if files.directory.prepare(config).is_err() {
            return Err(files.rollback(TemporaryServerError::new(
                TemporaryServerErrorKind::FilesystemSetupFailed,
            )));
        }
        Ok(files)
    }

    fn rollback(&mut self, error: TemporaryServerError) -> TemporaryServerError {
        if self.cleanup() {
            error
        } else {
            error.after_cleanup(Err(TemporaryServerError::at(
                TemporaryServerErrorKind::CleanupFailed,
                "files remain",
            )
            .retained_at(&self.socket_path)))
        }
    }

    pub(super) fn retain_until_contained(&mut self) {
        self.cleanup_armed = false;
    }

    fn cleanup_after_containment(&mut self) -> bool {
        self.cleanup_armed = true;
        self.cleanup()
    }

    fn cleanup(&mut self) -> bool {
        let cleaned = self.directory.cleanup(&self.socket_path);
        if cleaned {
            self.cleanup_armed = false;
        }
        cleaned
    }
}

impl Drop for OwnedFiles {
    fn drop(&mut self) {
        if self.cleanup_armed {
            self.cleanup();
        }
    }
}

pub(super) struct Lifecycle {
    child: Child,
    pid: Pid,
    files: OwnedFiles,
    leader_observer: LeaderObserver,
    fallback_grace_ceiling: Option<Duration>,
    leader_state: LeaderState,
    cleanup_pending: bool,
    /// Which sub-condition failed, for a cleanup that did.
    ///
    /// A server failing on a machine the author does not have is debugged
    /// from this alone, and "shutdown failed" names four different problems.
    failure: Option<String>,
}

#[derive(Clone, Copy, Debug)]
enum LeaderState {
    Waitable,
    Reaped(std::process::ExitStatus),
    Lost,
}

#[derive(Clone, Copy)]
pub(super) enum CleanupOutcome {
    Complete,
    LifecycleFailed,
    FilesystemFailed,
    LifecycleAndFilesystemFailed,
}

impl Lifecycle {
    fn finish(mut self, timeout: Duration) -> Result<(), TemporaryServerError> {
        let outcome = self.cleanup(timeout);
        self.cleanup_result(outcome)
    }

    fn cleanup_result(&mut self, outcome: CleanupOutcome) -> Result<(), TemporaryServerError> {
        match outcome {
            CleanupOutcome::Complete => Ok(()),
            CleanupOutcome::LifecycleFailed | CleanupOutcome::LifecycleAndFilesystemFailed => {
                Err(TemporaryServerError::at(
                    TemporaryServerErrorKind::ShutdownFailed,
                    self.failure()
                        .unwrap_or_else(|| "daemon did not exit".to_owned()),
                )
                .retained_at(&self.files.socket_path))
            }
            CleanupOutcome::FilesystemFailed => Err(TemporaryServerError::at(
                TemporaryServerErrorKind::CleanupFailed,
                "files remain",
            )
            .retained_at(&self.files.socket_path)),
        }
    }

    async fn ready(
        &mut self,
        server: &Server,
        timeout: Duration,
    ) -> Result<(u32, Server), TemporaryServerErrorKind> {
        if getpgid(Some(self.pid)).ok() != Some(self.pid) {
            return Err(TemporaryServerErrorKind::DaemonSpawnFailed);
        }
        let daemon_pid = u32::try_from(self.pid.as_raw_pid())
            .map_err(|_| TemporaryServerErrorKind::DaemonSpawnFailed)?;
        let started = Instant::now();
        loop {
            match self.observe_leader() {
                LeaderObservation::ExitedUnreaped => {
                    return Err(TemporaryServerErrorKind::DaemonExited);
                }
                LeaderObservation::ExternallyReaped | LeaderObservation::Failed => {
                    return Err(TemporaryServerErrorKind::ShutdownFailed);
                }
                LeaderObservation::Running => {}
            }
            let remaining = remaining_timeout(started, timeout)
                .ok_or(TemporaryServerErrorKind::StartupTimedOut)?;
            match runtime::readiness_with_timeout(server, remaining).await {
                Err(()) => return Err(TemporaryServerErrorKind::StartupTimedOut),
                Ok(Ok(Some(found))) if found == daemon_pid => {
                    let files = &mut self.files.directory;
                    if files.is_fixture() {
                        return Ok((daemon_pid, server.clone()));
                    }
                    let entry = files
                        .socket_entry()
                        .ok_or(TemporaryServerErrorKind::ReadinessProbeFailed)?;
                    let remaining = remaining_timeout(started, timeout)
                        .ok_or(TemporaryServerErrorKind::StartupTimedOut)?;
                    let generation = runtime::generation(server, remaining).await?;
                    if generation.pid() != daemon_pid {
                        files.disown_socket();
                        return Err(TemporaryServerErrorKind::DaemonPidMismatch);
                    }
                    if !files.remember_socket(entry) {
                        return Err(TemporaryServerErrorKind::ReadinessProbeFailed);
                    }
                    let bound = server
                        .bound_to(generation)
                        .map_err(|_| TemporaryServerErrorKind::ReadinessProbeFailed)?;
                    return Ok((daemon_pid, bound));
                }
                Ok(Ok(Some(_))) => {
                    self.files.directory.disown_socket();
                    return Err(TemporaryServerErrorKind::DaemonPidMismatch);
                }
                Ok(Ok(None)) => runtime::yield_now().await,
                Ok(Err(())) => return Err(TemporaryServerErrorKind::ReadinessProbeFailed),
            }
        }
    }

    pub(super) fn new_with_leader_observer(
        child: Child,
        mut files: OwnedFiles,
        leader_observer: LeaderObserver,
        fallback_grace_ceiling: Option<Duration>,
    ) -> Self {
        let pid = Pid::from_child(&child);
        files.retain_until_contained();
        Self {
            child,
            pid,
            files,
            leader_observer,
            fallback_grace_ceiling,
            leader_state: LeaderState::Waitable,
            cleanup_pending: true,
            failure: None,
        }
    }

    fn observe_leader(&mut self) -> LeaderObservation {
        match self.leader_state {
            LeaderState::Reaped(_) => return LeaderObservation::ExitedUnreaped,
            LeaderState::Lost => return LeaderObservation::ExternallyReaped,
            LeaderState::Waitable => {}
        }
        let observation = (self.leader_observer)(self.pid);
        if matches!(
            observation,
            LeaderObservation::ExternallyReaped | LeaderObservation::Failed
        ) {
            self.leader_state = LeaderState::Lost;
        }
        observation
    }

    fn numeric_phase_is_safe(&mut self) -> bool {
        matches!(
            self.observe_leader(),
            LeaderObservation::Running | LeaderObservation::ExitedUnreaped
        ) && matches!(self.leader_state, LeaderState::Waitable)
    }

    #[cfg(all(feature = "test-support", test))]
    pub(super) fn numeric_signaling_retired(&self) -> bool {
        !matches!(self.leader_state, LeaderState::Waitable)
    }

    fn reaped_status(&self) -> Option<std::process::ExitStatus> {
        match self.leader_state {
            LeaderState::Reaped(status) => Some(status),
            LeaderState::Waitable | LeaderState::Lost => None,
        }
    }

    #[cfg(feature = "test-support")]
    pub(super) fn daemon_status(&mut self) -> Result<Option<std::process::ExitStatus>, ()> {
        if let Some(status) = self.reaped_status() {
            return Ok(Some(status));
        }
        if !matches!(self.leader_state, LeaderState::Waitable) {
            return Err(());
        }
        let status = self.child.try_wait().map_err(|_| ())?;
        if let Some(status) = status {
            self.leader_state = LeaderState::Reaped(status);
        }
        Ok(status)
    }

    pub(super) fn cleanup(&mut self, timeout: Duration) -> CleanupOutcome {
        let (_, lifecycle_ok) = self.terminate_gracefully(timeout);
        let filesystem_ok = lifecycle_ok && self.files.cleanup_after_containment();
        CleanupOutcome::from_results(lifecycle_ok, filesystem_ok)
    }

    pub(super) fn force_cleanup(&mut self) -> CleanupOutcome {
        let (_, lifecycle_ok) = self.terminate_forced();
        let filesystem_ok = lifecycle_ok && self.files.cleanup_after_containment();
        CleanupOutcome::from_results(lifecycle_ok, filesystem_ok)
    }

    fn rollback(
        mut self,
        mut kind: TemporaryServerErrorKind,
        executor: Result<(), TemporaryServerError>,
    ) -> TemporaryServerError {
        let outcome = self.force_cleanup();
        // A daemon may have exited just as the readiness probe expired.
        if kind == TemporaryServerErrorKind::StartupTimedOut
            && self.reaped_status().is_some_and(|status| {
                std::os::unix::process::ExitStatusExt::signal(&status)
                    != Some(Signal::KILL.as_raw())
            })
        {
            kind = TemporaryServerErrorKind::DaemonExited;
        }
        TemporaryServerError::new(kind)
            .after_cleanup(executor)
            .after_cleanup(self.cleanup_result(outcome))
    }

    fn terminate_gracefully(
        &mut self,
        timeout: Duration,
    ) -> (Option<std::process::ExitStatus>, bool) {
        if !self.cleanup_pending {
            return (
                self.reaped_status(),
                matches!(self.leader_state, LeaderState::Reaped(_)),
            );
        }
        let mut lifecycle_ok = !matches!(self.leader_state, LeaderState::Lost);
        if matches!(self.leader_state, LeaderState::Waitable) {
            if self.numeric_phase_is_safe() {
                let outcome = kill_process(self.pid, Signal::TERM);
                if !signal_result(outcome) {
                    lifecycle_ok = false;
                    self.failure = Some(format!("TERM leader: {outcome:?}"));
                }
            } else {
                lifecycle_ok = false;
                self.failure = Some("leader unsafe before TERM".to_owned());
            }
        }
        let started = Instant::now();
        let graceful_timeout = leader_grace(timeout, self.fallback_grace_ceiling);
        while matches!(self.leader_state, LeaderState::Waitable)
            && remaining_timeout(started, graceful_timeout).is_some()
        {
            match self.observe_leader() {
                LeaderObservation::ExitedUnreaped => break,
                LeaderObservation::Running => {
                    std::thread::sleep(CLEANUP_POLL_INTERVAL);
                }
                LeaderObservation::ExternallyReaped | LeaderObservation::Failed => {
                    lifecycle_ok = false;
                    break;
                }
            }
        }
        self.force_leader_and_group(&mut lifecycle_ok);
        self.finish_cleanup(lifecycle_ok)
    }

    fn terminate_forced(&mut self) -> (Option<std::process::ExitStatus>, bool) {
        if !self.cleanup_pending {
            return (
                self.reaped_status(),
                matches!(self.leader_state, LeaderState::Reaped(_)),
            );
        }
        let mut lifecycle_ok = !matches!(self.leader_state, LeaderState::Lost);
        self.force_leader_and_group(&mut lifecycle_ok);
        self.finish_cleanup(lifecycle_ok)
    }

    fn force_leader_and_group(&mut self, lifecycle_ok: &mut bool) {
        if matches!(self.leader_state, LeaderState::Waitable) {
            if self.numeric_phase_is_safe() {
                let outcome = self.child.kill();
                let described = format!("{outcome:?}");
                if !child_kill_result(outcome) {
                    *lifecycle_ok = false;
                    self.failure = Some(format!("kill child: {described}"));
                }
            } else {
                *lifecycle_ok = false;
                self.failure = Some("leader unsafe before kill".to_owned());
            }
        }
        if matches!(self.leader_state, LeaderState::Waitable) {
            if self.numeric_phase_is_safe() {
                let outcome = kill_process_group(self.pid, Signal::KILL);
                if !group_signal_result(outcome) {
                    *lifecycle_ok = false;
                    self.failure = Some(format!("KILL group: {outcome:?}"));
                }
            } else {
                *lifecycle_ok = false;
                self.failure = Some("leader unsafe before group kill".to_owned());
            }
        }
        if matches!(self.leader_state, LeaderState::Waitable) {
            if self.numeric_phase_is_safe() {
                if let Ok(status) = self.child.wait() {
                    self.leader_state = LeaderState::Reaped(status);
                } else {
                    self.leader_state = LeaderState::Lost;
                    *lifecycle_ok = false;
                }
            } else {
                *lifecycle_ok = false;
            }
        }
    }

    fn finish_cleanup(
        &mut self,
        mut lifecycle_ok: bool,
    ) -> (Option<std::process::ExitStatus>, bool) {
        if !lifecycle_ok && self.failure.is_none() {
            self.failure = Some("signal or wait".to_owned());
        }
        if !matches!(self.leader_state, LeaderState::Reaped(_)) {
            lifecycle_ok = false;
            self.failure = Some(
                match self.leader_state {
                    LeaderState::Waitable => "leader still waitable",
                    LeaderState::Lost => "leader lost",
                    LeaderState::Reaped(_) => unreachable!(),
                }
                .to_owned(),
            );
        }
        if self
            .files
            .containment
            .as_ref()
            .is_some_and(|owner| !owner.terminate())
        {
            lifecycle_ok = false;
            self.failure = Some("containment sweep".to_owned());
        }
        self.cleanup_pending = false;
        (self.reaped_status(), lifecycle_ok)
    }

    /// Why the last cleanup failed, when it did.
    fn failure(&mut self) -> Option<String> {
        self.failure.take()
    }
}

impl CleanupOutcome {
    const fn from_results(lifecycle_ok: bool, filesystem_ok: bool) -> Self {
        match (lifecycle_ok, filesystem_ok) {
            (true, true) => Self::Complete,
            (false, true) => Self::LifecycleFailed,
            (true, false) => Self::FilesystemFailed,
            (false, false) => Self::LifecycleAndFilesystemFailed,
        }
    }
}

impl Drop for Lifecycle {
    fn drop(&mut self) {
        // Un-awaited drops (including scope interruption or post-runtime
        // cleanup) must reap the daemon and remove its socket directory inline.
        if self.cleanup_pending {
            self.force_cleanup();
        }
    }
}

fn leader_grace(timeout: Duration, ceiling: Option<Duration>) -> Duration {
    ceiling.map_or(timeout, |cap| timeout.min(cap))
}

#[test]
fn the_grace_ceiling_can_only_shorten_the_leader_wait() {
    let cap = Duration::from_millis(25);
    let shorter = Duration::from_millis(5);
    assert_eq!(leader_grace(shorter, Some(cap)), shorter);
    assert_eq!(leader_grace(Duration::MAX, Some(cap)), cap);
    assert_eq!(leader_grace(Duration::MAX, None), Duration::MAX);
}

fn remaining_timeout(started: Instant, timeout: Duration) -> Option<Duration> {
    timeout.checked_sub(started.elapsed())
}

fn signal_result(result: rustix::io::Result<()>) -> bool {
    matches!(result, Ok(()) | Err(Errno::SRCH))
}

/// Whether a sweep of the leader's process group did all it could.
///
/// `ESRCH` means the group is already gone, which is the outcome this is
/// trying to reach.
///
/// `EPERM` is accepted only away from Linux, and only here. macOS returns it
/// for the leader's own group once the leader has exited -- observed on every
/// fixture shutdown in CI, with the leader killed and reaped successfully in
/// the same cleanup, so the daemon is gone and only this sweep disagrees.
/// There is nothing further a caller can do about a group the kernel will not
/// let it signal, and the leader is handled separately either way. On Linux
/// the same errno would be a real permission bug worth failing on, so it is
/// not accepted there.
fn group_signal_result(result: rustix::io::Result<()>) -> bool {
    #[cfg(target_os = "linux")]
    {
        signal_result(result)
    }
    #[cfg(not(target_os = "linux"))]
    {
        matches!(result, Ok(()) | Err(Errno::SRCH | Errno::PERM))
    }
}

fn child_kill_result(result: std::io::Result<()>) -> bool {
    match result {
        Ok(()) => true,
        Err(error) => error.raw_os_error() == Some(Errno::SRCH.raw_os_error()),
    }
}

#[cfg(not(any(
    target_os = "cygwin",
    target_os = "horizon",
    target_os = "openbsd",
    target_os = "redox",
    target_os = "wasi"
)))]
pub(super) fn leader_exited_unreaped(pid: Pid) -> LeaderObservation {
    use rustix::process::{WaitId, WaitIdOptions, waitid};

    loop {
        match waitid(
            WaitId::Pid(pid),
            WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT,
        ) {
            Ok(Some(_)) => return LeaderObservation::ExitedUnreaped,
            Ok(None) => return LeaderObservation::Running,
            Err(Errno::INTR) => {}
            Err(Errno::CHILD) => return LeaderObservation::ExternallyReaped,
            Err(_) => return LeaderObservation::Failed,
        }
    }
}

#[cfg(any(
    target_os = "cygwin",
    target_os = "horizon",
    target_os = "openbsd",
    target_os = "redox",
    target_os = "wasi"
))]
pub(super) fn leader_exited_unreaped(_pid: Pid) -> LeaderObservation {
    LeaderObservation::Running
}
