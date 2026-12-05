use super::OperationKind;
use crate::{CreatedPane, CreatedSession, CreatedWindow, TmuxText};

/// How an operation ended.
///
/// # Examples
///
/// ```
/// use libtmux_core::plan::Outcome;
///
/// assert!(Outcome::Complete.is_complete());
/// assert!(!Outcome::Unknown.is_complete());
/// assert!(!Outcome::Skipped.is_complete());
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Outcome {
    /// tmux ran it and accepted it.
    Complete,
    /// tmux ran it and refused it.
    Failed,
    /// tmux never ran it, because something before it in the same invocation
    /// failed and tmux dropped the rest.
    Skipped,
    /// It shared an invocation with a failure and nothing distinguishes it.
    ///
    /// This is not a soft failure, it is the absence of evidence: the merged
    /// result carries one exit status and one stderr whichever member failed.
    /// Re-run with [`super::Planner::Sequential`] to get an answer per operation.
    Unknown,
}

impl Outcome {
    /// Whether tmux is known to have accepted this operation.
    #[must_use]
    pub const fn is_complete(self) -> bool {
        matches!(self, Self::Complete)
    }
}

/// How much a run could tell about each operation's outcome.
///
/// # Examples
///
/// A failed merged invocation cannot establish which operation ran:
///
/// ```
/// use libtmux_core::plan::{
///     Attribution, OperationKind, OperationReport, Outcome,
/// };
///
/// let report = OperationReport::new(
///     0,
///     OperationKind::SendKeys,
///     Outcome::Unknown,
///     Some(Attribution::Merged),
///     None,
/// );
/// assert_eq!(report.attribution(), Some(Attribution::Merged));
/// assert!(!report.outcome().is_complete());
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Attribution {
    /// Each operation had its own exit status.
    PerCommand,
    /// Operations shared an exit status, so a failure is not attributable.
    Merged,
}

/// The typed value one operation produced.
///
/// # Examples
///
/// ```
/// use libtmux_core::{TmuxText, plan::OperationValue};
///
/// let captured =
///     OperationValue::CapturedPane(TmuxText::from(vec![0xff, b'\n']));
/// if let OperationValue::CapturedPane(text) = captured {
///     assert_eq!(text.as_bytes(), &[0xff, b'\n']);
/// }
/// ```
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum OperationValue {
    /// tmux accepted an operation that has no other return value.
    Acknowledged,
    /// A session and the first window and pane it created.
    CreatedSession(CreatedSession),
    /// A window and its first pane.
    CreatedWindow(CreatedWindow),
    /// A pane created by splitting another pane.
    CreatedPane(CreatedPane),
    /// Pane contents, exactly as tmux wrote them.
    CapturedPane(
        /// The viewport bytes, excluding hook output and without UTF-8 conversion.
        TmuxText,
    ),
}

/// What one recorded operation produced, in plan order.
///
/// # Examples
///
/// Inspect a recorded acknowledgement in its original plan position:
///
/// ```
/// use libtmux_core::plan::{
///     Attribution, OperationKind, OperationReport, OperationValue,
///     Outcome,
/// };
///
/// let report = OperationReport::new(
///     0,
///     OperationKind::SendKeys,
///     Outcome::Complete,
///     Some(Attribution::PerCommand),
///     Some(OperationValue::Acknowledged),
/// );
/// assert_eq!(report.index(), 0);
/// assert!(report.outcome().is_complete());
/// assert_eq!(report.value(), Some(&OperationValue::Acknowledged));
/// ```
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OperationReport {
    index: usize,
    kind: OperationKind,
    outcome: Outcome,
    attribution: Option<Attribution>,
    value: Option<OperationValue>,
}

impl OperationReport {
    /// Record the evidence collected for one operation.
    #[must_use]
    pub const fn new(
        index: usize,
        kind: OperationKind,
        outcome: Outcome,
        attribution: Option<Attribution>,
        value: Option<OperationValue>,
    ) -> Self {
        Self {
            index,
            kind,
            outcome,
            attribution,
            value,
        }
    }

    /// The operation's zero-based index in the plan.
    #[must_use]
    pub const fn index(&self) -> usize {
        self.index
    }

    /// Which recorded operation this report describes.
    #[must_use]
    pub const fn kind(&self) -> OperationKind {
        self.kind
    }

    /// How the operation ended.
    #[must_use]
    pub const fn outcome(&self) -> Outcome {
        self.outcome
    }

    /// How directly the dispatch evidence applies to this operation.
    ///
    /// `None` means the plan stopped before this operation's invocation.
    #[must_use]
    pub const fn attribution(&self) -> Option<Attribution> {
        self.attribution
    }

    /// The operation's typed value, when the run established one.
    #[must_use]
    pub const fn value(&self) -> Option<&OperationValue> {
        self.value.as_ref()
    }
}
