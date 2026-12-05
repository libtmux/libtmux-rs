use super::{Op, OperationKind, Part, Plan, Scope, Step, StepReason};
use crate::CommandSummary;

/// One invocation in an offline plan preview.
///
/// Its operations appear in the order in which the planner would dispatch
/// them. See [`Plan::preview_with`] for a plan with a dependent operation.
///
/// # Examples
///
/// ```
/// use libtmux_core::{
///     PaneId,
///     plan::{InvocationPreview, Plan, Planner, SelectPane, SendKeys, StepReason},
/// };
///
/// let pane = "%1".parse::<PaneId>()?;
/// let mut plan = Plan::new();
/// plan.add(SelectPane::new(pane.clone()));
/// plan.add(SendKeys::new(pane).text("status"));
/// let preview = plan.preview_with(Planner::Folding)?;
/// let invocation: &InvocationPreview = &preview[0];
/// assert_eq!(invocation.step().indices(), &[0, 1]);
/// assert_eq!(invocation.reason(), StepReason::Folded);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InvocationPreview {
    step: Step,
    reason: StepReason,
    operations: Vec<OperationPreview>,
}

impl InvocationPreview {
    pub(super) fn new(plan: &Plan, step: Step, reason: StepReason) -> Self {
        let operations = step
            .indices()
            .iter()
            .map(|&index| OperationPreview::new(index, &plan.steps()[index]))
            .collect();
        Self {
            step,
            reason,
            operations,
        }
    }

    /// The original indices and marking status of this invocation.
    #[must_use]
    pub const fn step(&self) -> &Step {
        &self.step
    }

    /// Why the planner groups these operations together.
    #[must_use]
    pub const fn reason(&self) -> StepReason {
        self.reason
    }

    /// The redacted previews of this invocation's operations.
    #[must_use]
    pub fn operations(&self) -> &[OperationPreview] {
        &self.operations
    }
}

/// An operation's position, command summary and unresolved inputs.
///
/// # Examples
///
/// ```
/// use libtmux_core::plan::{NewSession, OperationPreview, Plan, Planner};
///
/// let mut plan = Plan::new();
/// plan.add(NewSession::new("private-session").command("exec cat"));
/// let preview = plan.preview_with(Planner::Sequential)?;
/// let operation: &OperationPreview = &preview[0].operations()[0];
/// let summary = operation.summary().ok_or("expected a creation command summary")?;
/// assert_eq!(summary.subcommand(), "new-session");
/// assert_eq!(summary.public_argument_count(), 0);
/// assert!(!format!("{operation:?}").contains("private-session"));
/// assert!(!summary.to_string().contains("exec cat"));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OperationPreview {
    index: usize,
    kind: OperationKind,
    summary: Option<CommandSummary>,
    dependencies: Vec<SlotDependency>,
}

impl OperationPreview {
    fn new(index: usize, operation: &Op) -> Self {
        let dependencies = operation
            .slots()
            .into_iter()
            .flatten()
            .map(|slot| SlotDependency {
                source_step: slot.source_step,
                part: slot.part,
                scope: slot.expected_scope,
            })
            .collect();
        Self {
            index,
            kind: operation.kind(),
            summary: operation
                .render(&|_, _| None)
                .map(|command| command.redacted_summary()),
            dependencies,
        }
    }

    /// The operation's zero-based index in the plan.
    #[must_use]
    pub const fn index(&self) -> usize {
        self.index
    }

    /// The operation without any arguments.
    #[must_use]
    pub const fn kind(&self) -> OperationKind {
        self.kind
    }

    /// The redacted command summary, when no unresolved target prevents rendering.
    #[must_use]
    pub const fn summary(&self) -> Option<&CommandSummary> {
        self.summary.as_ref()
    }

    /// The earlier outputs this operation needs, in target order.
    #[must_use]
    pub fn dependencies(&self) -> &[SlotDependency] {
        &self.dependencies
    }
}

/// A reference to part of an earlier operation's creation receipt.
///
/// # Examples
///
/// ```
/// use libtmux_core::{
///     WindowId,
///     plan::{Part, Plan, Planner, Scope, SendKeys, SlotDependency, SplitWindow},
/// };
///
/// let mut plan = Plan::new();
/// let pane = plan.add(SplitWindow::new("@1".parse::<WindowId>()?));
/// plan.add(SendKeys::new(pane).text("status"));
/// let preview = plan.preview_with(Planner::Sequential)?;
/// let send = &preview[1].operations()[0];
/// let dependency: SlotDependency = send.dependencies()[0];
/// assert_eq!(dependency.source_step(), pane.step());
/// assert_eq!((dependency.scope(), dependency.part()), (Scope::Pane, Part::Created));
/// assert!(send.summary().is_none());
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SlotDependency {
    source_step: usize,
    part: Part,
    scope: Scope,
}

impl SlotDependency {
    /// The zero-based index of the operation that supplies the receipt.
    #[must_use]
    pub const fn source_step(self) -> usize {
        self.source_step
    }

    /// Which object the operation needs from that receipt.
    #[must_use]
    pub const fn part(self) -> Part {
        self.part
    }

    /// The type of object the dependency addresses.
    #[must_use]
    pub const fn scope(self) -> Scope {
        self.scope
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        CapturePane, NewSession, NewWindow, PlanValidationErrorKind, Planner, SendKeys, SplitWindow,
    };
    use super::*;

    #[test]
    fn preview_shows_slot_parts_and_grouping_without_operands() {
        let mut plan = Plan::new();
        let session = plan.add(NewSession::new("private-session").command("exec private-command"));
        let window = plan.add(NewWindow::new(session).name("private-window"));
        let pane = plan.add(SplitWindow::new(window).focus());
        plan.add(SendKeys::new(pane).text("private-input"));
        plan.add(CapturePane::new(session.pane()));

        let preview = plan.preview_with(Planner::Marked).unwrap();
        assert_eq!(preview[0].step().indices(), &[0]);
        assert_eq!(
            preview[0].operations()[0].summary().unwrap().subcommand(),
            "new-session"
        );
        assert_eq!(preview[1].step().indices(), &[1]);
        assert_eq!(
            preview[1].operations()[0].dependencies(),
            &[SlotDependency {
                source_step: session.step(),
                part: Part::Created,
                scope: Scope::Session,
            }]
        );
        assert!(preview[1].operations()[0].summary().is_none());
        assert_eq!(preview[2].step().indices(), &[2, 3]);
        assert_eq!(preview[2].reason(), StepReason::MarkedFold);
        assert_eq!(
            preview[2].operations()[1].dependencies()[0].source_step(),
            pane.step()
        );
        assert_eq!(
            preview[3].operations()[0].dependencies(),
            &[SlotDependency {
                source_step: session.step(),
                part: Part::FirstPane,
                scope: Scope::Pane,
            }]
        );
        assert!(!format!("{preview:?}").contains("private-"));
    }

    #[test]
    fn preview_refuses_foreign_slots_before_explaining_invocations() {
        let mut foreign = Plan::new();
        let unrelated = foreign.add(NewSession::new("foreign"));
        let mut plan = Plan::new();
        plan.add(NewSession::new("work"));
        plan.add(NewWindow::new(unrelated));
        assert_eq!(
            plan.preview_with(Planner::Sequential).unwrap_err().kind(),
            PlanValidationErrorKind::SourceProvenanceMismatch
        );
    }
}
