use std::ffi::OsString;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use std::io;
#[cfg(feature = "control-mode")]
use std::process::Stdio;
#[cfg(feature = "control-mode")]
use std::sync::{Mutex, MutexGuard};

use rustix::process::{Pid, Signal, WaitId, WaitIdOptions, kill_process_group, waitid};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::time::Instant;

#[cfg(feature = "control-mode")]
use tokio::process::{ChildStdin, ChildStdout};
#[cfg(feature = "control-mode")]
use tokio::sync::{Notify, watch};

use crate::tokio::Error;
use crate::tokio::command::{CommandRequest, CommandSummary, RequestId};
#[cfg(feature = "control-mode")]
use crate::tokio::limits::ControlClientLimits;

pub(in crate::tokio) use super::launch::LaunchContext;

impl LaunchContext {
    /// Report whether a bare executable resolves through captured `PATH`.
    ///
    /// WSL may return `EIO`, rather than `NotFound`, when it does not.
    pub(in crate::tokio) fn executable_missing_from_path(&self) -> bool {
        let executable = Path::new(&self.executable);
        if executable.components().count() != 1 {
            return false;
        }

        let path = self
            .environment
            .iter()
            .rev()
            .find(|(key, _)| key == "PATH")
            .map_or_else(|| std::env::var_os("PATH"), |(_, value)| value.clone());
        let Some(path) = path else {
            return true;
        };

        !std::env::split_paths(&path).any(|directory| directory.join(executable).is_file())
    }
}

pub(in crate::tokio) fn validate_request(
    launch: &LaunchContext,
    request: &CommandRequest,
) -> Result<(), Error> {
    libtmux_core::driver::validate_argv(
        request.request_id(),
        launch.executable(),
        request.argv().iter().map(OsString::as_os_str),
        request.logical_subcommand_index(),
    )
}

#[derive(Clone)]
pub(in crate::tokio) struct ProcessAdmission {
    permits: Arc<Semaphore>,
    limit: usize,
    acquire_timeout: Option<Duration>,
}

impl ProcessAdmission {
    pub(in crate::tokio) fn new(limit: usize, acquire_timeout: Option<Duration>) -> Self {
        Self {
            permits: Arc::new(Semaphore::new(limit)),
            limit,
            acquire_timeout,
        }
    }

    pub(in crate::tokio) async fn acquire(
        &self,
        request_id: RequestId,
        command: &CommandSummary,
        deadline: Option<Instant>,
    ) -> Result<OwnedSemaphorePermit, Error> {
        let deadline = match (
            deadline,
            self.acquire_timeout
                .and_then(|timeout| Instant::now().checked_add(timeout)),
        ) {
            (Some(left), Some(right)) => Some(left.min(right)),
            (Some(deadline), None) | (None, Some(deadline)) => Some(deadline),
            (None, None) => None,
        };
        let acquired = match deadline {
            Some(deadline) => {
                match tokio::time::timeout_at(deadline, Arc::clone(&self.permits).acquire_owned())
                    .await
                {
                    Ok(acquired) => acquired,
                    Err(_) => {
                        return Err(Error::from_overloaded(
                            request_id.get(),
                            command.clone(),
                            self.limit,
                        ));
                    }
                }
            }
            None => Arc::clone(&self.permits).acquire_owned().await,
        };
        acquired.map_err(|_| Error::executor_shutdown(request_id.get(), command.clone()))
    }

    #[cfg(feature = "control-mode")]
    pub(in crate::tokio) fn close(&self) {
        self.permits.close();
    }
}

pub(in crate::tokio) struct ProcessGroupGuard {
    process_group: Option<Pid>,
    armed: bool,
}

impl ProcessGroupGuard {
    pub(in crate::tokio) fn new(child_id: Option<u32>) -> Self {
        let process_group = child_id
            .and_then(|value| i32::try_from(value).ok())
            .and_then(Pid::from_raw);
        Self {
            process_group,
            armed: true,
        }
    }

    #[cfg(feature = "test-support")]
    pub(in crate::tokio) const fn is_armed(&self) -> bool {
        self.armed
    }

    pub(in crate::tokio) fn signal(&self) {
        let _ = self.signal_checked();
    }

    pub(in crate::tokio) fn signal_checked(&self) -> io::Result<()> {
        if self.armed {
            if let Some(process_group) = self.process_group {
                return match kill_process_group(process_group, Signal::KILL) {
                    Ok(()) | Err(rustix::io::Errno::SRCH) => Ok(()),
                    Err(source) => Err(source.into()),
                };
            }
        }
        Ok(())
    }

    /// Stop remaining group members while the waitable leader still owns its PID.
    pub(in crate::tokio) async fn finish_group(&self) -> io::Result<()> {
        let leader = self
            .process_group
            .ok_or_else(|| io::Error::other("subprocess group identity is unavailable"))?;
        let mut changed = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::child())?;
        loop {
            match waitid(
                WaitId::Pid(leader),
                WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT,
            ) {
                Ok(Some(_)) => return self.signal_checked(),
                Ok(None) => {
                    changed.recv().await.ok_or_else(|| {
                        io::Error::new(io::ErrorKind::BrokenPipe, "child status signal closed")
                    })?;
                }
                Err(rustix::io::Errno::INTR) => {}
                Err(error) => return Err(error.into()),
            }
        }
    }

    pub(in crate::tokio) fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for ProcessGroupGuard {
    fn drop(&mut self) {
        self.signal();
    }
}

#[cfg(feature = "control-mode")]
#[derive(Clone)]
pub(in crate::tokio) struct PersistentClients {
    shared: Arc<PersistentShared>,
    admission: ProcessAdmission,
}

#[cfg(feature = "control-mode")]
struct PersistentShared {
    lifecycle: Mutex<PersistentLifecycle>,
    stopped: watch::Sender<bool>,
    empty: Notify,
}

#[cfg(feature = "control-mode")]
struct PersistentLifecycle {
    accepting: bool,
    active: usize,
}

#[cfg(feature = "control-mode")]
impl PersistentClients {
    pub(in crate::tokio) fn new(limits: ControlClientLimits) -> Self {
        Self::with_admission(ProcessAdmission::new(
            limits.clients(),
            limits.admission_timeout(),
        ))
    }

    /// A routed server shares the client limit and owns the children it starts.
    pub(in crate::tokio) fn for_routed_server(&self) -> Self {
        Self::with_admission(self.admission.clone())
    }

    fn with_admission(admission: ProcessAdmission) -> Self {
        let (stopped, _) = watch::channel(false);
        Self {
            shared: Arc::new(PersistentShared {
                lifecycle: Mutex::new(PersistentLifecycle {
                    accepting: true,
                    active: 0,
                }),
                stopped,
                empty: Notify::new(),
            }),
            admission,
        }
    }

    pub(in crate::tokio) async fn reserve(
        &self,
        request_id: RequestId,
        command: CommandSummary,
        deadline: Option<Instant>,
    ) -> Result<PersistentReservation, Error> {
        let permit = self
            .admission
            .acquire(request_id, &command, deadline)
            .await?;
        let stopped = {
            let mut lifecycle = lock_persistent(&self.shared);
            if !lifecycle.accepting {
                return Err(Error::executor_shutdown(request_id.get(), command));
            }
            lifecycle.active += 1;
            self.shared.stopped.subscribe()
        };

        Ok(PersistentReservation {
            pins: (),
            stopped,
            deadline,
            registration: PersistentRegistration {
                shared: Arc::clone(&self.shared),
                _permit: permit,
            },
        })
    }

    pub(in crate::tokio) fn close_admission(&self) {
        {
            let mut lifecycle = lock_persistent(&self.shared);
            lifecycle.accepting = false;
            self.shared.stopped.send_replace(true);
        }
        self.admission.close();
    }

    pub(in crate::tokio) async fn shutdown(&self) {
        self.close_admission();
        loop {
            let notified = self.shared.empty.notified();
            if lock_persistent(&self.shared).active == 0 {
                return;
            }
            notified.await;
        }
    }
}

#[cfg(feature = "control-mode")]
pub(in crate::tokio) struct PersistentReservation<P = ()> {
    // Release pins before waking shutdown, including in a cancelled blocking job.
    pub(in crate::tokio) pins: P,
    stopped: watch::Receiver<bool>,
    deadline: Option<Instant>,
    registration: PersistentRegistration,
}

#[cfg(feature = "control-mode")]
impl PersistentReservation {
    pub(in crate::tokio) fn stopped(&self) -> watch::Receiver<bool> {
        self.stopped.clone()
    }

    pub(in crate::tokio) fn with_pins(
        self,
        socket: super::control_socket::PinnedSocket,
        executable: super::control_socket::PinnedExecutable,
    ) -> PinnedReservation {
        PersistentReservation {
            pins: (socket, executable),
            stopped: self.stopped,
            deadline: self.deadline,
            registration: self.registration,
        }
    }
}

#[cfg(feature = "control-mode")]
type PinnedReservation = PersistentReservation<(
    super::control_socket::PinnedSocket,
    super::control_socket::PinnedExecutable,
)>;

#[cfg(feature = "control-mode")]
impl<P: Send + 'static> PersistentReservation<P> {
    async fn start<T: Send + 'static>(
        self,
        request: CommandRequest,
        spawn: impl FnOnce(Self, CommandRequest) -> Result<T, Error> + Send + 'static,
    ) -> Result<T, Error> {
        let (reply, result) = tokio::sync::oneshot::channel();
        tokio::task::spawn_blocking(move || {
            // A queued blocking worker can outlive the attach future.
            if reply.is_closed() {
                return;
            }
            let outcome = if *self.stopped.borrow() {
                Err(Error::executor_shutdown(
                    request.request_id().get(),
                    request.summary().clone(),
                ))
            } else if self
                .deadline
                .is_some_and(|deadline| Instant::now() >= deadline)
            {
                Err(Error::control_mode_dispatch_timeout())
            } else {
                spawn(self, request)
            };
            let _ = reply.send(outcome);
        });
        result.await.map_err(|_| Error::control_mode_closed())?
    }
}

#[cfg(feature = "control-mode")]
struct PersistentRegistration {
    shared: Arc<PersistentShared>,
    _permit: OwnedSemaphorePermit,
}

#[cfg(feature = "control-mode")]
impl Drop for PersistentRegistration {
    fn drop(&mut self) {
        let mut lifecycle = lock_persistent(&self.shared);
        lifecycle.active -= 1;
        let empty = lifecycle.active == 0;
        drop(lifecycle);
        if empty {
            self.shared.empty.notify_waiters();
        }
    }
}

/// Removes this control client's pid from the shared owned set on drop.
///
/// Lives on [`PersistentChild`] rather than on either half a caller splits
/// it into ([`crate::tokio::control::ControlSender`], [`crate::tokio::control::ControlEvents`]):
/// either can be dropped while the other keeps the connection, and the
/// underlying `Child` -- what this pid actually names -- lives exactly as
/// long as `PersistentChild` does.
#[cfg(feature = "control-mode")]
struct ControlClientPidGuard {
    pids: Arc<Mutex<std::collections::HashSet<u32>>>,
    pid: u32,
}

#[cfg(feature = "control-mode")]
impl Drop for ControlClientPidGuard {
    fn drop(&mut self) {
        self.pids
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&self.pid);
    }
}

#[cfg(feature = "control-mode")]
pub(in crate::tokio) struct PersistentChild {
    process_group: ProcessGroupGuard,
    child: super::subprocess::NativeChild,
    stdin: Option<ChildStdin>,
    stdout: Option<ChildStdout>,
    stopped: watch::Receiver<bool>,
    request_id: RequestId,
    command: CommandSummary,
    identity: libtmux_core::control::ControlIdentity,
    wrapper: Option<std::path::PathBuf>,
}

#[cfg(feature = "control-mode")]
impl PersistentChild {
    pub(in crate::tokio) async fn spawn(
        launch: LaunchContext,
        request: CommandRequest,
        reservation: PinnedReservation,
        control_client_pids: Arc<Mutex<std::collections::HashSet<u32>>>,
        identity: libtmux_core::control::ControlIdentity,
    ) -> Result<Self, Error> {
        let spawn = move |reservation: PinnedReservation, request: CommandRequest| {
            validate_request(&launch, &request)?;
            let mut command = launch.command(request.argv());
            command
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null());
            let (_, executable) = &reservation.pins;
            let wrapper = executable.wrapper().map(Path::to_owned);
            let mut child = super::subprocess::NativeChild::spawn(
                &mut command,
                Box::new((reservation.pins, reservation.registration)),
            )
            .map_err(Error::control_mode)?;
            // Drop the group guard before the child can enter its fallback reaper.
            let mut process_group = ProcessGroupGuard::new(child.id());
            if let Some(pid) = child.id() {
                control_client_pids
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .insert(pid);
                child.retain(ControlClientPidGuard {
                    pids: control_client_pids,
                    pid,
                });
            }
            let pipes = (|| {
                let native = child.child_mut()?;
                let stdin = native.stdin.take().map(ChildStdin::from_std).transpose()?;
                let stdout = native
                    .stdout
                    .take()
                    .map(ChildStdout::from_std)
                    .transpose()?;
                Ok::<_, io::Error>((stdin, stdout))
            })();
            let (stdin, stdout) = match pipes {
                Ok(pipes) => pipes,
                Err(source) => {
                    let primary = Error::control_mode(io::Error::from(source.kind()));
                    let group = process_group.signal_checked();
                    let kill = child.start_kill();
                    let waited = child.wait_blocking();
                    if waited.is_ok()
                        || waited.as_ref().is_err_and(|source| {
                            source.raw_os_error() == Some(rustix::io::Errno::CHILD.raw_os_error())
                        })
                    {
                        process_group.disarm();
                    }
                    if let Err(cleanup) = control_cleanup(
                        request.request_id(),
                        request.summary(),
                        group,
                        kill,
                        waited,
                    ) {
                        return Err(Error::OperationAndCleanup {
                            primary: Box::new(primary),
                            cleanup: Box::new(cleanup),
                        });
                    }
                    return Err(primary);
                }
            };
            Ok(Self {
                process_group,
                child,
                stdin,
                stdout,
                stopped: reservation.stopped,
                request_id: request.request_id(),
                command: request.summary().clone(),
                identity,
                wrapper,
            })
        };
        reservation.start(request, spawn).await
    }

    pub(in crate::tokio) fn wrapper(&self) -> Option<&Path> {
        self.wrapper.as_deref()
    }

    pub(in crate::tokio) fn version(&self) -> &crate::tokio::TmuxVersion {
        self.identity.version()
    }
    pub(in crate::tokio) const fn identity(&self) -> &libtmux_core::control::ControlIdentity {
        &self.identity
    }
    pub(in crate::tokio) fn take_stdin(&mut self) -> Option<ChildStdin> {
        self.stdin.take()
    }
    pub(in crate::tokio) fn take_stdout(&mut self) -> Option<ChildStdout> {
        self.stdout.take()
    }
    pub(in crate::tokio) fn stopped(&self) -> watch::Receiver<bool> {
        self.stopped.clone()
    }
    pub(in crate::tokio) fn shutdown_error(&self) -> Error {
        Error::executor_shutdown(self.request_id.get(), self.command.clone())
    }

    pub(in crate::tokio) async fn terminate(&mut self) -> Result<(), Error> {
        let group = self.process_group.signal_checked();
        let kill = self.child.start_kill();
        let waited = loop {
            match self.child.wait().await {
                Err(source) if source.kind() == io::ErrorKind::Interrupted => {}
                result => break result,
            }
        };
        if waited.is_ok()
            || waited.as_ref().is_err_and(|source| {
                source.raw_os_error() == Some(rustix::io::Errno::CHILD.raw_os_error())
            })
        {
            self.process_group.disarm();
        }
        control_cleanup(self.request_id, &self.command, group, kill, waited)
    }
}

pub(super) fn cleanup_result(
    request_id: u64,
    command: &CommandSummary,
    group: io::Result<()>,
    kill: io::Result<()>,
    waited: io::Result<()>,
) -> Result<(), Error> {
    let failures: Vec<_> = [
        ("process-group signal", group),
        ("direct-child signal", kill),
        ("child wait", waited),
    ]
    .into_iter()
    .filter_map(|(stage, result)| result.err().map(|source| (stage, source.kind())))
    .collect();
    if failures.is_empty() {
        Ok(())
    } else {
        Err(Error::wait_child(
            request_id,
            command.clone(),
            io::Error::other(
                failures
                    .iter()
                    .map(|(stage, kind)| format!("{stage} failed ({kind:?})"))
                    .collect::<Vec<_>>()
                    .join("; "),
            ),
        ))
    }
}

#[cfg(feature = "control-mode")]
fn control_cleanup(
    request_id: RequestId,
    command: &CommandSummary,
    group: io::Result<()>,
    kill: io::Result<()>,
    waited: io::Result<std::process::ExitStatus>,
) -> Result<(), Error> {
    let settled = |result: io::Result<()>| match result {
        Err(source) if source.raw_os_error() == Some(rustix::io::Errno::CHILD.raw_os_error()) => {
            Ok(())
        }
        other => other,
    };
    cleanup_result(
        request_id.get(),
        command,
        settled(group),
        settled(kill),
        settled(waited.map(|_| ())),
    )
}

#[cfg(feature = "control-mode")]
fn lock_persistent(shared: &PersistentShared) -> MutexGuard<'_, PersistentLifecycle> {
    shared
        .lifecycle
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use std::ffi::{OsStr, OsString};
    use std::os::unix::ffi::OsStringExt as _;
    use std::os::unix::fs::{PermissionsExt as _, symlink};
    use std::path::{Path, PathBuf};

    use super::LaunchContext;

    #[cfg(feature = "control-mode")]
    #[test]
    fn dropped_and_stopped_attaches_release_their_queued_startup() {
        use crate::tokio::command::{CommandRequest, RequestId};
        use crate::tokio::{Command, ControlClientLimits, Error};
        use std::time::Duration;
        use tokio::sync::oneshot;

        let runtime = tokio::runtime::Builder::new_current_thread()
            .max_blocking_threads(1)
            .enable_all()
            .build()
            .expect("runtime builds");
        runtime.block_on(async {
            let (occupied, ready) = oneshot::channel();
            let (release, blocked) = std::sync::mpsc::channel();
            let worker = tokio::task::spawn_blocking(move || {
                occupied.send(()).expect("runtime is listening");
                blocked
                    .recv_timeout(Duration::from_secs(10))
                    .expect("worker released");
            });
            ready.await.expect("only blocking worker is occupied");

            let queue = async |clients: &super::PersistentClients, id| {
                let id = RequestId::new(id);
                let request = CommandRequest::with_global_argv(id, &[], Command::new("attach"));
                let reservation = clients
                    .reserve(id, request.summary().clone(), None)
                    .await
                    .expect("admitted");
                let (spawned, observed) = oneshot::channel();
                let mut startup = Box::pin(reservation.start(request, move |_, _| {
                    spawned.send(()).expect("test observes startup");
                    Ok(())
                }));
                tokio::select! {
                    biased;
                    _ = &mut startup => panic!("worker started while the pool was occupied"),
                    () = std::future::ready(()) => {}
                }
                (startup, observed)
            };
            let first = super::PersistentClients::new(ControlClientLimits::default());
            let second = super::PersistentClients::new(ControlClientLimits::default());
            let (abandoned, first_spawn) = queue(&first, 1).await;
            let (shutting_down, second_spawn) = queue(&second, 2).await;
            drop(abandoned);
            let mut shutdown = Box::pin(second.shutdown());
            tokio::select! {
                biased;
                () = &mut shutdown => panic!("shutdown skipped the outstanding reservation"),
                () = std::future::ready(()) => {}
            }
            release.send(()).expect("worker released");
            assert!(
                first_spawn.await.is_err(),
                "an abandoned attach started its client"
            );
            assert!(matches!(
                shutting_down.await,
                Err(Error::ExecutorShutdown { .. })
            ));
            assert!(
                second_spawn.await.is_err(),
                "a stopped server started its client"
            );
            worker.await.expect("blocking worker exits");
            shutdown.await;
            first.shutdown().await;
        });
    }

    fn executable(path: &Path) {
        std::fs::write(path, b"#!/bin/sh\nexit 0\n").expect("fixture executable is written");
        let mut permissions = std::fs::metadata(path)
            .expect("fixture metadata")
            .permissions();
        permissions.set_mode(0o700);
        std::fs::set_permissions(path, permissions).expect("fixture executable is runnable");
    }

    fn launch(executable: impl Into<OsString>, cwd: &Path, path: Option<&OsStr>) -> LaunchContext {
        let launch = LaunchContext::new(executable).with_current_dir(cwd);
        match path {
            Some(path) => launch.with_environment("PATH", path),
            None => launch.with_environment_removed("PATH"),
        }
    }

    #[test]
    fn resolver_preserves_absolute_relative_and_symlink_paths() {
        let root = tempfile::tempdir().expect("temporary root");
        let bin = root.path().join("bin");
        std::fs::create_dir(&bin).expect("bin exists");
        let target = bin.join("real");
        let link = bin.join("wrapper");
        executable(&target);
        symlink(&target, &link).expect("symlink exists");

        assert_eq!(
            launch(&link, root.path(), None).resolved_executable(),
            Some(link.clone())
        );
        assert_eq!(
            launch("bin/wrapper", root.path(), None).resolved_executable(),
            Some(link)
        );
    }

    #[test]
    fn resolver_searches_captured_path_in_order() {
        let root = tempfile::tempdir().expect("temporary root");
        let first = root.path().join("first");
        let second = root.path().join("second");
        std::fs::create_dir(&first).expect("first exists");
        std::fs::create_dir(&second).expect("second exists");
        std::fs::write(first.join("tmux"), b"not executable").expect("first candidate exists");
        executable(&second.join("tmux"));
        let path = std::env::join_paths([first, second.clone()]).expect("fixture PATH joins");

        assert_eq!(
            launch("tmux", root.path(), Some(&path)).resolved_executable(),
            Some(second.join("tmux"))
        );
    }

    #[test]
    fn resolver_anchors_empty_and_relative_path_entries_to_captured_cwd() {
        let root = tempfile::tempdir().expect("temporary root");
        let relative = root.path().join("relative");
        std::fs::create_dir(&relative).expect("relative bin exists");
        executable(&root.path().join("from-empty"));
        executable(&relative.join("from-relative"));
        let path = OsString::from(":relative");

        assert_eq!(
            launch("from-empty", root.path(), Some(&path)).resolved_executable(),
            Some(root.path().join("from-empty"))
        );
        assert_eq!(
            launch("from-relative", root.path(), Some(&path)).resolved_executable(),
            Some(relative.join("from-relative"))
        );
    }

    #[test]
    fn resolver_preserves_apostrophe_and_newline() {
        let root = tempfile::tempdir().expect("temporary root");
        let name = OsString::from_vec(b"tmux-'line\n-x".to_vec());
        let path = root.path().join(&name);
        executable(&path);

        assert_eq!(
            launch(path.as_os_str(), root.path(), None).resolved_executable(),
            Some(path)
        );
    }

    /// A path is bytes on Linux and valid UTF-8 on macOS.
    ///
    /// APFS and HFS+ reject a name that is not valid UTF-8, so creating the
    /// fixture fails with `EILSEQ` before the resolver is reached. The
    /// invariant still holds there -- a path that cannot exist cannot be
    /// resolved -- so the coverage is skipped rather than weakened, and the
    /// apostrophe and newline above still run everywhere.
    #[cfg(not(target_os = "macos"))]
    #[test]
    fn resolver_preserves_non_utf8_bytes() {
        let root = tempfile::tempdir().expect("temporary root");
        let name = OsString::from_vec(b"tmux-\xff".to_vec());
        let path = root.path().join(&name);
        executable(&path);

        assert_eq!(
            launch(path.as_os_str(), root.path(), None).resolved_executable(),
            Some(path)
        );
    }

    #[test]
    fn resolver_fails_closed_for_missing_context_nul_and_nonexecutables() {
        let root = tempfile::tempdir().expect("temporary root");
        let plain = root.path().join("plain");
        std::fs::write(&plain, b"plain").expect("plain file exists");
        let directory = root.path().join("directory");
        std::fs::create_dir(&directory).expect("directory exists");
        let nul = OsString::from_vec(b"tmux\0bad".to_vec());

        assert_eq!(
            launch("tmux", root.path(), None).resolved_executable(),
            None
        );
        assert_eq!(launch(nul, root.path(), None).resolved_executable(), None);
        assert_eq!(
            launch(&plain, root.path(), None).resolved_executable(),
            None
        );
        assert_eq!(
            launch(&directory, root.path(), None).resolved_executable(),
            None
        );

        let vanished = root.path().join("vanished");
        std::fs::create_dir(&vanished).expect("captured cwd exists");
        let path = PathBuf::from("bin");
        std::fs::remove_dir(&vanished).expect("captured cwd vanishes");
        assert_eq!(
            launch("tmux", &vanished, Some(path.as_os_str())).resolved_executable(),
            None
        );
    }
}
