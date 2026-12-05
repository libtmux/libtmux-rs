use super::{OperationKind, PaneSlot, Part, Plan, ProducerIdentity, SessionSlot, Slot, WindowSlot};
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
/// use libtmux_core::plan::{Attribution, OperationKind, OperationReport, Outcome};
///
/// let report = OperationReport::new(0, OperationKind::SendKeys, Outcome::Unknown,
///     Some(Attribution::Merged), None);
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
/// let captured = OperationValue::CapturedPane(TmuxText::from(vec![0xff, b'\n']));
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
/// use libtmux_core::plan::{Attribution, OperationKind, OperationReport, OperationValue, Outcome};
///
/// let report = OperationReport::new(0, OperationKind::SendKeys, Outcome::Complete,
///     Some(Attribution::PerCommand), Some(OperationValue::Acknowledged));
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
    producer: Option<ProducerIdentity>,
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
            producer: None,
        }
    }

    /// Record a driver's evidence with the identity of the producing operation.
    ///
    /// # Panics
    ///
    /// Panics when the operation index is outside the plan.
    #[doc(hidden)]
    #[must_use]
    pub fn for_plan(
        plan: &Plan,
        index: usize,
        outcome: Outcome,
        attribution: Option<Attribution>,
        value: Option<OperationValue>,
    ) -> Self {
        let mut report = Self::new(
            index,
            plan.steps()[index].kind(),
            outcome,
            attribution,
            value,
        );
        report.producer = plan.producers[index];
        report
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

/// The operation reports available from either native driver.
///
/// A successful or partially successful run supplies all reports. An
/// interrupted run supplies the recorded prefix. Look up verified creation
/// receipts through the slots returned by [`Plan::add`].
///
/// # Examples
///
/// A manually assembled report can carry a decoded receipt. A slot lookup
/// requires the producer evidence supplied by the native plan run.
///
/// ```
/// use libtmux_core::plan::{
///     Attribution, NewSession, OperationKind, OperationReport, OperationValue,
///     Outcome, Plan, PlanReport,
/// };
/// use std::path::Path;
///
/// let mut plan = Plan::new();
/// let session = plan.add(NewSession::new("work"));
/// let receipt = libtmux_core::NewSession::new("work")
///     .decode(Path::new("/example/socket"), b"123 456 %7 $8 @9\n")?;
/// let operations = [OperationReport::new(
///     session.step(), OperationKind::NewSession, Outcome::Complete,
///     Some(Attribution::PerCommand), Some(OperationValue::CreatedSession(receipt)),
/// )];
/// let report = PlanReport::new(&operations);
/// assert!(report.operations()[session.step()].outcome().is_complete());
/// assert!(report.created(session).is_none());
/// # Ok::<(), libtmux_core::Error>(())
/// ```
#[derive(Clone, Copy, Debug)]
pub struct PlanReport<'a> {
    operations: &'a [OperationReport],
}

impl<'a> PlanReport<'a> {
    /// Borrow reports in their original plan order, starting at index zero.
    #[must_use]
    pub const fn new(operations: &'a [OperationReport]) -> Self {
        Self { operations }
    }

    /// All available reports in recording order.
    #[must_use]
    pub const fn operations(&self) -> &'a [OperationReport] {
        self.operations
    }

    /// The typed creation receipt for a slot returned by [`Plan::add`].
    ///
    /// An absent, skipped or foreign creation returns `None`. A slot for the
    /// first window or pane of a larger receipt also returns `None`. Read
    /// that object's identity from the original creation receipt.
    #[must_use]
    pub fn created<T: SlotReceipt>(&self, slot: Slot<T>) -> Option<&'a T::Receipt> {
        let report = self.operations.get(slot.step())?;
        if report.index != slot.step()
            || report.outcome == Outcome::Skipped
            || slot.part != Part::Created
            || !report.producer?.matches(slot.producer)
        {
            return None;
        }
        T::receipt(report.value()?)
    }
}

mod sealed {
    pub trait Sealed {}
    impl Sealed for super::SessionSlot {}
    impl Sealed for super::WindowSlot {}
    impl Sealed for super::PaneSlot {}
}

/// The verified creation receipt associated with a plan slot's type.
///
/// # Examples
///
/// Use this bound to forward a typed lookup for any creation slot.
///
/// ```
/// use libtmux_core::{
///     CreatedSession,
///     plan::{NewSession, Plan, PlanReport, Slot, SlotReceipt},
/// };
///
/// fn receipt<'a, T: SlotReceipt>(report: PlanReport<'a>, slot: Slot<T>) -> Option<&'a T::Receipt> {
///     report.created(slot)
/// }
///
/// let mut plan = Plan::new();
/// let session = plan.add(NewSession::new("work"));
/// let recorded_prefix = PlanReport::new(&[]);
/// let created: Option<&CreatedSession> = receipt(recorded_prefix, session);
/// assert!(created.is_none());
/// ```
pub trait SlotReceipt: sealed::Sealed {
    /// The session, window or pane receipt recorded for that creation.
    type Receipt;

    #[doc(hidden)]
    fn receipt(value: &OperationValue) -> Option<&Self::Receipt>;
}

impl SlotReceipt for SessionSlot {
    type Receipt = CreatedSession;

    fn receipt(value: &OperationValue) -> Option<&Self::Receipt> {
        match value {
            OperationValue::CreatedSession(receipt) => Some(receipt),
            _ => None,
        }
    }
}

impl SlotReceipt for WindowSlot {
    type Receipt = CreatedWindow;

    fn receipt(value: &OperationValue) -> Option<&Self::Receipt> {
        match value {
            OperationValue::CreatedWindow(receipt) => Some(receipt),
            _ => None,
        }
    }
}

impl SlotReceipt for PaneSlot {
    type Receipt = CreatedPane;

    fn receipt(value: &OperationValue) -> Option<&Self::Receipt> {
        match value {
            OperationValue::CreatedPane(receipt) => Some(receipt),
            _ => None,
        }
    }
}
