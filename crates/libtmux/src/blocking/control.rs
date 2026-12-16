//! A native persistent control client with bounded replies and notices.
//!
//! The `control-mode` feature is off by default. Attachment requires tmux
//! 3.7 or newer, a pinned socket and executable, and a fresh identity and
//! framing challenge completed on the attached connection.

use std::os::unix::process::CommandExt as _;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, mpsc};
use std::time::{Duration, Instant};

use libtmux_core::control::{
    Completion, ControlIdentity, ControlProbe, RequestKind, Tracker, fence_command,
};
use libtmux_core::{Command, CreationNonce, SessionId};

use crate::blocking::{ActiveRequest, RequestOptions, Server, fresh_nonce, supervisor};

pub(in crate::blocking) mod clients;
mod error;
mod operations;
mod output;
mod owner;
mod pin;
mod routing;

pub use output::{PaneOutput, PaneRead};

pub use error::ControlError;
pub use libtmux_core::control::{
    BlockResult, ControlBlock, ControlCommandRefusal, ControlFault, ControlLimits, ControlNotice,
    ControlReply, Event, PaneOutputEnd, Subscription,
};

const INTERVAL: Duration = Duration::from_millis(5);
const QUEUED: u8 = 0;
const WRITING: u8 = 1;
const CANCELLED_BEFORE: u8 = 2;
const DRAINING: u8 = 3;
const FINISHED: u8 = 4;

/// A verified persistent client and its sole bounded notice receiver.
///
/// Requests are serialized through private drain fences. A cancelled caller
/// keeps its place until the fence is read or the connection is closed.
///
/// # Examples
///
/// ```no_run
/// use libtmux::blocking::{Server, control::ControlMode};
/// # fn example() -> Result<(), Box<dyn std::error::Error>> {
/// let server = Server::at("/tmp/libtmux-rs-dev/example/socket")?;
/// let session = "$0".parse()?;
/// let control = ControlMode::attach(&server, &session)?;
/// control.shutdown()?;
/// # Ok(())
/// # }
/// ```
#[derive(Debug)]
pub struct ControlMode {
    sender: ControlSender,
    events: ControlEvents,
}

impl ControlMode {
    /// Attach to one exact session after qualifying its pinned connection.
    ///
    /// # Errors
    ///
    /// Refuses unsupported versions, failed probes, changed endpoints,
    /// incompatible protocol behaviour and incomplete attachment or cleanup.
    /// Control mode starts a pinned copy of a script. A wrapper that uses a
    /// sibling helper needs its absolute path.
    pub fn attach(server: &Server, session: &SessionId) -> Result<Self, crate::blocking::Error> {
        Self::attach_with_limits(server, session, crate::blocking::ControlLimits::default())
    }

    /// Attach with explicit memory, admission and cancellation-drain limits.
    ///
    /// # Errors
    ///
    /// Returns the same qualification and cleanup failures as [`Self::attach`].
    pub fn attach_with_limits(
        server: &Server,
        session: &SessionId,
        limits: crate::blocking::ControlLimits,
    ) -> Result<Self, crate::blocking::Error> {
        let options = server.core.request(server.core.operation_deadline())?;
        Self::attach_active(server, session, limits.into(), &options).map_err(Into::into)
    }

    /// Attach with protocol defaults and retain detailed native failures.
    ///
    /// The raw protocol defaults allow a one MiB line and four MiB reply drain.
    /// [`crate::blocking::ControlLimits`] configures the typed client separately.
    ///
    /// # Errors
    ///
    /// Returns the same qualification and cleanup failures as [`Self::attach`].
    pub fn attach_raw(server: &Server, session: &SessionId) -> Result<Self, ControlError> {
        Self::attach_raw_with_limits(server, session, ControlLimits::default())
    }

    /// Attach with exact protocol budgets and detailed native failures.
    ///
    /// # Errors
    ///
    /// Returns qualification, admission, framing and cleanup failures.
    pub fn attach_raw_with_limits(
        server: &Server,
        session: &SessionId,
        limits: ControlLimits,
    ) -> Result<Self, ControlError> {
        let options = server.core.request(server.core.operation_deadline())?;
        Self::attach_active(server, session, limits, &options)
    }

    /// Attach with per-request options for qualification and startup.
    ///
    /// # Errors
    ///
    /// Qualification failures precede caller command submission. A spawned
    /// control child remains owned until process-group cleanup and reaping.
    pub fn attach_with_options(
        server: &Server,
        session: &SessionId,
        limits: impl Into<ControlLimits>,
        options: RequestOptions,
    ) -> Result<Self, ControlError> {
        let options = server.request_options(options)?;
        Self::attach_active(server, session, limits.into(), &options)
    }

    fn attach_active(
        server: &Server,
        session: &SessionId,
        limits: ControlLimits,
        options: &ActiveRequest,
    ) -> Result<Self, ControlError> {
        supervisor::check_before_spawn(options)?;
        libtmux_core::control::validate_limits(limits)
            .map_err(|fault| ControlError::protocol(fault, false))?;
        server.core.children.ensure_open()?;
        let ordinary = Server::from_core(Arc::new(server.core.ordinary_view()));
        let server = &ordinary;
        let permit = server.core.children.reserve_persistent(options)?;
        let initial = probe(server, session.clone(), options, None)?;
        let generation = initial.generation();
        let source = server
            .core
            .bind_generation(generation)
            .map_err(|expected| ControlError::generation_changed(expected, generation))?;
        let endpoint = pin::PinnedEndpoint::new(server.socket_path(), &server.core.config.launch)
            .map_err(|error| ControlError::native(error, false))?;
        let pinned = Server::from_core(Arc::new(server.core.pinned(
            endpoint.socket(),
            endpoint.executable().as_os_str(),
            endpoint.arg0(),
        )));
        qualify_client(&pinned, options, endpoint.wrapper())?;
        let identity = probe(&pinned, session.clone(), options, endpoint.wrapper())?;
        if identity != initial {
            return Err(ControlError::protocol(
                ControlFault::InvalidChallenge,
                false,
            ));
        }
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                tracker: Tracker::new(session.clone(), limits),
                ready: false,
                terminal: None,
                cleanup: None,
            }),
            changed: Condvar::new(),
            stop: AtomicBool::new(false),
            watching: AtomicBool::new(true),
            handles: AtomicUsize::new(2),
            next_token: AtomicU64::new(1),
            available: Arc::new(AtomicUsize::new(limits.max_pending_requests)),
            #[cfg(test)]
            request_completion_gate: Mutex::new(None),
            limits,
            identity,
            native_server: Server::from_core(Arc::new(source)),
            ended: AtomicBool::new(false),
        });
        server.core.control_clients.register(&shared)?;
        // Admission owns every queued, active and draining request, so the
        // queue grows with admitted work instead of allocating the whole limit.
        let (tx, rx) = mpsc::channel();
        let mut command = pinned.core.command([
            "-N",
            "-C",
            "attach-session",
            "-E",
            "-t",
            &format!("{session}:"),
        ]);
        command
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .process_group(0);
        let owned = Arc::clone(&shared);
        let opening = options.clone();
        std::thread::Builder::new()
            .name("libtmux blocking control".into())
            .spawn(move || {
                let completed = clients::Completion(Arc::clone(&owned));
                owner::run(command, endpoint, permit, &owned, &rx, &opening);
                drop(completed);
            })
            .map_err(|error| ControlError::native(error, false))?;
        let mode = Self {
            sender: ControlSender {
                shared: Arc::clone(&shared),
                tx,
                timeout: server.default_timeout(),
            },
            events: ControlEvents {
                shared,
                finished: false,
            },
        };
        mode.sender
            .shared
            .await_opening(options)
            .map_err(ControlError::before_submission)?;
        Ok(mode)
    }

    /// Separate command submission from the sole notice receiver.
    #[must_use]
    pub fn split(self) -> (ControlSender, ControlEvents) {
        (self.sender, self.events)
    }

    /// Send one logical command and collect its complete input reply blocks.
    ///
    /// # Errors
    ///
    /// Returns encoding, admission, cancellation, framing or transport errors.
    pub fn send(&self, command: Command) -> Result<BlockResult, crate::blocking::Error> {
        self.sender.send(command)
    }

    /// Send one command and retain the complete protocol reply.
    ///
    /// # Errors
    ///
    /// Returns detailed native admission, cancellation, framing and transport errors.
    pub fn send_raw(&self, command: Command) -> Result<ControlReply, ControlError> {
        self.sender.send_raw(command)
    }

    /// Set the reply timeout for subsequent commands on this connection handle.
    #[must_use]
    pub fn reply_timeout(mut self, timeout: Duration) -> Self {
        self.sender.timeout = timeout;
        self
    }

    /// Receive the next notice, gap or terminal connection failure.
    ///
    /// # Errors
    ///
    /// A failed connection returns its retained cause after queued notices.
    pub fn next_event(&mut self) -> Option<Result<Event, crate::blocking::Error>> {
        self.events.next_event()
    }

    /// Stop the owned client and wait a bounded time for cleanup evidence.
    ///
    /// # Errors
    ///
    /// Reports signal, reap or bounded cleanup-reporting failures.
    pub fn shutdown(self) -> Result<(), crate::blocking::Error> {
        drop(self.sender);
        self.events.shutdown()
    }
}

/// A clonable command handle sharing bounded admission and one wire owner.
///
/// # Examples
///
/// ```no_run
/// use libtmux_core::Command;
/// use libtmux::blocking::control::ControlSender;
/// # fn example(sender: &ControlSender) -> Result<(), Box<dyn std::error::Error>> {
/// let reply = sender.send(Command::new("list-sessions").arg("-F").arg("#{session_id}"))?;
/// # let _ = reply;
/// # Ok(())
/// # }
/// ```
pub struct ControlSender {
    shared: Arc<Shared>,
    tx: mpsc::Sender<Request>,
    timeout: Duration,
}

impl ControlSender {
    /// Dispatch under the default absolute request budget.
    ///
    /// The configured control reply budget bounds the complete response drain.
    ///
    /// # Errors
    ///
    /// Returns the same classified failures as [`Self::send_with`].
    pub fn send(&self, command: Command) -> Result<BlockResult, crate::blocking::Error> {
        let sensitive = command.summary().sensitive_argument_count() > 0;
        self.send_raw(command)
            .map(|reply| BlockResult::from(reply).with_sensitive_input(sensitive))
            .map_err(Into::into)
    }

    /// Send one command and retain exact input blocks and native failure evidence.
    ///
    /// # Errors
    ///
    /// Returns detailed native admission, cancellation, framing and transport errors.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "public dispatch consumes one logical command"
    )]
    pub fn send_raw(&self, command: Command) -> Result<ControlReply, ControlError> {
        self.send_kind(&command, RequestKind::Ordinary)
    }

    /// Dispatch without allowing a cancelled reply to answer another caller.
    ///
    /// Raw commands return their output once the whole reply is drained. If an
    /// after-hook stalls, an interrupted caller can lose output from a command
    /// that already ran. Use [`Server::new_session_with`](crate::blocking::Server::new_session_with)
    /// to retain a verified creation receipt across an interruption.
    ///
    /// # Errors
    ///
    /// Refusal before the owner commits to writing is `NotSubmitted`.
    /// Cancellation or a lost drain after that point is `Unknown`; the
    /// connection drains the tombstone under its original limits or closes.
    /// Scripts, unqualified waits and arbitrary output are refused with
    /// [`ControlError::policy_refusal`] before admission.
    pub fn send_with(
        &self,
        command: Command,
        options: RequestOptions,
    ) -> Result<BlockResult, ControlError> {
        let sensitive = command.summary().sensitive_argument_count() > 0;
        self.send_raw_with(command, options)
            .map(|reply| BlockResult::from(reply).with_sensitive_input(sensitive))
    }

    /// Send with per-request options and retain the complete protocol reply.
    ///
    /// The request inherits the connection's reply timeout and byte ceiling.
    /// The stdout override can tighten the complete response drain, including
    /// hooks. Connection stderr keeps the budget selected at attachment.
    ///
    /// # Errors
    ///
    /// Returns detailed native admission, cancellation, framing and transport errors.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "dispatch consumes one logical command and its request policy"
    )]
    pub fn send_raw_with(
        &self,
        command: Command,
        options: RequestOptions,
    ) -> Result<ControlReply, ControlError> {
        self.send_kind_with(&command, RequestKind::Ordinary, options)
    }

    fn send_kind(
        &self,
        command: &Command,
        kind: RequestKind,
    ) -> Result<ControlReply, ControlError> {
        self.send_kind_with(command, kind, RequestOptions::default())
    }

    fn send_kind_with(
        &self,
        command: &Command,
        kind: RequestKind,
        options: RequestOptions,
    ) -> Result<ControlReply, ControlError> {
        let output_limits = self
            .native_server()
            .core
            .configuration()
            .output_limits()
            .max_stdout_bytes(self.shared.limits.max_reply_bytes);
        let options = options.start(Instant::now().checked_add(self.timeout), output_limits)?;
        let nonce = fresh_nonce(&options)?;
        let bytes = wire(command, nonce, self.shared.limits.max_line_bytes)?;
        libtmux_core::driver::feature_policy::require_command(command, self.version())?;
        let words: Vec<_> = command.logical_words().collect();
        libtmux_core::control::require_shared_control(&words)?;
        self.submit(bytes, nonce, kind, &options)
    }

    pub(in crate::blocking) fn send_chain(
        &self,
        chain: &libtmux_core::CommandChain,
        options: &ActiveRequest,
    ) -> Result<ControlReply, ControlError> {
        supervisor::check_before_spawn(options)?;
        let nonce = fresh_nonce(options)?;
        for command in chain.commands() {
            let words: Vec<_> = command.logical_words().collect();
            libtmux_core::control::require_shared_control(&words)?;
            let _ = wire(command, nonce, self.shared.limits.max_line_bytes)?;
        }
        let mut bytes = chain
            .control_mode_line_bounded(self.line_limit())
            .ok_or_else(|| {
                ControlError::protocol(
                    ControlFault::CommandLimit {
                        limit: self.shared.limits.max_line_bytes,
                    },
                    false,
                )
            })?
            .into_bytes();
        bytes.push(b'\n');
        let fence = fence_command(nonce)
            .control_mode_line_bounded(self.line_limit())
            .ok_or_else(|| {
                ControlError::protocol(
                    ControlFault::CommandLimit {
                        limit: self.shared.limits.max_line_bytes,
                    },
                    false,
                )
            })?;
        bytes.extend_from_slice(fence.as_bytes());
        bytes.push(b'\n');
        let mut options = options.clone();
        options.budget.bytes_per_stream = options
            .output_limits
            .control_reply_wire_bytes(self.shared.limits.max_reply_blocks);
        self.submit(bytes, nonce, RequestKind::Ordinary, &options)
    }

    fn submit(
        &self,
        bytes: Vec<u8>,
        nonce: CreationNonce,
        kind: RequestKind,
        options: &ActiveRequest,
    ) -> Result<ControlReply, ControlError> {
        if self.shared.stop.load(Ordering::Acquire) {
            return Err(ControlError::protocol(ControlFault::Closed, false));
        }
        let slot = self.shared.reserve_request(options)?;
        let phase = Arc::new(AtomicU8::new(QUEUED));
        let (tx, rx) = mpsc::sync_channel(1);
        let request = Request {
            token: self.shared.next_token.fetch_add(1, Ordering::Relaxed),
            nonce,
            kind,
            bytes,
            phase: Arc::clone(&phase),
            options: options.clone(),
            tx,
            #[cfg(test)]
            completion_gate: self
                .shared
                .request_completion_gate
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take(),
            slot,
        };
        self.tx
            .send(request)
            .map_err(|_| ControlError::protocol(ControlFault::Closed, false))?;
        loop {
            match rx.recv_timeout(INTERVAL) {
                Ok(result) => return result,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    let error = self.shared.lock().terminal.clone().unwrap_or_else(|| {
                        ControlError::protocol(ControlFault::Disconnected, true)
                    });
                    return Err(
                        if matches!(phase.load(Ordering::Acquire), QUEUED | CANCELLED_BEFORE) {
                            error.before_submission()
                        } else {
                            error
                        },
                    );
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            if options.is_cancelled() || options.is_late() {
                let submitted = cancel(&phase);
                let fault = if options.is_cancelled() {
                    ControlFault::Cancelled
                } else {
                    ControlFault::Deadline
                };
                return Err(ControlError::protocol(fault, submitted));
            }
        }
    }

    /// Stop the shared client and wait for bounded cleanup reporting.
    ///
    /// # Errors
    ///
    /// Retains process-group signal, reap and pending-cleanup evidence.
    pub fn shutdown(&self) -> Result<(), ControlError> {
        self.shared.shutdown()
    }

    /// Pause output for an exact pane on this pinned connection.
    ///
    /// # Errors
    ///
    /// Returns the same admission, cancellation and transport errors as [`Self::send`].
    pub fn pause_pane(&self, pane: libtmux_core::PaneId) -> Result<ControlReply, ControlError> {
        self.send_kind(
            &Command::new("refresh-client")
                .arg("-A")
                .arg(format!("{pane}:pause")),
            RequestKind::Pause(pane),
        )
    }

    /// Continue output and publish the acknowledged pane boundary.
    ///
    /// # Errors
    ///
    /// Returns the same failures as [`Self::pause_pane`].
    pub fn continue_pane(&self, pane: libtmux_core::PaneId) -> Result<ControlReply, ControlError> {
        self.send_kind(
            &Command::new("refresh-client")
                .arg("-A")
                .arg(format!("{pane}:continue")),
            RequestKind::Continue(pane),
        )
    }
}

impl Clone for ControlSender {
    fn clone(&self) -> Self {
        self.shared.handles.fetch_add(1, Ordering::Relaxed);
        Self {
            shared: Arc::clone(&self.shared),
            tx: self.tx.clone(),
            timeout: self.timeout,
        }
    }
}

impl Drop for ControlSender {
    fn drop(&mut self) {
        if self.shared.handles.fetch_sub(1, Ordering::AcqRel) == 1 {
            self.shared.stop.store(true, Ordering::Release);
        }
    }
}

/// The sole consumer of bounded notifications and explicit loss boundaries.
///
/// Slow or dropped subscribers never stop reply collection.
/// Iteration waits for each notice and returns a terminal error once, after
/// queued notices. Further iteration is exhausted. Shutdown reports a connection or
/// cleanup error when iteration has yet to deliver it.
///
/// # Examples
///
/// ```no_run
/// use libtmux::blocking::control::ControlEvents;
/// # fn example(events: &mut ControlEvents) -> Result<(), Box<dyn std::error::Error>> {
/// for notice in events.by_ref() {
///     println!("{:?}", notice?);
/// }
/// # Ok(())
/// # }
/// ```
pub struct ControlEvents {
    shared: Arc<Shared>,
    finished: bool,
}

impl std::fmt::Debug for ControlSender {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ControlSender")
            .field("closed", &self.shared.stop.load(Ordering::Acquire))
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for ControlEvents {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ControlEvents")
            .field("closed", &self.shared.stop.load(Ordering::Acquire))
            .finish_non_exhaustive()
    }
}

impl ControlEvents {
    pub(in crate::blocking) fn shutdown_after_error(
        self,
        primary: crate::blocking::ObjectError,
    ) -> crate::blocking::ObjectError {
        if self.finished {
            return primary;
        }
        match self.shared.shutdown() {
            Err(error) => error.after(primary),
            Ok(()) => primary,
        }
    }

    /// Return one structured notice, terminal error, or exhaustion.
    ///
    /// # Errors
    ///
    /// Returns the retained terminal failure once after queued notices.
    pub fn next_notice(&mut self) -> Option<Result<ControlNotice, crate::blocking::Error>> {
        loop {
            if let Some(result) = self.try_notice() {
                return result.map_err(Into::into).transpose();
            }
            self.wait_for_notice(INTERVAL);
        }
    }

    fn wait_for_notice(&self, duration: Duration) {
        let _guard = self
            .shared
            .changed
            .wait_timeout_while(self.shared.lock(), duration, |state| {
                state.ready_notices() == 0
            })
            .unwrap_or_else(std::sync::PoisonError::into_inner);
    }

    fn try_notice(&mut self) -> Option<Result<Option<ControlNotice>, ControlError>> {
        if self.finished {
            return Some(Ok(None));
        }
        let mut state = self.shared.lock();
        if let Some(notice) = state.tracker.next_notice() {
            return Some(Ok(Some(notice)));
        }
        if let Some(result) = &state.cleanup {
            self.finished = true;
            return Some(result.clone().map(|()| None));
        }
        None
    }
    /// Wait for a tmux event. A discarded notice yields a recoverable gap.
    ///
    /// # Errors
    ///
    /// A connection failure follows queued events once. Further calls return
    /// `None`.
    pub fn next_event(&mut self) -> Option<Result<Event, crate::blocking::Error>> {
        self.next_notice()
            .map(|notice| notice.and_then(ControlNotice::into_event))
    }

    /// Stop the connection and confirm cleanup.
    ///
    /// # Errors
    ///
    /// Returns a connection or cleanup error that iteration has yet to deliver.
    pub fn shutdown(self) -> Result<(), crate::blocking::Error> {
        if self.finished {
            Ok(())
        } else {
            self.shared.shutdown().map_err(Into::into)
        }
    }
}

impl Iterator for ControlEvents {
    type Item = Result<Event, crate::blocking::Error>;

    fn next(&mut self) -> Option<Self::Item> {
        self.next_event()
    }
}

impl std::iter::FusedIterator for ControlEvents {}

impl Drop for ControlEvents {
    fn drop(&mut self) {
        self.shared.watching.store(false, Ordering::Release);
        self.shared.lock().tracker.discard_notices();
        if self.shared.handles.fetch_sub(1, Ordering::AcqRel) == 1 {
            self.shared.stop.store(true, Ordering::Release);
        }
    }
}

struct Shared {
    state: Mutex<State>,
    changed: Condvar,
    stop: AtomicBool,
    watching: AtomicBool,
    handles: AtomicUsize,
    next_token: AtomicU64,
    available: Arc<AtomicUsize>,
    #[cfg(test)]
    request_completion_gate: Mutex<Option<RequestCompletionGate>>,
    limits: ControlLimits,
    identity: ControlIdentity,
    native_server: Server,
    ended: AtomicBool,
}

struct State {
    tracker: Tracker,
    ready: bool,
    terminal: Option<ControlError>,
    cleanup: Option<Result<(), ControlError>>,
}

impl State {
    fn ready_notices(&self) -> usize {
        self.tracker.pending_notices() + usize::from(self.cleanup.is_some())
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
    fn wait(&self, duration: Duration) {
        let _guard = self
            .changed
            .wait_timeout(self.lock(), duration)
            .unwrap_or_else(std::sync::PoisonError::into_inner);
    }
    fn reserve_request(&self, options: &ActiveRequest) -> Result<supervisor::Permit, ControlError> {
        loop {
            supervisor::check_before_spawn(options)?;
            let state = self.lock();
            if let Some(error) = &state.terminal {
                return Err(error.clone().before_submission());
            }
            if self.stop.load(Ordering::Acquire) {
                return Err(ControlError::protocol(ControlFault::Closed, false));
            }
            if let Ok(permit) =
                supervisor::reserve(&self.available, self.limits.max_pending_requests)
            {
                return Ok(permit);
            }
            let _guard = self
                .changed
                .wait_timeout(state, options.remaining(INTERVAL))
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
    }

    fn await_opening(&self, options: &ActiveRequest) -> Result<(), ControlError> {
        loop {
            let state = self.lock();
            if state.ready {
                return Ok(());
            }
            if let Some(error) = &state.terminal {
                let error = error.clone();
                drop(state);
                let reported = self.shutdown().err().unwrap_or(error);
                return Err(reported);
            }
            drop(state);
            if options.is_cancelled() || options.is_late() {
                let fault = if options.is_cancelled() {
                    ControlFault::Cancelled
                } else {
                    ControlFault::Deadline
                };
                self.stop.store(true, Ordering::Release);
                return Err(self
                    .shutdown()
                    .err()
                    .unwrap_or_else(|| ControlError::protocol(fault, false)));
            }
            self.wait(INTERVAL);
        }
    }

    fn shutdown(&self) -> Result<(), ControlError> {
        self.stop.store(true, Ordering::Release);
        let deadline = Instant::now() + libtmux_core::supervision::CLEANUP_ALLOWANCE;
        loop {
            let state = self.lock();
            if let Some(result) = &state.cleanup {
                return result.clone();
            }
            let primary = state.terminal.clone();
            drop(state);
            if Instant::now() >= deadline {
                return Err(primary
                    .unwrap_or_else(|| ControlError::protocol(ControlFault::Closed, false))
                    .pending());
            }
            self.wait(INTERVAL);
        }
    }
}

struct Request {
    token: u64,
    nonce: CreationNonce,
    kind: RequestKind,
    bytes: Vec<u8>,
    phase: Arc<AtomicU8>,
    options: ActiveRequest,
    tx: mpsc::SyncSender<Result<ControlReply, ControlError>>,
    #[cfg(test)]
    completion_gate: Option<RequestCompletionGate>,
    slot: supervisor::Permit,
}

#[cfg(test)]
struct RequestCompletionGate {
    reached: mpsc::SyncSender<()>,
    release: mpsc::Receiver<()>,
}

#[cfg(test)]
impl RequestCompletionGate {
    fn after_publication(&self) {
        let _ = self.reached.try_send(());
        let _ = self.release.recv_timeout(Duration::from_secs(2));
    }
}

fn cancel(phase: &AtomicU8) -> bool {
    match phase.compare_exchange(
        QUEUED,
        CANCELLED_BEFORE,
        Ordering::AcqRel,
        Ordering::Acquire,
    ) {
        Ok(_) | Err(CANCELLED_BEFORE) => false,
        Err(_) => {
            let _ = phase.compare_exchange(WRITING, DRAINING, Ordering::AcqRel, Ordering::Acquire);
            true
        }
    }
}

fn wire(command: &Command, nonce: CreationNonce, limit: usize) -> Result<Vec<u8>, ControlError> {
    let mut minimum = 0usize;
    for word in command.logical_words() {
        let bytes = word.as_encoded_bytes();
        if word.to_str().is_none() || bytes.iter().any(|byte| matches!(byte, 0 | b'\r' | b'\n')) {
            return Err(ControlError::protocol(ControlFault::InvalidCommand, false));
        }
        minimum = minimum.saturating_add(bytes.len().saturating_add(1));
        if minimum > limit {
            return Err(ControlError::protocol(
                ControlFault::CommandLimit { limit },
                false,
            ));
        }
    }
    let mut line = command
        .control_mode_line_bounded(limit.saturating_sub(1))
        .ok_or_else(|| ControlError::protocol(ControlFault::CommandLimit { limit }, false))?;
    let fence = fence_command(nonce)
        .control_mode_line_bounded(limit.saturating_sub(1))
        .ok_or_else(|| ControlError::protocol(ControlFault::CommandLimit { limit }, false))?;
    line.push('\n');
    line.push_str(&fence);
    line.push('\n');
    Ok(line.into_bytes())
}

fn run_probe(
    options: &ActiveRequest,
    mut dispatch: impl FnMut() -> Result<(std::process::Output, bool), libtmux_core::Error>,
) -> Result<(std::process::Output, bool), libtmux_core::Error> {
    loop {
        match dispatch() {
            // A fork can hold the executable open for writing until exec.
            // ETXTBSY confirms the probe never ran.
            Err(libtmux_core::Error::Spawn(source))
                if source.kind() == std::io::ErrorKind::ExecutableFileBusy =>
            {
                supervisor::check_before_spawn(options)?;
                std::thread::sleep(
                    options
                        .budget
                        .deadline
                        .saturating_duration_since(Instant::now())
                        .min(INTERVAL),
                );
            }
            result => return result.map_err(crate::blocking::before_submission),
        }
    }
}

fn qualify_client(
    server: &Server,
    options: &ActiveRequest,
    wrapper: Option<&std::path::Path>,
) -> Result<(), ControlError> {
    let (output, late) = run_probe(options, || {
        server.core.output(["-V"], options.clone(), None)
    })?;
    if late || !output.status.success() {
        let context = wrapper.filter(|_| !late && output.status.code().is_some());
        return Err(
            ControlError::protocol(ControlFault::AttachRejected, false).with_wrapper(context)
        );
    }
    let client = libtmux_core::TmuxVersion::parse_executable_output(
        server.tmux_executable(),
        &output.stdout,
    )
    .map_err(libtmux_core::Error::from)?;
    client
        .ensure_supported()
        .map_err(libtmux_core::Error::from)?;
    Ok(())
}

fn probe(
    server: &Server,
    session: SessionId,
    options: &ActiveRequest,
    wrapper: Option<&std::path::Path>,
) -> Result<ControlIdentity, ControlError> {
    let probe = ControlProbe::new(session, fresh_nonce(options)?);
    let (output, late) = run_probe(options, || {
        server
            .core
            .children
            .dispatch_probe(server.core.command(probe.arguments()), options.clone())
    })?;
    probe
        .decode_ordinary(output.status.code(), &output.stdout, &output.stderr, late)
        .map_err(|error| {
            let context = wrapper.filter(|_| error.is_probe_exit());
            ControlError::from(error).with_wrapper(context)
        })
}

#[cfg(test)]
mod tests;

#[cfg(test)]
#[path = "control/parity_tests.rs"]
mod parity_tests;

#[cfg(test)]
#[path = "control/limit_tests.rs"]
mod limit_tests;
