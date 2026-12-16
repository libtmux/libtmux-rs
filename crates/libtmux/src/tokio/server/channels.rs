use std::time::Duration;

use super::{ChannelWait, Server};
use crate::tokio::Error;
use crate::tokio::internal::wait_for;

impl Server {
    /// A parked waiter or deferred unlock belongs to the daemon that admitted it.
    async fn channel_server(&self) -> Result<Self, Error> {
        #[cfg(feature = "control-mode")]
        if let Some(native) = self.core.native_server() {
            return Ok(native.clone());
        }
        self.for_discovery().await
    }

    async fn acquire_channel(&self, channel: &str) -> Result<Self, Error> {
        let budget = self.default_timeout();
        let start = tokio::time::Instant::now();
        let server = tokio::time::timeout(budget, self.channel_server())
            .await
            .map_err(|_| libtmux_core::Error::BeforeSpawn)??;
        let remaining = budget
            .checked_sub(start.elapsed())
            .ok_or(libtmux_core::Error::BeforeSpawn)?;
        wait_for::lock(&server.core, channel, remaining).await?;
        Ok(server)
    }

    /// Signal a `wait-for` channel, releasing anything waiting on it.
    ///
    /// [`Server::wait_for_channel`] is the other half, and either order works:
    /// tmux keeps a signal nobody is waiting on, so a command that finishes
    /// before its watcher starts does not lose the race. The latch releases
    /// one wait, and one signal releases every waiter already there.
    /// Signalling the same channel twice before a wait clears the latch, so
    /// this operation is not idempotent.
    ///
    /// Signalling is not scoped to a pane or a session. The channel is a name
    /// on the server, so anything that can reach the socket can signal it,
    /// which is what makes it useful for telling an orchestrator that a
    /// command inside a pane is done.
    ///
    /// # Errors
    ///
    /// Returns an error when tmux refuses the channel name.
    pub async fn signal_channel(&self, channel: &str) -> Result<(), Error> {
        wait_for::signal(&self.core, channel).await
    }

    /// Hold a `wait-for` channel for the length of an operation.
    ///
    /// [`Self::lock_channel`] and [`Self::unlock_channel`] as a pair, so a
    /// locker that returns early, fails, or panics still releases the
    /// channel: a lock left held wedges every later locker on the server.
    ///
    /// # Errors
    ///
    /// Returns [`Error`] when locking, the callback, or unlocking fails. Use
    /// [`Self::try_with_channel_lock`] when returning a custom error type `E`
    /// or recovering `T` after an unlock failure.
    ///
    /// # Cancel safety
    ///
    /// Nothing is left held by a drop. The lock is taken and released in tasks
    /// of their own, so a scope dropped while its lock is still queued unlocks
    /// once tmux grants it, as [`Self::lock_channel`] describes.
    ///
    /// # Examples
    ///
    /// ```
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    /// # runtime.block_on(async {
    /// # let server = &libtmux::tokio::Server::builder()
    /// #     .socket_name(format!("libtmux-doc-with-channel-lock-{}", std::process::id()))
    /// #     .config_file("/dev/null")
    /// #     .build()?;
    /// # let name = format!("libtmux-with-channel-lock-{}", std::process::id());
    /// # server.try_with_session(libtmux::tokio::NewSession::new(name).size(120, 40), async |_session| {
    ///
    /// let count = server
    ///     .with_channel_lock("deploy", async |server| {
    ///         Ok(server.sessions().await?.len())
    ///     })
    ///     .await?;
    ///
    /// // The channel is free again, so the next locker is not blocked.
    /// server.lock_channel("deploy").await?;
    /// server.unlock_channel("deploy").await?;
    /// # let _ = count;
    /// #     Ok::<_, Box<dyn std::error::Error>>(())
    /// # }).await?;
    /// # server.shutdown().await?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// # })?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn with_channel_lock<T>(
        &self,
        channel: &str,
        operation: impl AsyncFnOnce(&Self) -> Result<T, Error>,
    ) -> Result<T, Error> {
        self.try_with_channel_lock(channel, operation)
            .await
            .map_err(crate::tokio::ScopeError::into_error)
    }

    /// Hold a `wait-for` channel around a custom-error operation.
    ///
    /// [`Self::lock_channel`] and [`Self::unlock_channel`] as a pair, so a
    /// locker that returns early, fails, or panics still releases the
    /// channel: a lock left held wedges every later locker on the server.
    ///
    /// # Errors
    ///
    /// [`crate::tokio::ScopeError::Creation`] when tmux refuses the lock or the lock
    /// runs out of time, `Operation` when the body fails, and `Cleanup` when
    /// the unlock fails after the body succeeded.
    ///
    /// # Cancel safety
    ///
    /// Nothing is left held by a drop. The lock is taken and released in tasks
    /// of their own, so a scope dropped while its lock is still queued unlocks
    /// once tmux grants it, as [`Self::lock_channel`] describes.
    pub async fn try_with_channel_lock<T, E>(
        &self,
        channel: &str,
        operation: impl AsyncFnOnce(&Self) -> Result<T, E>,
    ) -> Result<T, crate::tokio::ScopeError<T, E>> {
        let server = self.clone();
        let channel = channel.to_owned();
        let held = channel.clone();

        crate::tokio::internal::scoped::run(
            "with-channel-lock",
            async move { server.acquire_channel(&held).await },
            move |owner| async move { wait_for::unlock(&owner.core, &channel).await },
            operation,
        )
        .await
    }

    /// Lock a `wait-for` channel, blocking later lock attempts on it.
    ///
    /// [`Self::with_channel_lock`] pairs this with the unlock, which is
    /// usually what a caller wants. A lock another locker holds waits for its
    /// turn, up to [`Server::default_timeout`].
    ///
    /// # Errors
    ///
    /// Returns an error when tmux refuses the channel name, and
    /// [`crate::tokio::ErrorKind::Timeout`] when the channel is still held after
    /// [`Server::default_timeout`]. A dedicated subprocess waits on the daemon
    /// that admitted the request, leaving an attached control connection free.
    /// A full [`crate::tokio::DispatchLimits::max_parked`] budget refuses the client
    /// before submission with [`Error::ParkedLimitExceeded`].
    ///
    /// # Cancel safety
    ///
    /// Nothing is left held. The lock is taken in a task of its own, so a lock
    /// that is dropped -- or that runs out of time -- while queued behind
    /// another locker is not withdrawn from tmux, which cannot withdraw one:
    /// it is granted in turn and released at once. Between those two, later
    /// lockers wait as they would for any other holder.
    ///
    /// Shutting the server down while such a lock is queued is the exception,
    /// because it kills the client: tmux then grants the lock to a client that
    /// is gone and every later lock on the channel blocks forever. A tmux
    /// defect (`cmd_wait_for_unlock` in `cmd-wait-for.c`), measured on 3.2a,
    /// 3.7d and 3.8.
    pub async fn lock_channel(&self, channel: &str) -> Result<(), Error> {
        self.acquire_channel(channel).await.map(|_| ())
    }

    /// Unlock a `wait-for` channel.
    ///
    /// Always call this from whatever locked with [`Self::lock_channel`],
    /// including on an error path: a locker that ends without unlocking can
    /// wedge the channel for everyone else.
    ///
    /// # Errors
    ///
    /// Returns an error when tmux refuses the channel name.
    pub async fn unlock_channel(&self, channel: &str) -> Result<(), Error> {
        wait_for::unlock(&self.core, channel).await
    }

    /// Wait for a `wait-for` channel to be signalled.
    ///
    /// The blocking half of [`Server::signal_channel`]. Nothing polls: tmux
    /// releases the wait when the channel is signalled, so a caller costs one
    /// idle client rather than a loop.
    ///
    /// This waits for something to *say* it happened. It does not watch a
    /// pane, so what signals the channel is the caller's to arrange -- a
    /// command ending with `tmux wait-for -S <channel>` is the usual shape.
    ///
    /// The channel latches. Signalling one nothing is waiting on is kept, and
    /// the next wait returns at once; the latch is one-shot, so a second wait
    /// blocks again. One signal releases every waiter present at the time. So
    /// signalling before the wait starts is safe, which is what makes this
    /// usable for a command that may finish first.
    ///
    /// That holds across the supported range. `cmd-wait-for.c` is identical
    /// between 3.5a and 3.7c, and the only changes since 3.2a are an argument
    /// table gaining a field, an accessor replacing a direct index, and a
    /// local being renamed -- none of them near the flag the latch is kept in.
    /// Measured directly on 3.2a, 3.5a, 3.7c and 3.7d.
    ///
    /// A wait that runs out of time leaves its client on the channel, because
    /// tmux cannot withdraw one and a killed client would eat the channel's
    /// next signal. Another wait on the same channel joins that client rather
    /// than opening a second, and a signal that releases it with nobody
    /// waiting is kept for the next wait, which is where the latch above
    /// survives a wait that gave up. The client is this process's, so it ends
    /// with [`Server::shutdown`]. It uses the separate
    /// [`crate::tokio::DispatchLimits::max_parked`] budget, leaving ordinary dispatch
    /// capacity available for signalling and unlocking. A retained signal
    /// holds its place until consumed. Saturation refuses a new channel without
    /// evicting signals or opening a client; waits on the same channel can join.
    /// A fresh discovery that verifies a replacement daemon retires the old
    /// generation's clients and signals. Old signals never satisfy new waits.
    ///
    /// `within` is capped at [`Server::default_timeout`]: ask for longer by
    /// building the server with a longer timeout.
    ///
    /// # Errors
    ///
    /// Returns an error when tmux refuses the channel name or cannot be
    /// reached. Running out of time is [`ChannelWait::TimedOut`] rather than
    /// an error, so "nothing signalled it" stays distinct from "the command
    /// did not get through" -- the caller retries only one of those.
    /// [`Error::ParkedLimitExceeded`] means the separate parked budget was full
    /// before a client was submitted.
    ///
    /// A control-backed server parks an ordinary client on the same daemon.
    /// Commands on the attached control connection can still run while it waits.
    ///
    /// # Cancel safety
    ///
    /// Nothing is lost by a drop, and nothing is left for the next caller to
    /// find: the client stays on the channel exactly as it does after
    /// [`ChannelWait::TimedOut`], and a signal that releases it is kept for
    /// the next wait on this server handle or any clone of it.
    ///
    /// A process outside this one is the exception. The signal that releases
    /// the parked client is spent in tmux, so a *different* process waiting on
    /// the same channel afterwards does not see it; tmux offers no way to take
    /// a waiter back out, and forging a replacement signal would release
    /// somebody else's wait.
    ///
    /// # Examples
    ///
    /// ```
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    /// # runtime.block_on(async {
    /// use libtmux::tokio::ChannelWait;
    /// use std::time::Duration;
    ///
    /// # let server = &libtmux::tokio::Server::builder()
    /// #     .socket_name(format!("libtmux-doc-wait-for-channel-{}", std::process::id()))
    /// #     .config_file("/dev/null")
    /// #     .build()?;
    /// # let name = format!("libtmux-wait-for-channel-{}", std::process::id());
    /// # server.try_with_session(libtmux::tokio::NewSession::new(name).size(120, 40), async |_session| {
    /// // Signalling first is safe: the channel keeps it.
    /// server.signal_channel("ready").await?;
    /// let outcome = server.wait_for_channel("ready", Duration::from_secs(5)).await?;
    /// assert_eq!(outcome, ChannelWait::Signalled);
    ///
    /// // The latch is spent, so a second wait runs out of time instead.
    /// let again = server.wait_for_channel("ready", Duration::from_millis(200)).await?;
    /// assert_eq!(again, ChannelWait::TimedOut);
    /// #     Ok::<_, Box<dyn std::error::Error>>(())
    /// # }).await?;
    /// # server.shutdown().await?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// # })?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn wait_for_channel(
        &self,
        channel: &str,
        within: Duration,
    ) -> Result<ChannelWait, Error> {
        let budget = within.min(self.default_timeout());
        let start = tokio::time::Instant::now();
        let Ok(owner) = tokio::time::timeout(budget, self.channel_server()).await else {
            return Ok(ChannelWait::TimedOut);
        };
        let owner = owner?;
        wait_for::wait(&owner.core, channel, budget.saturating_sub(start.elapsed())).await
    }
}
