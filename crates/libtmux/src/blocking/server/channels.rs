use std::ffi::OsString;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use libtmux_core::driver::{ProcessStatus, RequestId};

use super::Server;
use crate::blocking::internal::channel_waits::{Join, Reservation};
use crate::blocking::internal::scoped;
use crate::blocking::{
    ActiveRequest, ChannelWait, Command, CommandResult, CommandSummary, ObjectError,
    OperationError, RequestOptions, RequestTimeout, ScopeError, ServerGeneration, TmuxVersion,
    supervisor,
};

struct ParkedRequest {
    id: RequestId,
    command: std::process::Command,
    summary: CommandSummary,
    children: supervisor::Children,
    options: ActiveRequest,
}

impl ParkedRequest {
    fn run(self, reservation: Arc<Reservation>) -> Result<(), ObjectError> {
        let (out, _) = self
            .children
            .dispatch_parked(self.command, self.options, reservation)?;
        let result = CommandResult::new(
            self.id,
            self.summary,
            ProcessStatus::from_exit_status(out.status),
            out.stdout,
            out.stderr,
        );
        result.refusal_for("wait-for").map_or(Ok(()), Err)
    }
}

fn command(flag: Option<&'static str>, channel: &str) -> Command {
    let mut command = Command::new("wait-for");
    if let Some(flag) = flag {
        command = command.arg(flag);
    }
    command.arg("--").arg(channel)
}

impl Server {
    fn channel_endpoint(
        &self,
        deadline: Option<Instant>,
    ) -> Result<(Self, ServerGeneration, TmuxVersion), ObjectError> {
        #[cfg(feature = "control-mode")]
        if let Some(native) = self.core.native_server() {
            return native.channel_endpoint(deadline);
        }
        self.core.children.ensure_open()?;
        let generation = if let Some(generation) = self.core.expected_generation() {
            generation
        } else {
            let ticket = self.core.channel_waits().begin_observation();
            let generation = match deadline {
                Some(end) => self
                    .generation_with(RequestOptions::default().timeout(RequestTimeout::At(end)))?,
                None => self.generation()?,
            };
            self.core
                .channel_waits()
                .observed_generation(ticket, generation)?;
            generation
        };
        let owner = self.bound_to(generation)?;
        let (version, _) = owner
            .core
            .qualified_version(&owner.core.request(deadline)?, false)?;
        Ok((owner, generation, version))
    }

    fn parked_request(
        &self,
        command: &Command,
        version: &TmuxVersion,
        reservation: &Reservation,
    ) -> Result<ParkedRequest, ObjectError> {
        let id = self.core.next_request_id();
        let launcher = self.core.config.command();
        let global = launcher.get_args();
        let first = global.len();
        libtmux_core::driver::validate_argv(
            id,
            launcher.get_program(),
            global.chain(command.logical_words()),
            first,
        )?;
        let mut args = vec![OsString::from("-N")];
        command.extend_argv(&mut args);
        let mut options = self.core.request(None)?;
        options.cancellation = reservation.cancellation.clone();
        Ok(ParkedRequest {
            id,
            command: self
                .core
                .command(version.fence_ordinary_argv(self.core.fence_generation(args))),
            summary: command.summary(),
            children: self.core.children.clone(),
            options,
        })
    }

    /// Signal a channel, waking its waiters or leaving a signal for its next waiter.
    ///
    /// # Errors
    ///
    /// Returns a dispatch error or tmux's refusal.
    pub fn signal_channel(&self, channel: &str) -> Result<(), ObjectError> {
        crate::blocking::internal::listing::mutate(
            &self.core,
            "wait-for",
            command(Some("-S"), channel),
        )
    }

    /// Wait for a signal. The timeout includes identifying the daemon.
    ///
    /// If a client has already parked when the wait times out, it keeps a
    /// later signal for the next wait on this handle or a clone.
    ///
    /// # Errors
    ///
    /// Reports an unavailable server, exhausted parked-client capacity or a failed command.
    pub fn wait_for_channel(
        &self,
        channel: &str,
        within: Duration,
    ) -> Result<ChannelWait, ObjectError> {
        let start = Instant::now();
        let deadline = start.checked_add(within.min(self.default_timeout()));
        let (owner, generation, version) = match self.channel_endpoint(deadline) {
            Err(error)
                if deadline.is_some_and(|end| Instant::now() >= end) && error.is_wait_timeout() =>
            {
                return Ok(ChannelWait::TimedOut);
            }
            other => other?,
        };
        loop {
            let waits = owner.core.channel_waits();
            let (signal, opening) = match waits.join(
                generation,
                channel,
                owner.core.configuration().dispatch_limits().parked(),
            )? {
                Join::Kept => return Ok(ChannelWait::Signalled),
                Join::Waiting(signal, opening) => (signal, opening),
            };
            if let Some(reservation) = opening {
                let request = owner.parked_request(&command(None, channel), &version, &reservation);
                let queue = owner.core.weak_channel_waits();
                let name = channel.to_owned();
                let wake = Arc::clone(&signal);
                let spawned = std::thread::Builder::new()
                    .name("tmux-channel-wait".into())
                    .spawn(move || {
                        let result = request.and_then(|request| request.run(reservation));
                        if let Some(queue) = queue.upgrade() {
                            queue.finish(generation, name, &wake, result);
                        }
                    });
                if let Err(source) = spawned {
                    waits.finish(
                        generation,
                        channel.to_owned(),
                        &signal,
                        Err(OperationError::Spawn(source).into()),
                    );
                }
            }
            if let Some(outcome) = signal.wait(generation, deadline)? {
                return Ok(outcome);
            }
            if deadline.is_some_and(|end| Instant::now() >= end) {
                return Ok(ChannelWait::TimedOut);
            }
        }
    }

    fn acquire_channel(&self, channel: &str) -> Result<Self, ObjectError> {
        let budget = self.default_timeout();
        let deadline = Instant::now().checked_add(budget);
        let (owner, generation, version) = self.channel_endpoint(deadline)?;
        let reservation = owner.core.channel_waits().reserve(
            generation,
            owner.core.configuration().dispatch_limits().parked(),
        )?;
        let action = command(Some("-L"), channel);
        let request = owner.parked_request(&action, &version, &reservation)?;
        let id = request.id.get();
        // Build the release against the same generation without retaining the
        // Server and the registry whose last handle cancels parked clients.
        let mut release_args = Vec::new();
        command(Some("-U"), channel).extend_argv(&mut release_args);
        let release = owner
            .core
            .command(version.fence_ordinary_argv(owner.core.fence_generation(release_args)));
        let children = owner.core.children.clone();
        let output_limits = owner.core.configuration().output_limits();
        // A zero-capacity handoff either transfers the lock to a waiting caller
        // or returns the grant to the worker, which releases it on the same daemon.
        let (grant, receiver) = mpsc::sync_channel(0);
        std::thread::Builder::new()
            .name("tmux-channel-lock".into())
            .spawn(move || {
                if let Err(mpsc::SendError(Ok(()))) = grant.send(request.run(reservation)) {
                    if let Ok(options) = RequestOptions::default()
                        .start(Instant::now().checked_add(budget), output_limits)
                    {
                        let _ = children.dispatch_ordinary(release, options, None, false);
                    }
                }
            })
            .map_err(OperationError::Spawn)?;
        let granted = match deadline {
            Some(end) => receiver.recv_timeout(end.saturating_duration_since(Instant::now())),
            None => receiver
                .recv()
                .map_err(|_| mpsc::RecvTimeoutError::Disconnected),
        };
        match granted {
            Ok(result) => result.map(|()| owner),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                Err(ObjectError::timeout(id, action.summary(), budget))
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                Err(ObjectError::supervisor_lost(id, action.summary()))
            }
        }
    }

    /// Acquire a named tmux lock within the server's request timeout.
    ///
    /// # Errors
    ///
    /// A late grant is released by the queued owner. Capacity, timeout and dispatch failures are reported.
    pub fn lock_channel(&self, channel: &str) -> Result<(), ObjectError> {
        self.acquire_channel(channel).map(|_| ())
    }

    /// Unlock a named tmux channel.
    ///
    /// # Errors
    ///
    /// Returns the dispatch error or the command refusal.
    pub fn unlock_channel(&self, channel: &str) -> Result<(), ObjectError> {
        crate::blocking::internal::listing::mutate(
            &self.core,
            "wait-for",
            command(Some("-U"), channel),
        )
    }

    /// Hold a named lock around a closure and release it on return or unwind.
    ///
    /// # Errors
    ///
    /// Returns [`ObjectError`] when acquisition, the closure, or release fails. Use
    /// [`Self::try_with_channel_lock`] to keep a custom closure error type `E`
    /// or recover `T` after a release failure.
    pub fn with_channel_lock<T>(
        &self,
        channel: &str,
        operation: impl FnOnce(&Self) -> Result<T, ObjectError>,
    ) -> Result<T, ObjectError> {
        self.try_with_channel_lock(channel, operation)
            .map_err(ScopeError::into_error)
    }

    /// Hold a named lock around a custom-error closure and release it on return or unwind.
    ///
    /// # Errors
    ///
    /// Reports acquisition, closure and release failures through [`ScopeError`].
    pub fn try_with_channel_lock<T, E>(
        &self,
        channel: &str,
        operation: impl FnOnce(&Self) -> Result<T, E>,
    ) -> Result<T, ScopeError<T, E>> {
        scoped::run(
            "with-channel-lock",
            || self.acquire_channel(channel),
            |owner| owner.unlock_channel(channel),
            operation,
        )
    }
}
