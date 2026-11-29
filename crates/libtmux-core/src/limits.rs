//! Budgets shared by native clients.

use std::time::Duration;

const CONTROL_REPLY_BLOCK_FRAMING_BYTES: usize = 160;
const CONTROL_REPLY_FENCE_FRAMING_BYTES: usize = 256;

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

    /// A saturated wire allowance for a routed control response drain.
    ///
    /// Reserve 160 bytes per permitted block for delimiters and 256 bytes for
    /// the private request fence. The tracker separately enforces the
    /// connection's wire ceiling before payload caps are applied.
    #[doc(hidden)]
    #[must_use]
    pub const fn control_reply_wire_bytes(self, max_reply_blocks: usize) -> usize {
        self.stdout_bytes()
            .saturating_add(self.stderr_bytes())
            .saturating_add(max_reply_blocks.saturating_mul(CONTROL_REPLY_BLOCK_FRAMING_BYTES))
            .saturating_add(CONTROL_REPLY_FENCE_FRAMING_BYTES)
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

/// What one control-mode connection may accumulate before it gives up.
///
/// Typed clients default to an eight MiB line and a 64 MiB response drain.
/// [`crate::control::ControlLimits`] retains the raw protocol defaults of one
/// MiB and four MiB. Explicit protocol limits can be passed to native raw APIs.
///
/// Control mode is a framed text protocol read from a process that keeps
/// running, so the framing is the only thing bounding memory: a line that
/// never ends, or a `%begin` block whose `%end` never arrives, otherwise grows
/// until the machine notices. A subprocess dispatch at least ends when the
/// process does.
///
/// # Examples
///
/// ```
/// use libtmux_core::ControlLimits;
///
/// let limits = ControlLimits::default().max_line_bytes(4096);
/// assert_eq!(limits.line_bytes(), 4096);
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ControlLimits {
    max_line_bytes: usize,
    max_block_bytes: usize,
    max_reply_blocks: usize,
    max_pending_requests: usize,
    max_events: usize,
    max_event_bytes: usize,
    drain_timeout: Duration,
}

impl ControlLimits {
    /// 8 MiB for one line. A pane printing a single enormous line is the
    /// realistic way to reach this, and it is well past anything a terminal
    /// displays.
    pub const DEFAULT_LINE_BYTES: usize = 8 * 1024 * 1024;

    /// 64 MiB for one command's response drain, including nested and hook blocks.
    pub const DEFAULT_BLOCK_BYTES: usize = 64 * 1024 * 1024;

    /// Set the budget for a single protocol line.
    #[must_use]
    pub const fn max_line_bytes(self, bytes: usize) -> Self {
        Self {
            max_line_bytes: bytes,
            ..self
        }
    }

    /// Set the budget for one command's complete response drain.
    #[must_use]
    pub const fn max_block_bytes(self, bytes: usize) -> Self {
        Self {
            max_block_bytes: bytes,
            ..self
        }
    }

    /// Set the number of input and hook blocks allowed before a request fence.
    #[must_use]
    pub const fn max_reply_blocks(mut self, blocks: usize) -> Self {
        self.max_reply_blocks = blocks;
        self
    }

    /// Set the total number of queued, active and draining requests.
    #[must_use]
    pub const fn max_pending_requests(mut self, requests: usize) -> Self {
        self.max_pending_requests = requests;
        self
    }

    /// Set the number of notices retained while the subscriber is idle.
    #[must_use]
    pub const fn max_events(mut self, events: usize) -> Self {
        self.max_events = events;
        self
    }

    /// Set the wire-byte budget represented by retained notices.
    #[must_use]
    pub const fn max_event_bytes(mut self, bytes: usize) -> Self {
        self.max_event_bytes = bytes;
        self
    }

    /// Set how long a cancelled request may drain before the connection closes.
    #[must_use]
    pub const fn drain_timeout(mut self, timeout: Duration) -> Self {
        self.drain_timeout = timeout;
        self
    }

    /// Convert public client budgets to the protocol tracker limits.
    #[doc(hidden)]
    #[must_use]
    pub const fn wire_limits(self) -> crate::control::ControlLimits {
        crate::control::ControlLimits {
            max_line_bytes: self.max_line_bytes,
            max_reply_bytes: self.max_block_bytes,
            max_reply_blocks: self.max_reply_blocks,
            max_pending_requests: self.max_pending_requests,
            max_events: self.max_events,
            max_event_bytes: self.max_event_bytes,
            drain_timeout: self.drain_timeout,
        }
    }

    /// The budget for a single protocol line.
    #[must_use]
    pub const fn line_bytes(self) -> usize {
        self.max_line_bytes
    }

    /// The budget for one command's complete response drain.
    #[must_use]
    pub const fn block_bytes(self) -> usize {
        self.max_block_bytes
    }
}

impl Default for ControlLimits {
    fn default() -> Self {
        Self {
            max_line_bytes: Self::DEFAULT_LINE_BYTES,
            max_block_bytes: Self::DEFAULT_BLOCK_BYTES,
            max_reply_blocks: 256,
            max_pending_requests: 16,
            max_events: 256,
            max_event_bytes: 4 * 1024 * 1024,
            drain_timeout: Duration::from_secs(1),
        }
    }
}

impl From<ControlLimits> for crate::control::ControlLimits {
    fn from(limits: ControlLimits) -> Self {
        limits.wire_limits()
    }
}

#[cfg(test)]
mod tests {
    use super::{ControlLimits, OutputLimits};
    use std::time::Duration;

    #[test]
    fn routed_wire_allowance_preserves_framing_and_saturates() {
        let limits = OutputLimits::default()
            .max_stdout_bytes(1024)
            .max_stderr_bytes(2048);
        assert_eq!(limits.control_reply_wire_bytes(2), 3648);
        let empty = limits.max_stdout_bytes(0).max_stderr_bytes(0);
        assert_eq!(empty.control_reply_wire_bytes(0), 256);
        assert_eq!(empty.control_reply_wire_bytes(3), 736);
        assert_eq!(empty.control_reply_wire_bytes(usize::MAX), usize::MAX);
        assert_eq!(
            limits
                .max_stdout_bytes(usize::MAX)
                .control_reply_wire_bytes(0),
            usize::MAX
        );
        assert_eq!(
            empty
                .max_stderr_bytes(usize::MAX - 1)
                .control_reply_wire_bytes(0),
            usize::MAX
        );
    }

    #[test]
    fn fluent_control_limits_preserve_exact_wire_budgets_and_raw_defaults() {
        let typed = ControlLimits::default();
        assert_eq!(typed.line_bytes(), 8 * 1024 * 1024);
        assert_eq!(typed.block_bytes(), 64 * 1024 * 1024);
        let raw = crate::control::ControlLimits::default();
        assert_eq!(raw.max_line_bytes, 1024 * 1024);
        assert_eq!(raw.max_reply_bytes, 4 * 1024 * 1024);
        let limits = typed
            .max_line_bytes(128)
            .max_block_bytes(256)
            .max_reply_blocks(3)
            .max_pending_requests(4)
            .max_events(5)
            .max_event_bytes(6)
            .drain_timeout(Duration::from_millis(7))
            .wire_limits();
        assert_eq!((limits.max_line_bytes, limits.max_reply_bytes), (128, 256));
        assert_eq!(
            (limits.max_reply_blocks, limits.max_pending_requests),
            (3, 4)
        );
        assert_eq!((limits.max_events, limits.max_event_bytes), (5, 6));
        assert_eq!(limits.drain_timeout, Duration::from_millis(7));
    }
}
