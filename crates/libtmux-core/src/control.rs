//! Bounded protocol state shared by native control-mode drivers.

use std::fmt;
use std::time::Duration;

use crate::{Command, CreationNonce, PaneId, WindowId};

#[doc(hidden)]
pub mod arguments;
mod events;
mod policy;
mod qualification;
mod result;
mod tracker;

pub use events::Event;
#[doc(hidden)]
pub use policy::valid_subscription_name;
pub use policy::{ControlCommandRefusal, require_shared_control};
pub use qualification::{ControlIdentity, ControlProbe};
pub use result::BlockResult;
#[doc(hidden)]
pub use tracker::Tracker;

/// Reject an admission count that cannot be represented by both clients.
///
/// # Errors
///
/// Rejects zero or a count above the common semaphore capacity.
#[doc(hidden)]
pub fn validate_limits(limits: ControlLimits) -> Result<(), ControlFault> {
    if limits.max_pending_requests == 0 || limits.max_pending_requests > usize::MAX >> 3 {
        Err(ControlFault::Busy {
            limit: limits.max_pending_requests,
        })
    } else {
        Ok(())
    }
}

/// What a subscription watches.
///
/// tmux reads this from the shape of the argument rather than from a keyword:
/// `%` introduces a pane, `@` a window, `*` stands for every one of them, and
/// anything else names the session the control client is attached to. The
/// session case is therefore spelled as nothing at all, which is the canonical
/// form rather than a special case.
///
/// # Examples
///
/// ```
/// use libtmux_core::control::Subscription;
///
/// assert_eq!(Subscription::AllPanes.to_string(), "%*");
/// assert_eq!(Subscription::AllWindows.to_string(), "@*");
///
/// // The session the connection is attached to, named by naming nothing.
/// assert_eq!(Subscription::Session.to_string(), "");
/// ```
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum Subscription {
    /// The session this connection is attached to.
    Session,
    /// One window.
    Window(
        /// The window ID used to scope the watched format.
        WindowId,
    ),
    /// Every window in the attached session.
    AllWindows,
    /// One pane.
    Pane(
        /// The pane ID used to scope the watched format.
        PaneId,
    ),
    /// Every pane in the attached session.
    AllPanes,
}

impl fmt::Display for Subscription {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Session => Ok(()),
            Self::Window(window) => write!(formatter, "{window}"),
            Self::AllWindows => formatter.write_str("@*"),
            Self::Pane(pane) => write!(formatter, "{pane}"),
            Self::AllPanes => formatter.write_str("%*"),
        }
    }
}

/// Memory and admission bounds for a persistent control connection.
///
/// Reply limits still apply while a cancelled caller's response is discarded.
/// Event overflow produces a gap and never prevents reply parsing.
///
/// # Examples
///
/// ```
/// use libtmux_core::control::ControlLimits;
///
/// let limits = ControlLimits { max_events: 8, ..ControlLimits::default() };
/// assert_eq!(limits.max_events, 8);
/// ```
#[derive(Clone, Copy, Debug)]
pub struct ControlLimits {
    /// Maximum bytes in one protocol record, including its newline.
    pub max_line_bytes: usize,
    /// Maximum wire bytes in one complete request drain, including hooks.
    pub max_reply_bytes: usize,
    /// Maximum reply blocks before the request's private fence.
    pub max_reply_blocks: usize,
    /// Maximum queued or completed requests held by the protocol tracker.
    pub max_pending_requests: usize,
    /// Maximum queued notices, before overflow coalesces into a gap.
    pub max_events: usize,
    /// Maximum wire bytes represented by queued notices.
    pub max_event_bytes: usize,
    /// Time allowed to drain a cancelled request before closing the connection.
    pub drain_timeout: Duration,
}

impl Default for ControlLimits {
    fn default() -> Self {
        Self {
            max_line_bytes: 1024 * 1024,
            max_reply_bytes: 4 * 1024 * 1024,
            max_reply_blocks: 256,
            max_pending_requests: 16,
            max_events: 256,
            max_event_bytes: 4 * 1024 * 1024,
            drain_timeout: Duration::from_secs(1),
        }
    }
}

/// A protocol or admission failure without reply payload bytes.
///
/// # Examples
///
/// ```
/// use libtmux_core::control::ControlFault;
///
/// let fault = ControlFault::LineLimit { limit: 64 };
/// assert!(fault.to_string().contains("64"));
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ControlFault {
    /// The connection has stopped accepting requests.
    Closed,
    /// All bounded request slots are occupied.
    Busy {
        /// The request capacity.
        limit: usize,
    },
    /// A protocol record exceeded its bound.
    LineLimit {
        /// The record byte limit.
        limit: usize,
    },
    /// A reply drain exceeded its bound.
    ReplyLimit {
        /// The reply wire-byte limit.
        limit: usize,
    },
    /// A reply drain contained too many blocks.
    BlockLimit {
        /// The block-count limit.
        limit: usize,
    },
    /// Framing did not contain one valid timestamp, number and flags tuple.
    InvalidHeader,
    /// A terminator did not match the complete open frame tuple.
    WrongTerminator,
    /// A command block arrived without an admitted request.
    UnownedReply,
    /// A fence arrived without the action and fence blocks it must follow.
    InvalidFence,
    /// The attached connection did not return its exact challenged identity.
    InvalidChallenge,
    /// The initial attachment did not succeed.
    AttachRejected,
    /// The initial session notice named another session.
    WrongSession,
    /// The stream ended before all admitted requests were drained.
    Disconnected,
    /// A command could not be encoded without losing its bytes.
    InvalidCommand,
    /// A command line exceeded the configured bound.
    CommandLimit {
        /// The command byte limit.
        limit: usize,
    },
    /// A command or cancellation drain reached its deadline.
    Deadline,
    /// The caller cancelled its command.
    Cancelled,
}

impl fmt::Display for ControlFault {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Closed => formatter.write_str("control connection is closed"),
            Self::Busy { limit } => {
                write!(formatter, "all {limit} control request slots are in use")
            }
            Self::LineLimit { limit } => write!(formatter, "control record exceeded {limit} bytes"),
            Self::ReplyLimit { limit } => {
                write!(formatter, "control reply drain exceeded {limit} bytes")
            }
            Self::BlockLimit { limit } => {
                write!(formatter, "control reply drain exceeded {limit} blocks")
            }
            Self::InvalidHeader => formatter.write_str("invalid control frame header"),
            Self::WrongTerminator => {
                formatter.write_str("control frame terminator did not match its header")
            }
            Self::UnownedReply => {
                formatter.write_str("control reply arrived without an admitted request")
            }
            Self::InvalidFence => {
                formatter.write_str("control request fence did not follow a complete action")
            }
            Self::InvalidChallenge => formatter.write_str(
                "control connection identity challenge did not match its pinned endpoint",
            ),
            Self::AttachRejected => formatter.write_str("tmux refused the control attachment"),
            Self::WrongSession => {
                formatter.write_str("control attachment selected another session")
            }
            Self::Disconnected => {
                formatter.write_str("control connection ended before its replies were drained")
            }
            Self::InvalidCommand => {
                formatter.write_str("command cannot be encoded as one control input line")
            }
            Self::CommandLimit { limit } => {
                write!(formatter, "control command exceeded {limit} bytes")
            }
            Self::Deadline => formatter.write_str("control request deadline elapsed"),
            Self::Cancelled => formatter.write_str("control request was cancelled"),
        }
    }
}

impl std::error::Error for ControlFault {}

/// The complete tuple delimiting one tmux control reply block.
///
/// # Examples
///
/// ```
/// use libtmux_core::control::FrameHeader;
///
/// let header = FrameHeader { timestamp: 1, number: 2, flags: 1 };
/// assert_eq!(header.number, 2);
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FrameHeader {
    /// The tmux frame timestamp.
    pub timestamp: u64,
    /// The command number assigned by this connection.
    pub number: u64,
    /// The protocol flags; input commands use one and hooks use zero.
    pub flags: u64,
}

/// Bytes and acknowledgement from one input command block.
///
/// Debug output reports byte counts without printing the command's data.
///
/// # Examples
///
/// ```
/// use libtmux_core::{CreationNonce, control::{Completion, ControlLimits,
///     RequestKind, Tracker}};
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let mut tracker = Tracker::new("$0".parse()?, ControlLimits::default());
/// tracker.feed(b"%begin 1 1 0\n%end 1 1 0\n%session-changed $0 demo\n")?;
/// assert!(matches!(tracker.next_completion(), Some(Completion::Opened)));
/// tracker.register(7, CreationNonce::from_bytes([0x10; 16]), RequestKind::Ordinary)?;
/// tracker.feed(concat!(
///     "%begin 1 2 1\n%3\n%end 1 2 1\n",
///     "%begin 1 3 1\n%end 1 3 1\n",
///     "unknown command: libtmux-control-fence:",
///     "10101010101010101010101010101010\n",
/// ).as_bytes())?;
/// let Some(Completion::Reply { reply, .. }) = tracker.next_completion() else {
///     return Err("reply not drained".into());
/// };
/// let block = reply.blocks().first().ok_or("missing input block")?;
/// assert_eq!(block.output(), b"%3\n");
/// assert!(block.succeeded());
/// assert_eq!(block.header().number, 2);
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Eq, PartialEq)]
pub struct ControlBlock {
    pub(super) header: FrameHeader,
    pub(super) succeeded: bool,
    pub(super) bytes: Vec<u8>,
}

impl ControlBlock {
    /// The complete framing tuple.
    #[must_use]
    pub const fn header(&self) -> FrameHeader {
        self.header
    }

    /// Whether tmux ended this block successfully.
    #[must_use]
    pub const fn succeeded(&self) -> bool {
        self.succeeded
    }

    /// The exact newline-terminated bytes carried by this block.
    #[must_use]
    pub fn output(&self) -> &[u8] {
        &self.bytes
    }
}

impl fmt::Debug for ControlBlock {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ControlBlock")
            .field("header", &self.header)
            .field("succeeded", &self.succeeded)
            .field("byte_len", &self.bytes.len())
            .finish()
    }
}

/// Input-command blocks collected before a request's private drain fence.
///
/// Hook blocks and the private fence are excluded. Nested input commands
/// remain separate blocks; their status is never guessed from a block count.
///
/// # Examples
///
/// ```
/// use libtmux_core::{CreationNonce, control::{Completion, ControlLimits,
///     RequestKind, Tracker}};
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let mut tracker = Tracker::new("$0".parse()?, ControlLimits::default());
/// tracker.feed(b"%begin 1 1 0\n%end 1 1 0\n%session-changed $0 demo\n")?;
/// assert!(matches!(tracker.next_completion(), Some(Completion::Opened)));
/// tracker.register(7, CreationNonce::from_bytes([0x10; 16]), RequestKind::Ordinary)?;
/// tracker.feed(concat!(
///     "%begin 1 2 1\naccepted\n%end 1 2 1\n",
///     "%begin 1 3 0\nhook failed\n%error 1 3 0\n",
///     "%begin 1 4 1\n%end 1 4 1\n",
///     "unknown command: libtmux-control-fence:",
///     "10101010101010101010101010101010\n",
/// ).as_bytes())?;
/// let Some(Completion::Reply { reply, .. }) = tracker.next_completion() else {
///     return Err("reply not drained".into());
/// };
/// assert_eq!(reply.blocks().len(), 1);
/// assert!(reply.blocks()[0].succeeded());
/// assert_eq!(reply.hook_failures(), 1);
/// assert!(!reply.succeeded());
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ControlReply {
    pub(super) blocks: Vec<ControlBlock>,
    pub(super) hook_failures: usize,
}

impl ControlReply {
    /// The number of failed hook blocks drained without retaining their payloads.
    #[must_use]
    pub const fn hook_failures(&self) -> usize {
        self.hook_failures
    }
    /// The acknowledged input blocks, in daemon order.
    #[must_use]
    pub fn blocks(&self) -> &[ControlBlock] {
        &self.blocks
    }

    /// Consume this reply without copying its bounded payload vectors.
    #[must_use]
    pub fn into_blocks(self) -> Vec<ControlBlock> {
        self.blocks
    }

    /// Whether every input and hook block in this drain succeeded.
    #[must_use]
    pub fn succeeded(&self) -> bool {
        !self.blocks.is_empty()
            && self.hook_failures == 0
            && self.blocks.iter().all(ControlBlock::succeeded)
    }
}

/// A notification or an explicit gap in a bounded subscriber queue.
///
/// # Examples
///
/// ```
/// use libtmux_core::control::ControlNotice;
///
/// let gap = ControlNotice::Gap { dropped: 2, included_pause: true };
/// assert!(matches!(gap, ControlNotice::Gap { included_pause: true, .. }));
/// ```
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ControlNotice {
    /// A modelled or unrecognised tmux notification.
    Event(Event),
    /// Notices were discarded without blocking command replies.
    Gap {
        /// The number of discarded notices, saturating at `usize::MAX`.
        dropped: usize,
        /// Whether discarded data included a pause boundary.
        included_pause: bool,
    },
}

impl ControlNotice {
    /// Return the notification or the number of notices lost before it.
    ///
    /// # Errors
    ///
    /// A gap reports whether a missing notice included a pause. The next
    /// event can still be read from the same connection.
    pub fn into_event(self) -> Result<Event, crate::driver::Error> {
        match self {
            Self::Event(event) => Ok(event),
            Self::Gap {
                dropped,
                included_pause,
            } => Err(crate::driver::Error::ControlGap {
                dropped,
                included_pause,
            }),
        }
    }
}

/// The flow-control acknowledgement attached to a typed request.
#[doc(hidden)]
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RequestKind {
    /// No flow-control state is inferred from opaque command output.
    Ordinary,
    /// A successful request pauses this pane.
    Pause(PaneId),
    /// A successful request continues this pane.
    Continue(PaneId),
}

/// A bounded tracker completion consumed promptly by its native driver.
#[doc(hidden)]
#[derive(Debug)]
pub enum Completion {
    /// Both the opening block and requested session notice were verified.
    Opened,
    /// A live caller's complete input reply.
    Reply {
        /// The native driver's request token.
        token: u64,
        /// Input blocks through the verified fence.
        reply: ControlReply,
    },
    /// A cancelled caller's place was drained without retaining its data.
    Drained {
        /// The native driver's request token.
        token: u64,
    },
    /// A live caller cannot receive a verified complete reply.
    Lost {
        /// The native driver's request token.
        token: u64,
        /// The terminal protocol fault.
        fault: ControlFault,
        /// The first complete input block, if it preceded the failure.
        first_block: Option<ControlBlock>,
    },
}

pub(super) fn fence_diagnostic(nonce: CreationNonce) -> Vec<u8> {
    format!(
        "unknown command: libtmux-control-fence:{}\n",
        nonce.encoded()
    )
    .into_bytes()
}

/// Build the hook-free fence following one already-admitted input command.
#[doc(hidden)]
pub fn fence_command(nonce: CreationNonce) -> Command {
    Command::new("run-shell")
        .arg("-C")
        .arg(format!("libtmux-control-fence:{}", nonce.encoded()))
}

#[cfg(test)]
mod challenge_tests;
#[cfg(test)]
mod tests;

/// An observed terminal condition for one pane output stream.
///
/// # Examples
///
/// ```
/// use libtmux_core::control::PaneOutputEnd;
/// assert_eq!(PaneOutputEnd::PaneGone, PaneOutputEnd::PaneGone);
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum PaneOutputEnd {
    /// A checked server-wide listing no longer contains the watched pane.
    PaneGone,
    /// The pane exists but is absent from the control connection's current session.
    PaneOutsideSession,
    /// The control connection ended; this does not establish whether the pane lives.
    ConnectionEnded,
}
