//! Deciding how many tmux invocations a plan costs.
//!
//! A planner is policy and nothing else: it reads recorded operations and
//! returns the groups they dispatch in. Changing the planner changes the
//! number of processes, never the result, which is what makes the choice
//! measurable rather than a matter of taste.

use std::collections::BTreeSet;

use super::{Op, Plan};

/// One tmux invocation: the operations it carries, in order.
///
/// # Examples
///
/// ```
/// use libtmux_core::WindowId;
/// use libtmux_core::plan::{Plan, Planner, SendKeys, SplitWindow};
///
/// let mut plan = Plan::new();
/// let pane = plan.add(SplitWindow::new("@0".parse::<WindowId>()?).focus());
/// plan.add(SendKeys::new(pane).text("cargo test").enter());
/// let steps = Planner::Marked.steps(&plan);
/// assert_eq!(steps.len(), 2);
/// assert_eq!(steps[0].indices(), &[0]);
/// assert_eq!(steps[1].indices(), &[1]);
/// # Ok::<(), libtmux_core::IdParseError>(())
/// ```
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Step {
    indices: Vec<usize>,
}

impl Step {
    /// The plan indices this invocation runs, in order.
    #[must_use]
    pub fn indices(&self) -> &[usize] {
        &self.indices
    }

    /// Whether this invocation uses the daemon's pane mark.
    ///
    /// Current planners address created panes by their receipts and return `false`.
    #[must_use]
    pub const fn is_marked(&self) -> bool {
        false
    }

    /// How many operations share this invocation.
    #[must_use]
    pub fn len(&self) -> usize {
        self.indices.len()
    }

    /// Whether this invocation carries no operations, which a planner never
    /// produces.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }

    /// Why this invocation is separate from the one before it.
    #[must_use]
    pub fn reason(&self, plan: &Plan) -> StepReason {
        if self.indices.len() > 1 {
            return StepReason::Folded;
        }
        let Some(op) = self
            .indices
            .first()
            .and_then(|index| plan.steps().get(*index))
        else {
            return StepReason::Alone;
        };
        if op.effects().creates.is_some() {
            StepReason::CreatesId
        } else if op.effects().reads_output {
            StepReason::ReadsOutput
        } else {
            StepReason::Alone
        }
    }
}

/// Why a [`Step`] is its own tmux invocation.
///
/// The answer a caller wants from [`Planner::explain`] is usually "why is this
/// not cheaper", so the reasons name the obstacle rather than the outcome.
///
/// # Examples
///
/// ```
/// use libtmux_core::PaneId;
/// use libtmux_core::plan::{CapturePane, Plan, Planner, StepReason};
///
/// let mut plan = Plan::new();
/// plan.add(CapturePane::new("%0".parse::<PaneId>()?));
/// let explanation = Planner::Folding.explain(&plan);
/// assert_eq!(explanation[0].1, StepReason::ReadsOutput);
/// # Ok::<(), libtmux_core::IdParseError>(())
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum StepReason {
    /// The historical reason for grouping a creation through the pane mark.
    MarkedFold,
    /// Several operations sharing one invocation.
    Folded,
    /// Alone because it prints an id a later operation needs.
    CreatesId,
    /// Alone because its output is its answer, and a shared invocation returns
    /// one merged stdout with no per-command boundary.
    ReadsOutput,
    /// Alone because it had nothing to share with.
    Alone,
}

/// How a plan is grouped into tmux invocations.
///
/// # Examples
///
/// ```
/// use libtmux_core::plan::{Plan, Planner, SendKeys, SplitWindow};
/// use libtmux_core::WindowId;
///
/// let window: WindowId = "@1".parse()?;
/// let mut plan = Plan::new();
/// let pane = plan.add(SplitWindow::new(window).focus());
/// plan.add(SendKeys::new(pane).text("vim").enter());
/// plan.add(SendKeys::new(pane).text(":e .").enter());
///
/// // Group the two inputs after the invocation that returns the pane ID.
/// assert_eq!(Planner::Sequential.steps(&plan).len(), 3);
/// assert_eq!(Planner::Folding.steps(&plan).len(), 2);
/// assert_eq!(Planner::Marked.steps(&plan), Planner::Folding.steps(&plan));
/// # Ok::<(), libtmux_core::IdParseError>(())
/// ```
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[non_exhaustive]
pub enum Planner {
    /// One tmux invocation per operation.
    ///
    /// The most processes and the most evidence: every operation has its own
    /// exit status, so a failure names itself.
    #[default]
    Sequential,
    /// Share one invocation between neighbouring operations that can.
    Folding,
    /// Retain the historical planner name and group commands like [`Self::Folding`].
    ///
    /// A creation supplies its pane ID before dependent operations dispatch.
    /// The operator keeps control of the daemon's pane mark.
    Marked,
}

impl Planner {
    /// Group a plan into the invocations it will dispatch as.
    #[must_use]
    pub fn steps(&self, plan: &Plan) -> Vec<Step> {
        self.steps_bounded(plan, &BTreeSet::new())
    }

    /// Group a plan, but never share an invocation across a boundary.
    ///
    /// A boundary is an index after which the caller must do something itself
    /// -- wait for a pane to be ready, run a hook -- so no group may span it.
    /// Splitting only ever breaks a group into contiguous runs, so it changes
    /// the number of invocations and not the result.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::collections::BTreeSet;
    /// use libtmux_core::plan::{Plan, Planner, SendKeys};
    /// use libtmux_core::PaneId;
    ///
    /// let pane: PaneId = "%1".parse()?;
    /// let mut plan = Plan::new();
    /// plan.add(SendKeys::new(pane.clone()).text("one").enter());
    /// plan.add(SendKeys::new(pane).text("two").enter());
    ///
    /// assert_eq!(Planner::Folding.steps(&plan).len(), 1);
    /// let after_first = BTreeSet::from([0]);
    /// assert_eq!(Planner::Folding.steps_bounded(&plan, &after_first).len(), 2);
    /// # Ok::<(), libtmux_core::IdParseError>(())
    /// ```
    #[must_use]
    pub fn steps_bounded(&self, plan: &Plan, boundaries: &BTreeSet<usize>) -> Vec<Step> {
        let grouped = match self {
            Self::Sequential => (0..plan.len()).map(Step::single).collect(),
            Self::Folding | Self::Marked => fold(plan.steps()),
        };

        grouped
            .into_iter()
            .flat_map(|step| split_at_boundaries(step, boundaries))
            .collect()
    }

    /// Group a plan and say why each invocation is separate.
    ///
    /// # Examples
    ///
    /// ```
    /// use libtmux_core::plan::{CapturePane, Plan, Planner, StepReason};
    /// use libtmux_core::PaneId;
    ///
    /// let pane: PaneId = "%1".parse()?;
    /// let mut plan = Plan::new();
    /// plan.add(CapturePane::new(pane));
    ///
    /// let explained = Planner::Folding.explain(&plan);
    /// assert_eq!(explained[0].1, StepReason::ReadsOutput);
    /// # Ok::<(), libtmux_core::IdParseError>(())
    /// ```
    #[must_use]
    pub fn explain(&self, plan: &Plan) -> Vec<(Step, StepReason)> {
        self.steps(plan)
            .into_iter()
            .map(|step| {
                let reason = step.reason(plan);
                (step, reason)
            })
            .collect()
    }
}

/// Group neighbouring operations that may share an invocation.
fn fold(ops: &[Op]) -> Vec<Step> {
    let mut steps = Vec::new();
    let mut index = 0;
    while index < ops.len() {
        if ops[index].is_chainable() {
            let mut cursor = index;
            while cursor < ops.len() && ops[cursor].is_chainable() {
                cursor += 1;
            }
            steps.push(Step {
                indices: (index..cursor).collect(),
            });
            index = cursor;
        } else {
            steps.push(Step {
                indices: vec![index],
            });
            index += 1;
        }
    }
    steps
}

/// Break a group wherever a boundary falls inside it.
fn split_at_boundaries(step: Step, boundaries: &BTreeSet<usize>) -> Vec<Step> {
    if step.indices.len() < 2 {
        return vec![step];
    }
    let cuts: Vec<usize> = (0..step.indices.len() - 1)
        .filter(|position| boundaries.contains(&step.indices[*position]))
        .map(|position| position + 1)
        .collect();
    if cuts.is_empty() {
        return vec![step];
    }

    let mut runs = Vec::new();
    let mut start = 0;
    for cut in cuts.into_iter().chain(std::iter::once(step.indices.len())) {
        runs.push(Step {
            indices: step.indices[start..cut].to_vec(),
        });
        start = cut;
    }
    runs
}

impl Step {
    /// One invocation carrying one operation.
    #[doc(hidden)]
    #[must_use]
    pub fn single(index: usize) -> Self {
        Self {
            indices: vec![index],
        }
    }
}
