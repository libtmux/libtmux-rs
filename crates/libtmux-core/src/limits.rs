//! Budgets shared by native clients.

use std::time::Duration;

/// How many bytes one dispatch may read from each stream.
///
/// Exceeding a budget fails the dispatch with
/// [`Error::OutputLimitExceeded`](crate::driver::Error::OutputLimitExceeded) rather
/// than truncating, because a truncated tmux listing is a shorter listing: it
/// decodes cleanly and says something false. A caller who wants the first N
/// bytes of a pane asks tmux for them.
///
/// # Examples
///
/// ```
/// use libtmux_core::OutputLimits;
///
/// // The default is roomy enough for a pane with a very long history.
/// assert_eq!(OutputLimits::default().stdout_bytes(), 32 * 1024 * 1024);
///
/// // Tighten it where the caller knows the answer is small.
/// let limits = OutputLimits::default().max_stdout_bytes(64 * 1024);
/// assert_eq!(limits.stdout_bytes(), 64 * 1024);
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OutputLimits {
    max_stdout_bytes: usize,
    max_stderr_bytes: usize,
}

impl OutputLimits {
    /// 32 MiB of stdout, which is more history than a pane usually holds.
    pub const DEFAULT_STDOUT_BYTES: usize = 32 * 1024 * 1024;

    /// 1 MiB of stderr. tmux's errors are one line; anything approaching this
    /// is a runaway rather than a message.
    pub const DEFAULT_STDERR_BYTES: usize = 1024 * 1024;

    /// Set the stdout budget for one dispatch.
    #[must_use]
    pub const fn max_stdout_bytes(self, bytes: usize) -> Self {
        Self {
            max_stdout_bytes: bytes,
            ..self
        }
    }

    /// Set the stderr budget for one dispatch.
    #[must_use]
    pub const fn max_stderr_bytes(self, bytes: usize) -> Self {
        Self {
            max_stderr_bytes: bytes,
            ..self
        }
    }

    /// The stdout budget for one dispatch.
    #[must_use]
    pub const fn stdout_bytes(self) -> usize {
        self.max_stdout_bytes
    }

    /// The stderr budget for one dispatch.
    #[must_use]
    pub const fn stderr_bytes(self) -> usize {
        self.max_stderr_bytes
    }
}

impl Default for OutputLimits {
    fn default() -> Self {
        Self {
            max_stdout_bytes: Self::DEFAULT_STDOUT_BYTES,
            max_stderr_bytes: Self::DEFAULT_STDERR_BYTES,
        }
    }
}

/// How much work one server may have in flight at once.
///
/// Every dispatch is a tmux client process with its own pipes and reader
/// tasks. Without a ceiling, a caller that fans out -- an agent driving the
/// MCP server, a reconciler sweeping every pane -- turns its own concurrency
/// into process, descriptor, and memory pressure on the machine, and tmux
/// itself serializes on the far side regardless.
///
/// Parked channel clients have a separate budget so that signalling and
/// unlocking can still run. A retained channel signal keeps its parked slot
/// until a wait consumes it; saturation never evicts a signal.
///
/// # Examples
///
/// ```
/// use libtmux_core::DispatchLimits;
///
/// let limits = DispatchLimits::default().max_in_flight(4).max_parked(8);
/// assert_eq!(limits.in_flight(), 4);
/// assert_eq!(limits.parked(), 8);
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DispatchLimits {
    max_in_flight: usize,
    max_parked: usize,
    acquire_timeout: Option<Duration>,
}

impl DispatchLimits {
    /// How many dispatches may run at once by default.
    ///
    /// tmux serializes commands on its own thread, so more clients than this
    /// buys queueing rather than throughput.
    pub const DEFAULT_IN_FLIGHT: usize = 16;

    /// How many parked clients or retained channel signals are allowed by default.
    pub const DEFAULT_PARKED: usize = 16;

    /// Set how many dispatches may run at once.
    ///
    /// Zero is treated as one: a server that admits nothing cannot answer.
    #[must_use]
    pub const fn max_in_flight(self, permits: usize) -> Self {
        Self {
            max_in_flight: if permits == 0 { 1 } else { permits },
            ..self
        }
    }

    /// Set the budget for parked channel clients and retained channel signals.
    ///
    /// This budget is shared by cloned servers and handles derived over control
    /// mode. A timed-out wait keeps its place, and a later signal keeps that
    /// place until consumed. New clients are refused immediately with
    /// [`Error::ParkedLimitExceeded`](crate::driver::Error::ParkedLimitExceeded) when
    /// full. Same-channel waits still join an admitted client or consume its
    /// signal. Zero is treated as one.
    #[must_use]
    pub const fn max_parked(self, permits: usize) -> Self {
        Self {
            max_parked: if permits == 0 { 1 } else { permits },
            ..self
        }
    }

    /// How long a dispatch waits for a permit before giving up.
    ///
    /// `None` waits as long as the dispatch's own deadline allows. A value
    /// may shorten that wait but never extends the dispatch deadline. It
    /// makes overload distinguishable from slowness:
    /// [`Error::Overloaded`](crate::driver::Error::Overloaded) says the server never
    /// started the work, so retrying it is safe.
    #[must_use]
    pub const fn acquire_timeout(self, timeout: Option<Duration>) -> Self {
        Self {
            acquire_timeout: timeout,
            ..self
        }
    }

    /// The maximum wait for a dispatch slot, before its request deadline.
    #[must_use]
    pub const fn admission_timeout(self) -> Option<Duration> {
        self.acquire_timeout
    }

    /// How many dispatches may run at once.
    #[must_use]
    pub const fn in_flight(self) -> usize {
        self.max_in_flight
    }

    /// The budget for parked channel clients and retained channel signals.
    #[must_use]
    pub const fn parked(self) -> usize {
        self.max_parked
    }
}

impl Default for DispatchLimits {
    fn default() -> Self {
        Self {
            max_in_flight: Self::DEFAULT_IN_FLIGHT,
            max_parked: Self::DEFAULT_PARKED,
            acquire_timeout: None,
        }
    }
}

/// How many persistent control-mode clients one server may hold.
///
/// Kept separate from [`DispatchLimits`]: a watcher may live for minutes,
/// while an ordinary command should still get a short-lived client process.
///
/// # Examples
///
/// ```
/// use libtmux_core::ControlClientLimits;
///
/// let limits = ControlClientLimits::default().max_clients(4);
/// assert_eq!(limits.clients(), 4);
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ControlClientLimits {
    max_clients: usize,
    acquire_timeout: Option<Duration>,
}

impl ControlClientLimits {
    /// How many persistent clients one server admits by default.
    pub const DEFAULT_CLIENTS: usize = 16;

    /// Set how many persistent clients may remain attached.
    ///
    /// Zero is treated as one: a server that admits nothing cannot observe.
    #[must_use]
    pub const fn max_clients(self, clients: usize) -> Self {
        Self {
            max_clients: if clients == 0 { 1 } else { clients },
            ..self
        }
    }

    /// Set how long a client waits for a place before reporting overload.
    ///
    /// `None` uses the server's ordinary request deadline. A shorter value
    /// makes saturation fail promptly without extending that deadline.
    #[must_use]
    pub const fn acquire_timeout(self, timeout: Option<Duration>) -> Self {
        Self {
            acquire_timeout: timeout,
            ..self
        }
    }

    /// The maximum wait for a client slot, before its request deadline.
    #[must_use]
    pub const fn admission_timeout(self) -> Option<Duration> {
        self.acquire_timeout
    }

    /// How many persistent clients may remain attached.
    #[must_use]
    pub const fn clients(self) -> usize {
        self.max_clients
    }
}

impl Default for ControlClientLimits {
    fn default() -> Self {
        Self {
            max_clients: Self::DEFAULT_CLIENTS,
            acquire_timeout: None,
        }
    }
}
