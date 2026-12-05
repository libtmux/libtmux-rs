use std::fs::File;
use std::io::{self, ErrorKind, Read};
use std::os::fd::OwnedFd;
use std::os::unix::process::CommandExt as _;
#[cfg(test)]
use std::path::Path;
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, ExitStatus, Output, Stdio};
#[cfg(feature = "control-mode")]
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, mpsc};
use std::time::{Duration, Instant};

use libtmux_core::supervision::{
    Budget, CLEANUP_ALLOWANCE, CleanupErrors, Event, MAX_IN_FLIGHT, after_cleanup,
};
use libtmux_core::{CreationKind, CreationNonce, Error};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};
use rustix::process::{Pid, Signal, WaitId, WaitIdOptions, kill_process_group, waitid};

#[cfg(feature = "control-mode")]
use crate::ControlClientLimits;
use crate::internal::upload::{Sink, Source};
use crate::{ActiveRequest, DispatchLimits};

const POLL_INTERVAL: Duration = Duration::from_millis(5);
const MAX_CLEANUP_SUMMARY: usize = 1024;

enum StdioMode {
    Collect,
    OneShotControl,
    DiscardStdout,
    Upload(Sink),
}

#[derive(Clone, Debug)]
pub(super) struct Children {
    ordinary: Arc<Ordinary>,
    limit: usize,
    acquire_timeout: Option<Duration>,
    #[cfg(feature = "control-mode")]
    persistent_available: Arc<AtomicUsize>,
    #[cfg(feature = "control-mode")]
    persistent_limits: ControlClientLimits,
    #[cfg(test)]
    pub(super) reject_pipe_setup: Option<PathBuf>,
    #[cfg(test)]
    cleanup_gate: Option<Arc<tests::CleanupGate>>,
}

impl Default for Children {
    fn default() -> Self {
        Self::with_limit(MAX_IN_FLIGHT)
    }
}

#[cfg(feature = "control-mode")]
pub(super) struct Permit(Arc<AtomicUsize>);

#[derive(Debug, Default)]
struct Ordinary {
    state: Mutex<OrdinaryState>,
    changed: Condvar,
    cancellation: crate::CancellationToken,
}

#[derive(Debug, Default)]
struct OrdinaryState {
    closed: bool,
    active: usize,
    in_flight: usize,
    failure: Option<String>,
}

struct OrdinaryPermit {
    ordinary: Arc<Ordinary>,
    in_flight: bool,
}

impl Ordinary {
    fn lock(&self) -> MutexGuard<'_, OrdinaryState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn failure(&self, error: &impl std::fmt::Display) {
        let mut state = self.lock();
        if state.failure.is_none() {
            let mut summary = error.to_string();
            let mut end = summary.len().min(MAX_CLEANUP_SUMMARY);
            while !summary.is_char_boundary(end) {
                end -= 1;
            }
            summary.truncate(end);
            state.failure = Some(summary);
        }
    }
}

impl Drop for OrdinaryPermit {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.ordinary.failure(&"subprocess supervisor panicked");
        }
        let mut state = self.ordinary.lock();
        state.active -= 1;
        if self.in_flight {
            state.in_flight -= 1;
        }
        self.ordinary.changed.notify_all();
    }
}

enum CreationReceipt {
    #[cfg(test)]
    Control(PathBuf),
    Ordinary {
        socket: PathBuf,
        nonce: CreationNonce,
        kind: CreationKind,
    },
}

fn interrupted(receipt: Option<&CreationReceipt>, stdout: &[u8], cause: Error) -> Error {
    match receipt {
        #[cfg(test)]
        Some(CreationReceipt::Control(socket)) => {
            libtmux_core::Reply::interrupted(Some(socket), stdout, cause)
        }
        Some(CreationReceipt::Ordinary {
            socket,
            nonce,
            kind,
        }) => libtmux_core::Reply::interrupted_ordinary_creation_as(
            *kind, socket, *nonce, stdout, cause,
        ),
        None => cause,
    }
}

#[cfg(feature = "control-mode")]
impl Drop for Permit {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::Release);
    }
}

impl Children {
    fn with_limit(limit: usize) -> Self {
        Self::with_limits(
            DispatchLimits::default()
                .max_in_flight(limit)
                .acquire_timeout(Some(Duration::ZERO)),
        )
    }

    pub(super) fn with_limits(limits: DispatchLimits) -> Self {
        Self {
            ordinary: Arc::default(),
            limit: limits.in_flight(),
            acquire_timeout: limits.admission_timeout(),
            #[cfg(feature = "control-mode")]
            persistent_available: Arc::new(AtomicUsize::new(
                ControlClientLimits::default().clients(),
            )),
            #[cfg(feature = "control-mode")]
            persistent_limits: ControlClientLimits::default(),
            #[cfg(test)]
            reject_pipe_setup: None,
            #[cfg(test)]
            cleanup_gate: None,
        }
    }

    #[cfg(feature = "control-mode")]
    pub(super) fn with_control_client_limits(mut self, limits: ControlClientLimits) -> Self {
        self.persistent_available = Arc::new(AtomicUsize::new(limits.clients()));
        self.persistent_limits = limits;
        self
    }

    pub(super) fn owned_request(&self, mut options: ActiveRequest) -> ActiveRequest {
        options.owner_cancellation = self.ordinary.cancellation.clone();
        options
    }

    pub(super) fn ensure_open(&self) -> Result<(), Error> {
        if self.ordinary.lock().closed {
            Err(Error::Closed)
        } else {
            Ok(())
        }
    }

    pub(super) fn close_ordinary(&self) -> Result<(), Error> {
        self.stop(false)
    }

    pub(super) fn shutdown(&self) -> Result<(), Error> {
        self.stop(true)
    }

    fn stop(&self, cancel: bool) -> Result<(), Error> {
        let deadline = Instant::now() + CLEANUP_ALLOWANCE;
        let mut state = self.ordinary.lock();
        state.closed = true;
        if cancel {
            self.ordinary.cancellation.cancel();
        }
        self.ordinary.changed.notify_all();
        while state.active != 0 {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                let cause = state
                    .failure
                    .clone()
                    .unwrap_or_else(|| "ordinary subprocess cleanup has not completed".into());
                return Err(Error::CleanupPending(Box::new(Error::Shutdown(cause))));
            }
            state = self
                .ordinary
                .changed
                .wait_timeout(state, remaining)
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .0;
        }
        match &state.failure {
            Some(summary) => Err(Error::Shutdown(summary.clone())),
            None => Ok(()),
        }
    }

    fn reserve_ordinary(&self, options: &ActiveRequest) -> Result<OrdinaryPermit, Error> {
        let admission_deadline = self
            .acquire_timeout
            .and_then(|timeout| Instant::now().checked_add(timeout));
        let mut state = self.ordinary.lock();
        loop {
            if state.closed {
                return Err(Error::Closed);
            }
            check_before_spawn(options)?;
            if state.in_flight < self.limit {
                state.active += 1;
                state.in_flight += 1;
                return Ok(OrdinaryPermit {
                    ordinary: Arc::clone(&self.ordinary),
                    in_flight: true,
                });
            }
            if admission_deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                return Err(Error::Busy { limit: self.limit });
            }
            let wait = admission_deadline.map_or(POLL_INTERVAL, |deadline| {
                deadline
                    .saturating_duration_since(Instant::now())
                    .min(POLL_INTERVAL)
            });
            state = self
                .ordinary
                .changed
                .wait_timeout(state, options.remaining(wait))
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .0;
        }
    }

    fn reserve_parked(&self, options: &ActiveRequest) -> Result<OrdinaryPermit, Error> {
        let mut state = self.ordinary.lock();
        if state.closed {
            return Err(Error::Closed);
        }
        check_before_spawn(options)?;
        state.active += 1;
        Ok(OrdinaryPermit {
            ordinary: Arc::clone(&self.ordinary),
            in_flight: false,
        })
    }

    #[cfg(feature = "control-mode")]
    pub(super) fn reserve_persistent(&self, options: &ActiveRequest) -> Result<Permit, Error> {
        let admission_deadline = self
            .persistent_limits
            .admission_timeout()
            .and_then(|timeout| Instant::now().checked_add(timeout));
        loop {
            let state = self.ordinary.lock();
            if state.closed {
                return Err(Error::Closed);
            }
            check_before_spawn(options)?;
            if let Ok(permit) =
                reserve(&self.persistent_available, self.persistent_limits.clients())
            {
                return Ok(permit);
            }
            drop(state);
            if admission_deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                return Err(Error::Busy {
                    limit: self.persistent_limits.clients(),
                });
            }
            let wait = admission_deadline.map_or(POLL_INTERVAL, |deadline| {
                deadline
                    .saturating_duration_since(Instant::now())
                    .min(POLL_INTERVAL)
            });
            std::thread::sleep(options.remaining(wait));
        }
    }

    #[cfg(test)]
    fn dispatch(
        &self,
        command: Command,
        options: ActiveRequest,
        creation_socket: Option<PathBuf>,
    ) -> Result<(Output, bool), Error> {
        self.dispatch_inner(
            command,
            options,
            creation_socket.map(CreationReceipt::Control),
            StdioMode::Collect,
            None,
            None,
        )
    }

    pub(super) fn dispatch_ordinary(
        &self,
        command: Command,
        options: ActiveRequest,
        creation: Option<(PathBuf, CreationNonce, CreationKind)>,
        keep_stdin_open: bool,
    ) -> Result<(Output, bool), Error> {
        self.dispatch_inner(
            command,
            options,
            creation.map(|(socket, nonce, kind)| CreationReceipt::Ordinary {
                socket,
                nonce,
                kind,
            }),
            if keep_stdin_open {
                StdioMode::OneShotControl
            } else {
                StdioMode::Collect
            },
            None,
            None,
        )
    }

    pub(super) fn dispatch_upload(
        &self,
        command: Command,
        options: ActiveRequest,
        source: Source<'_>,
    ) -> Result<(Output, bool), Error> {
        self.dispatch_inner(
            command,
            options,
            None,
            StdioMode::Collect,
            None,
            Some(source),
        )
    }

    pub(super) fn dispatch_parked(
        &self,
        command: Command,
        options: ActiveRequest,
        reservation: Arc<dyn Send + Sync>,
    ) -> Result<(Output, bool), Error> {
        self.dispatch_inner(
            command,
            options,
            None,
            StdioMode::Collect,
            Some(reservation),
            None,
        )
    }

    pub(super) fn dispatch_probe(
        &self,
        command: Command,
        options: ActiveRequest,
    ) -> Result<(Output, bool), Error> {
        self.dispatch_inner(command, options, None, StdioMode::DiscardStdout, None, None)
    }

    fn dispatch_inner(
        &self,
        command: Command,
        options: ActiveRequest,
        creation: Option<CreationReceipt>,
        stdio_mode: StdioMode,
        reservation: Option<Arc<dyn Send + Sync>>,
        source: Option<Source<'_>>,
    ) -> Result<(Output, bool), Error> {
        check_before_spawn(&options)?;
        let permit = if reservation.is_some() {
            self.reserve_parked(&options)?
        } else {
            self.reserve_ordinary(&options)?
        };
        let options = self.owned_request(options);
        let waiter = options.clone();
        let (tx, rx) = mpsc::channel();
        let (stdio_mode, upload) = match source {
            Some(source) => {
                let (sender, input) = mpsc::sync_channel(1);
                (StdioMode::Upload(Sink::new(input)), Some((source, sender)))
            }
            None => (stdio_mode, None),
        };
        #[cfg(test)]
        let reject_pipe_setup = self.reject_pipe_setup.clone();
        #[cfg(test)]
        let cleanup_gate = self.cleanup_gate.clone();
        std::thread::Builder::new()
            .name("libtmux blocking child".into())
            .spawn(move || {
                let _reservation = reservation;
                supervise(
                    command,
                    &options,
                    creation.as_ref(),
                    stdio_mode,
                    permit,
                    &tx,
                    #[cfg(test)]
                    (reject_pipe_setup.as_deref(), cleanup_gate),
                );
            })
            .map_err(Error::Spawn)?;
        if let Some((source, sender)) = upload {
            source.send(&sender, &waiter);
        }
        let mut interrupted_at = None;
        loop {
            match rx.recv_timeout(POLL_INTERVAL) {
                Ok(Event::Done(result)) => return result,
                Ok(Event::Failed(primary)) => {
                    return Err(after_cleanup(
                        primary,
                        rx.recv_timeout(CLEANUP_ALLOWANCE).ok(),
                    ));
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if waiter.is_cancelled() || waiter.is_late() {
                        let since = interrupted_at.get_or_insert_with(Instant::now);
                        if since.elapsed() >= CLEANUP_ALLOWANCE {
                            let cause = if waiter.is_cancelled() {
                                Error::Cancelled
                            } else {
                                Error::Deadline
                            };
                            return Err(Error::CleanupPending(Box::new(cause)));
                        }
                    }
                }
                Ok(Event::Cleaned(_)) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(Error::CleanupPending(Box::new(Error::LostReply(
                        io::Error::other(
                            "subprocess supervisor stopped before reporting completion",
                        ),
                    ))));
                }
            }
        }
    }
}

#[cfg(feature = "control-mode")]
pub(super) fn reserve(available: &Arc<AtomicUsize>, limit: usize) -> Result<Permit, Error> {
    let mut observed = available.load(Ordering::Acquire);
    loop {
        let next = observed.checked_sub(1).ok_or(Error::Busy { limit })?;
        match available.compare_exchange_weak(observed, next, Ordering::Acquire, Ordering::Relaxed)
        {
            Ok(_) => return Ok(Permit(Arc::clone(available))),
            Err(current) => observed = current,
        }
    }
}

pub(super) fn check_before_spawn(options: &ActiveRequest) -> Result<(), Error> {
    if options.is_cancelled() {
        Err(Error::CancelledBeforeSpawn)
    } else if options.is_late() {
        Err(Error::BeforeSpawn)
    } else {
        Ok(())
    }
}

fn supervise(
    mut command: Command,
    options: &ActiveRequest,
    creation: Option<&CreationReceipt>,
    mut stdio_mode: StdioMode,
    permit: OrdinaryPermit,
    tx: &mpsc::Sender<Event<(Output, bool)>>,
    #[cfg(test)] hooks: (Option<&Path>, Option<Arc<tests::CleanupGate>>),
) {
    if let Err(error) = check_before_spawn(options) {
        drop(permit);
        let _ = tx.send(Event::Done(Err(error)));
        return;
    }
    let spawned = command
        .process_group(0)
        .stdin(match stdio_mode {
            StdioMode::OneShotControl | StdioMode::Upload(_) => Stdio::piped(),
            StdioMode::Collect | StdioMode::DiscardStdout => Stdio::null(),
        })
        .stdout(match stdio_mode {
            StdioMode::Collect | StdioMode::OneShotControl | StdioMode::Upload(_) => Stdio::piped(),
            StdioMode::DiscardStdout => Stdio::null(),
        })
        .stderr(Stdio::piped())
        .spawn();
    let mut child = match spawned {
        Ok(child) => child,
        Err(error) => {
            drop(permit);
            let _ = tx.send(Event::Done(Err(Error::Spawn(error))));
            return;
        }
    };
    // Retain stdin through cleanup. Closing an unfinished upload would send EOF.
    let stdin = child.stdin.take();
    let mut child = OwnedChild::new(child);
    child.stdin = stdin;
    child.ordinary = Some(permit);
    #[cfg(test)]
    {
        child.cleanup_gate = hooks.1;
    }
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let drained = drain(
        &mut child,
        options,
        &mut stdout,
        &mut stderr,
        &mut stdio_mode,
        #[cfg(test)]
        hooks.0,
    );
    let upload_incomplete = matches!(stdio_mode, StdioMode::Upload(_)) && child.stdin.is_some();
    match drained {
        Ok(()) => match child.finish() {
            Ok(status) if upload_incomplete && status.success() => {
                drop(child);
                let _ = tx.send(Event::Done(Err(Error::BufferInputWrite {
                    kind: ErrorKind::BrokenPipe,
                })));
            }
            Ok(status) => {
                let output = Output {
                    status,
                    stdout,
                    stderr,
                };
                drop(child);
                let _ = tx.send(Event::Done(Ok((output, options.is_late()))));
            }
            Err(errors) => {
                let cause = Error::LostReply(io::Error::other("subprocess group cleanup failed"));
                let primary = interrupted(creation, &stdout, cause);
                let _ = tx.send(Event::Failed(primary));
                publish_cleanup(child, tx, Err(errors));
            }
        },
        Err(cause) => {
            let primary = interrupted(creation, &stdout, cause);
            let _ = tx.send(Event::Failed(primary));
            let cleanup = child.finish().map(|_| ());
            publish_cleanup(child, tx, cleanup);
        }
    }
}

fn publish_cleanup(
    mut child: OwnedChild,
    tx: &mpsc::Sender<Event<(Output, bool)>>,
    cleanup: Result<(), CleanupErrors>,
) {
    if child.child.is_none() {
        drop(child);
        let _ = tx.send(Event::Cleaned(cleanup));
    } else {
        let _ = tx.send(Event::Cleaned(cleanup));
        // An unreaped child keeps its admission slot even after its caller returns.
        child.reap();
    }
}

pub(super) struct OwnedChild {
    pub(super) child: Option<Child>,
    stdin: Option<ChildStdin>,
    group: Option<Pid>,
    // Field drop follows Drop's final wait, including during unwinding.
    ordinary: Option<OrdinaryPermit>,
    #[cfg(test)]
    cleanup_gate: Option<Arc<tests::CleanupGate>>,
}

impl OwnedChild {
    pub(super) fn new(child: Child) -> Self {
        let group = i32::try_from(child.id()).ok().and_then(Pid::from_raw);
        Self {
            child: Some(child),
            stdin: None,
            group,
            ordinary: None,
            #[cfg(test)]
            cleanup_gate: None,
        }
    }

    pub(super) fn has_exited(&self) -> io::Result<bool> {
        let pid = self
            .group
            .ok_or_else(|| io::Error::other("subprocess identity is unavailable"))?;
        waitid(
            WaitId::Pid(pid),
            WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT,
        )
        .map(|status| status.is_some())
        .map_err(Into::into)
    }

    pub(super) fn finish(&mut self) -> Result<ExitStatus, CleanupErrors> {
        #[cfg(test)]
        let gate = self.cleanup_gate.take();
        #[cfg(test)]
        if let Some(gate) = &gate {
            gate.wait();
        }
        let result = self.finish_inner();
        #[cfg(test)]
        let result = if gate.is_some_and(|gate| gate.fail) && result.is_ok() {
            Err(CleanupErrors {
                kill: Some(io::Error::other(
                    "injected cleanup signal failure".repeat(256),
                )),
                reap: None,
            })
        } else {
            result
        };
        if let (Some(permit), Err(errors)) = (&self.ordinary, &result) {
            permit.ordinary.failure(errors);
        }
        result
    }

    fn finish_inner(&mut self) -> Result<ExitStatus, CleanupErrors> {
        let Some(child) = self.child.as_mut() else {
            return Err(CleanupErrors {
                kill: None,
                reap: Some(io::Error::other("subprocess was already reaped")),
            });
        };
        let Some(group) = self.group.take() else {
            return Err(CleanupErrors {
                kill: Some(io::Error::other("subprocess group identity is unavailable")),
                reap: None,
            });
        };
        let ownership = waitid(
            WaitId::Pid(group),
            WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT,
        );
        if let Err(error) = ownership {
            if error == rustix::io::Errno::CHILD {
                self.child = None;
            }
            return Err(CleanupErrors {
                kill: None,
                reap: Some(error.into()),
            });
        }
        // The unreaped group leader prevents its numeric identity from being reused.
        let signalled = match kill_process_group(group, Signal::KILL) {
            Ok(()) | Err(rustix::io::Errno::SRCH) => Ok(()),
            Err(error) => Err(io::Error::from(error)),
        };
        // A child can leave its original group, so signal its still-owned PID too.
        let direct = child.kill();
        let kill_error = match (signalled, direct) {
            (Ok(()), Ok(())) => None,
            (Err(group), Ok(())) => Some(group),
            (Ok(()), Err(direct)) => Some(direct),
            (Err(group), Err(direct)) => {
                return Err(CleanupErrors {
                    kill: Some(io::Error::other(format!(
                        "process group signal: {group}; direct child signal: {direct}"
                    ))),
                    reap: Some(io::Error::other("child is still owned; reaping continues")),
                });
            }
        };
        let waited = child.wait();
        if waited.is_ok() {
            self.child = None;
        }
        match (kill_error, waited) {
            (None, Ok(status)) => Ok(status),
            (kill, reap) => Err(CleanupErrors {
                kill,
                reap: reap.err(),
            }),
        }
    }

    pub(super) fn reap(&mut self) {
        while let Some(child) = self.child.as_mut() {
            match child.wait() {
                Ok(_) => break,
                Err(error)
                    if error.raw_os_error() == Some(rustix::io::Errno::CHILD.raw_os_error()) =>
                {
                    break;
                }
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                Err(error) => {
                    if let Some(permit) = &self.ordinary {
                        permit.ordinary.failure(&CleanupErrors {
                            kill: None,
                            reap: Some(error),
                        });
                    }
                    std::thread::sleep(POLL_INTERVAL);
                }
            }
        }
        self.child = None;
    }
}

#[cfg(feature = "control-mode")]
pub(super) fn nonblocking_file(fd: impl Into<OwnedFd>) -> io::Result<File> {
    let file = File::from(fd.into());
    fcntl_getfl(&file).and_then(|flags| fcntl_setfl(&file, flags | OFlags::NONBLOCK))?;
    Ok(file)
}

impl Drop for OwnedChild {
    fn drop(&mut self) {
        if self.child.is_some() {
            let _ = self.finish();
            self.reap();
        }
        drop(self.stdin.take());
    }
}

struct Pipe {
    reader: Option<File>,
    stream: &'static str,
}

impl Pipe {
    fn new(fd: impl Into<OwnedFd>, stream: &'static str) -> Result<Self, Error> {
        let file = File::from(fd.into());
        fcntl_getfl(&file)
            .and_then(|flags| fcntl_setfl(&file, flags | OFlags::NONBLOCK))
            .map_err(|error| Error::LostReply(error.into()))?;
        Ok(Self {
            reader: Some(file),
            stream,
        })
    }

    fn read_ready(&mut self, budget: Budget, bytes: &mut Vec<u8>) -> Result<(), Error> {
        let Some(reader) = self.reader.as_mut() else {
            return Ok(());
        };
        let mut scratch = [0; 8192];
        match reader.read(&mut scratch) {
            Ok(0) => self.reader = None,
            Ok(count) => {
                let available = budget.bytes_per_stream.saturating_sub(bytes.len());
                budget.append(self.stream, bytes, &scratch[..count.min(available)])?;
                if count > available {
                    return Err(Error::OutputLimit {
                        stream: self.stream,
                        limit: budget.bytes_per_stream,
                    });
                }
            }
            Err(error)
                if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {}
            Err(error) => return Err(Error::LostReply(error)),
        }
        Ok(())
    }
}

fn drain(
    child: &mut OwnedChild,
    options: &ActiveRequest,
    stdout: &mut Vec<u8>,
    stderr: &mut Vec<u8>,
    stdio_mode: &mut StdioMode,
    #[cfg(test)] reject_pipe_setup: Option<&Path>,
) -> Result<(), Error> {
    #[cfg(test)]
    if let Some(pid_file) = reject_pipe_setup {
        while !pid_file.exists() && !options.is_late() {
            std::thread::sleep(POLL_INTERVAL);
        }
        return Err(Error::LostReply(io::Error::other(
            "injected pipe setup failure",
        )));
    }
    let process = child
        .child
        .as_mut()
        .ok_or_else(|| Error::LostReply(io::Error::other("subprocess is unavailable")))?;
    let missing_pipe =
        || Error::LostReply(io::Error::other("subprocess output pipe is unavailable"));
    let mut out = match stdio_mode {
        StdioMode::Collect | StdioMode::OneShotControl | StdioMode::Upload(_) => {
            Pipe::new(process.stdout.take().ok_or_else(missing_pipe)?, "stdout")?
        }
        StdioMode::DiscardStdout => Pipe {
            reader: None,
            stream: "stdout",
        },
    };
    let mut err = Pipe::new(process.stderr.take().ok_or_else(missing_pipe)?, "stderr")?;
    if matches!(stdio_mode, StdioMode::Upload(_)) {
        Sink::setup(child.stdin.as_ref())?;
    }
    loop {
        if options.is_cancelled() {
            return Err(Error::Cancelled);
        }
        if options.is_late() {
            return Err(Error::Deadline);
        }
        out.read_ready(options.stream_budget("stdout"), stdout)?;
        err.read_ready(options.stream_budget("stderr"), stderr)?;
        if out.reader.is_none()
            && err.reader.is_none()
            && child.has_exited().map_err(Error::LostReply)?
        {
            return Ok(());
        }
        if let StdioMode::Upload(sink) = &mut *stdio_mode {
            sink.progress(&mut child.stdin)?;
        }
        let mut fds: Vec<_> = [out.reader.as_ref(), err.reader.as_ref()]
            .into_iter()
            .flatten()
            .map(|reader| PollFd::new(reader, PollFlags::IN))
            .collect();
        if matches!(stdio_mode, StdioMode::Upload(sink) if sink.has_pending_bytes()) {
            if let Some(stdin) = child.stdin.as_ref() {
                fds.push(PollFd::new(stdin, PollFlags::OUT));
            }
        }
        let remaining = options.remaining(POLL_INTERVAL);
        let timeout = Timespec::try_from(remaining)
            .map_err(|error| Error::LostReply(io::Error::other(error)))?;
        match poll(&mut fds, Some(&timeout)) {
            Ok(_) | Err(rustix::io::Errno::INTR) => {}
            Err(error) => return Err(Error::LostReply(error.into())),
        }
    }
}

#[cfg(all(test, feature = "control-mode", feature = "test-support"))]
mod persistent_tests;
#[cfg(test)]
mod tests;
