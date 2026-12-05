use crate::{TmuxText, driver::Error};

use super::{ControlBlock, ControlReply};

/// The outcome of one command sent over control mode.
///
/// Input blocks retain their exact bytes and framing numbers. Hook payloads
/// and the private drain fence are excluded; a failed hook still makes the
/// aggregate unsuccessful.
///
/// # Examples
///
/// ```
/// use libtmux_core::control::BlockResult;
/// # use libtmux_core::{CreationNonce, control::{Completion, ControlLimits, RequestKind, Tracker}};
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let mut tracker = Tracker::new("$0".parse()?, ControlLimits::default());
/// # tracker.feed(b"%begin 1 1 0\n%end 1 1 0\n%session-changed $0 work\n")?;
/// # assert!(matches!(tracker.next_completion(), Some(Completion::Opened)));
/// # tracker.register(7, CreationNonce::from_bytes([0xab; 16]), RequestKind::Ordinary)?;
/// # tracker.feed(concat!(
/// #     "%begin 1 2 1\neditor\nbuild\n%end 1 2 1\n",
/// #     "%begin 1 3 1\n%end 1 3 1\n",
/// #     "unknown command: libtmux-control-fence:abababababababababababababababab\n",
/// # ).as_bytes())?;
/// # let Some(Completion::Reply { reply, .. }) = tracker.next_completion() else {
/// #     return Err("missing list-windows reply".into());
/// # };
///
/// let windows = BlockResult::from(reply);
/// if let Some(error) = windows.refusal_for("list-windows") {
///     return Err(error.into());
/// }
/// assert_eq!(windows.output().len(), 2);
/// assert_eq!(windows.output()[1].as_bytes(), b"build");
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Eq, PartialEq)]
pub struct BlockResult {
    number: u64,
    succeeded: bool,
    output: Vec<TmuxText>,
    sensitive_input: bool,
    blocks: Vec<ControlBlock>,
    hook_failures: usize,
}

impl BlockResult {
    /// Mark the request's diagnostics as sensitive for driver adapters.
    #[doc(hidden)]
    #[must_use]
    pub const fn with_sensitive_input(mut self, sensitive: bool) -> Self {
        self.sensitive_input = sensitive;
        self
    }

    /// The exact input blocks, excluding hook blocks and the private drain fence.
    #[must_use]
    pub fn blocks(&self) -> &[ControlBlock] {
        &self.blocks
    }

    /// Recognise a single failed creation input using tmux's exact duplicate diagnostic.
    #[doc(hidden)]
    #[must_use]
    pub fn is_duplicate_session_refusal(&self) -> bool {
        let [block] = self.blocks() else {
            return false;
        };
        !block.succeeded()
            && self.hook_failures() == 0
            && crate::reply::duplicate_session_diagnostic(block.output())
    }

    /// The number of failed hook blocks, with their payloads withheld.
    #[must_use]
    pub const fn hook_failures(&self) -> usize {
        self.hook_failures
    }
    /// Return the block number tmux assigned.
    ///
    /// tmux assigns this, and correlation uses it rather than counting
    /// commands: a command that fails early can leave a caller waiting
    /// forever for a block tmux will never send.
    #[must_use]
    pub const fn number(&self) -> u64 {
        self.number
    }

    /// Report whether tmux closed the block with `%end` rather than `%error`.
    #[must_use]
    pub const fn succeeded(&self) -> bool {
        self.succeeded
    }

    /// Return the lines tmux printed inside the block.
    #[must_use]
    pub fn output(&self) -> &[TmuxText] {
        &self.output
    }

    /// Classify an error block as a refusal for a named operation.
    ///
    /// Use a fixed operation name without targets or argument values. Output
    /// is withheld when the command carried sensitive input.
    ///
    /// Returns `None` when tmux closed the block successfully.
    #[must_use]
    pub fn refusal_for(&self, operation: &'static str) -> Option<Error> {
        if self.succeeded {
            return None;
        }

        let bytes = self
            .blocks
            .iter()
            .find(|block| !block.succeeded())
            .map_or(&[][..], |block| block.output());
        let classified = Error::refused(
            operation,
            None,
            String::from_utf8_lossy(bytes).into_owned(),
            None,
        );
        Some(
            if self.sensitive_input && !matches!(&classified, Error::ServerGone { .. }) {
                Error::refused_withheld(operation, None)
            } else {
                classified
            },
        )
    }

    /// Return the complete reply or its classified refusal.
    ///
    /// # Errors
    ///
    /// Reports a failed input or hook block with sensitive diagnostics withheld.
    #[doc(hidden)]
    pub fn require_success(self, operation: &'static str) -> Result<Self, Error> {
        match self.refusal_for(operation) {
            Some(error) => Err(error),
            None => Ok(self),
        }
    }
}

impl std::fmt::Debug for BlockResult {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("BlockResult")
            .field("number", &self.number)
            .field("succeeded", &self.succeeded)
            .field("line_count", &self.output.len())
            .field("block_count", &self.blocks.len())
            .field("hook_failures", &self.hook_failures)
            .finish_non_exhaustive()
    }
}

impl From<ControlReply> for BlockResult {
    fn from(reply: ControlReply) -> Self {
        let mut output = Vec::new();
        for block in reply.blocks() {
            if let Some(bytes) = block.output().strip_suffix(b"\n") {
                output.extend(bytes.split(|byte| *byte == b'\n').map(TmuxText::from_bytes));
            }
        }
        Self {
            number: reply
                .blocks()
                .last()
                .map_or(0, |block| block.header().number),
            succeeded: reply.succeeded(),
            sensitive_input: false,
            output,
            hook_failures: reply.hook_failures(),
            blocks: reply.into_blocks(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CreationNonce;
    use crate::control::{Completion, ControlLimits, RequestKind, Tracker};

    fn reply(wire: &[u8]) -> BlockResult {
        let mut tracker = Tracker::new("$0".parse().unwrap(), ControlLimits::default());
        tracker
            .feed(b"%begin 1 1 0\n%end 1 1 0\n%session-changed $0 fixture\n")
            .unwrap();
        assert!(matches!(
            tracker.next_completion(),
            Some(Completion::Opened)
        ));
        tracker
            .register(
                1,
                CreationNonce::from_bytes([0xab; 16]),
                RequestKind::Ordinary,
            )
            .unwrap();
        tracker.feed(wire).unwrap();
        tracker.feed(b"%begin 1 99 1\n%end 1 99 1\nunknown command: libtmux-control-fence:abababababababababababababababab\n").unwrap();
        match tracker.next_completion().unwrap() {
            Completion::Reply { reply, .. } => BlockResult::from(reply),
            other => panic!("unexpected completion: {other:?}"),
        }
    }
    #[test]
    fn exact_input_blocks_exclude_hooks_and_debug_withholds_payloads() {
        let block = reply(b"%begin 1 2 1\nfirst\n%end 1 2 1\n%begin 1 3 0\nprivate-hook\n%end 1 3 0\n%begin 1 4 1\nlast\n%end 1 4 1\n");
        assert!(block.succeeded());
        assert_eq!(block.blocks().len(), 2);
        assert_eq!(block.blocks()[0].output(), b"first\n");
        assert_eq!(block.blocks()[1].output(), b"last\n");
        assert_eq!(
            block.output(),
            &[TmuxText::from("first"), TmuxText::from("last")]
        );
        assert!(!format!("{block:?}").contains("first"));
        assert!(!format!("{block:?}").contains("private-hook"));
    }

    #[test]
    fn a_failed_input_block_never_becomes_a_successful_aggregate() {
        let block = reply(
            b"%begin 1 2 1\nrefused\n%error 1 2 1\n%begin 1 3 1\naccepted later\n%end 1 3 1\n",
        );
        assert!(!block.succeeded());
        assert!(!block.blocks()[0].succeeded());
        assert!(block.blocks()[1].succeeded());
    }

    #[test]
    fn hook_failures_keep_input_numbers_and_exact_text_bytes() {
        let block = reply(b"%begin 1 2 1\n\xff\n\n%end 1 2 1\n%begin 1 3 0\nprivate-hook\n%error 1 3 0\n%begin 1 4 1\nlast\n%end 1 4 1\n");
        assert_eq!(block.number(), 4);
        assert_eq!(block.hook_failures(), 1);
        assert!(!block.succeeded());
        assert_eq!(block.blocks().len(), 2);
        assert_eq!(
            block.output(),
            &[
                TmuxText::from_bytes([0xff]),
                TmuxText::from(""),
                TmuxText::from("last")
            ]
        );
        let refusal = block.refusal_for("new-window").unwrap();
        assert!(!format!("{refusal:?}").contains("private-hook"));
        assert!(!format!("{block:?}").contains("private-hook"));
    }

    #[test]
    fn sensitive_refusals_withhold_diagnostics_without_hiding_failed_status() {
        let block = reply(b"%begin 1 2 1\nbad value: private-value\n%error 1 2 1\n")
            .with_sensitive_input(true);
        assert!(!block.succeeded());
        let refusal = block.refusal_for("set-option").unwrap();
        assert!(!format!("{refusal}").contains("private-value"));
        assert!(!format!("{refusal:?}").contains("private-value"));
        assert_eq!(block.blocks()[0].output(), b"bad value: private-value\n");
    }
}
