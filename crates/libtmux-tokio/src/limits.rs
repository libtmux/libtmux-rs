//! Budgets that bound what one server may consume.
//!
//! tmux is not an adversary, but it is an unbounded producer: a pane with a
//! large history, a buffer someone pasted a file into, or a `run-shell` that
//! keeps printing all answer with as many bytes as they have. A library that
//! reads those into memory without a ceiling makes the operating system decide
//! when to stop, which it does by killing the caller's process.
//!
//! These are deliberately generous rather than tight. The point is that a
//! ceiling exists and is named in an error, not that it is small.

use std::time::Duration;

#[cfg(feature = "control-mode")]
pub use libtmux_core::ControlClientLimits;
pub use libtmux_core::{DispatchLimits, OutputLimits};

/// What one control-mode connection may accumulate before it gives up.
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
/// # #[cfg(feature = "control-mode")] {
/// use libtmux_tokio::ControlLimits;
///
/// let limits = ControlLimits::default().max_line_bytes(4096);
/// assert_eq!(limits.line_bytes(), 4096);
/// # }
/// ```
#[cfg(feature = "control-mode")]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ControlLimits {
    pub(crate) max_line_bytes: usize,
    pub(crate) max_block_bytes: usize,
    pub(crate) max_reply_blocks: usize,
    pub(crate) max_pending_requests: usize,
    pub(crate) max_events: usize,
    pub(crate) max_event_bytes: usize,
    pub(crate) drain_timeout: Duration,
}

#[cfg(feature = "control-mode")]
impl ControlLimits {
    /// 8 MiB for one line. A pane printing a single enormous line is the
    /// realistic way to reach this, and it is well past anything a terminal
    /// displays.
    pub const DEFAULT_LINE_BYTES: usize = 8 * 1024 * 1024;

    /// 64 MiB for one `%begin`/`%end` block, which is a whole command's
    /// answer rather than one line.
    pub const DEFAULT_BLOCK_BYTES: usize = 64 * 1024 * 1024;

    /// Set the budget for a single protocol line.
    #[must_use]
    pub const fn max_line_bytes(self, bytes: usize) -> Self {
        Self {
            max_line_bytes: bytes,
            ..self
        }
    }

    /// Set the budget for one command's response block.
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

    pub(crate) const fn shared(self) -> libtmux_core::control::ControlLimits {
        libtmux_core::control::ControlLimits {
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

    /// The budget for one command's response block.
    #[must_use]
    pub const fn block_bytes(self) -> usize {
        self.max_block_bytes
    }
}

#[cfg(feature = "control-mode")]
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
