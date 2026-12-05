//! Running a plan, and saying honestly how each operation ended.
//!
//! What a run can claim depends on how it dispatched. One invocation per
//! operation gives one exit status per operation. A shared invocation gives
//! one exit status for the group, and tmux runs a shared group up to the first
//! failure and drops the rest -- so a failed group says *that* something
//! failed and never *which*. This module reports that difference rather than
//! guessing past it.

use std::collections::HashMap;
use std::ffi::OsString;
use std::fmt;
use std::str::FromStr as _;

use super::{
    Attribution, Op, OperationReport, OperationValue, Outcome, Part, Plan, PlanReport, Scope, Step,
};
use super::{Planner, layouts};
#[cfg(feature = "control-mode")]
use crate::control::ControlSender;
use crate::error::ListingDecodeError;
use crate::formats::FormatCodecError;
use crate::{
    Command, CommandChain, CreatedSession, CreationReceipt, Error, IdParseError, PaneId, Server,
    SessionId, TmuxText, WindowId,
};

/// What one dispatched invocation produced.
///
/// # Examples
///
/// ```no_run
/// use libtmux_tokio::{Error, plan::{Attribution, StepOutcome}};
///
/// # fn example(step: &StepOutcome) -> Result<(), Error> {
/// if let Some(error) = step.refusal() {
///     return Err(error);
/// }
/// if step.attribution() == Attribution::Merged {
///     println!("{} operations share this evidence", step.outcomes().len());
/// }
/// # Ok(())
/// # }
/// ```
#[derive(Clone)]
pub struct StepOutcome {
    step: Step,
    outcomes: Vec<Outcome>,
    attribution: Attribution,
    command: &'static str,
    sensitive_input: bool,
    creation: Option<CreationReceipt>,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

impl fmt::Debug for StepOutcome {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("StepOutcome")
            .field("step", &self.step)
            .field("outcomes", &self.outcomes)
            .field("attribution", &self.attribution)
            .field("command", &self.command)
            .field("creation", &self.creation)
            .field("sensitive_input", &self.sensitive_input)
            .field("stdout_len", &self.stdout.len())
            .field("stderr_len", &self.stderr.len())
            .finish()
    }
}

impl StepOutcome {
    fn created_session(
        index: usize,
        receipt: CreatedSession,
        bound: &mut HashMap<(usize, Part), OsString>,
    ) -> Self {
        bound.insert((index, Part::Created), receipt.session().as_ref().into());
        bound.insert((index, Part::FirstWindow), receipt.window().as_ref().into());
        bound.insert(
            (index, Part::FirstPane),
            receipt.pane().id().as_ref().into(),
        );
        Self {
            step: Step::single(index),
            command: "new-session",
            outcomes: vec![Outcome::Complete],
            attribution: Attribution::PerCommand,
            creation: Some(receipt.into()),
            sensitive_input: false,
            stdout: Vec::new(),
            stderr: Vec::new(),
        }
    }

    /// The invocation this describes.
    #[must_use]
    pub const fn step(&self) -> &Step {
        &self.step
    }

    /// One outcome per operation in the invocation, in order.
    #[must_use]
    pub fn outcomes(&self) -> &[Outcome] {
        &self.outcomes
    }

    /// Whether the outcomes are per-operation evidence or a shared verdict.
    #[must_use]
    pub const fn attribution(&self) -> Attribution {
        self.attribution
    }

    /// The invocation's stdout, or the isolated viewport for a pane capture.
    #[must_use]
    pub fn stdout(&self) -> &[u8] {
        &self.stdout
    }

    /// The invocation's stderr, exactly as tmux wrote it.
    #[must_use]
    pub fn stderr(&self) -> &[u8] {
        &self.stderr
    }

    /// Whether any command in this invocation carried a sensitive argument.
    #[must_use]
    pub const fn has_sensitive_input(&self) -> bool {
        self.sensitive_input
    }

    /// Why tmux refused this invocation, in the crate's error vocabulary.
    ///
    /// A refusal is data rather than an error here, because a plan may expect
    /// one. Diagnostic variants describe the collected text; they do not prove
    /// that an operation never ran. Typed session creation instead carries its
    /// verified receipt or unknown effect through the plan error. A sensitive
    /// invocation reports [`Error::CommandFailed`] and withholds tmux output.
    ///
    /// `None` when the invocation succeeded.
    #[must_use]
    pub fn refusal(&self) -> Option<Error> {
        if self.outcomes.iter().copied().all(Outcome::is_complete) {
            return None;
        }

        Some(if self.sensitive_input {
            Error::refused_withheld(self.command, None)
        } else {
            Error::refused(
                self.command,
                None,
                String::from_utf8_lossy(&self.stderr).into_owned(),
                None,
            )
        })
    }
}

/// What running a plan produced.
///
/// # Examples
///
/// ```no_run
/// use libtmux_tokio::{Error, Server, plan::{NewSession, NewWindow, Plan, Planner}};
///
/// # async fn example(server: &Server) -> Result<(), Error> {
/// let mut plan = Plan::new();
/// let session = plan.add(NewSession::new("batch"));
/// let window = plan.add(NewWindow::new(session).name("results"));
/// match server.run_plan(&plan, Planner::Sequential).await {
///     Ok(result) => {
///         if let Some(receipt) = result.report().created(window) {
///             println!("Created window {}", receipt.window());
///         }
///         Ok(())
///     }
///     Err(error) => {
///         let Some(receipt) = error.plan_report().and_then(|report| report.created(session)) else {
///             return Err(error);
///         };
///         let cleanup = server.kill_created_session(receipt).await;
///         Error::after_cleanup(Err(error), cleanup)
///     }
/// }
/// # }
/// ```
#[derive(Clone)]
pub struct PlanResult {
    operations: Vec<OperationReport>,
    steps: Vec<StepOutcome>,
    bound: HashMap<(usize, Part), OsString>,
    dispatches: usize,
}

impl fmt::Debug for PlanResult {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PlanResult")
            .field("operations", &self.operations)
            .field("steps", &self.steps)
            .field("binding_count", &self.bound.len())
            .field("dispatches", &self.dispatches)
            .finish()
    }
}

impl PlanResult {
    /// View operation evidence and look up receipts through the plan's original slots.
    #[must_use]
    pub fn report(&self) -> PlanReport<'_> {
        PlanReport::new(self.operations())
    }

    /// One report per recorded operation, in plan order.
    #[must_use]
    pub fn operations(&self) -> &[OperationReport] {
        &self.operations
    }

    /// What each dispatched invocation produced.
    #[must_use]
    pub fn steps(&self) -> &[StepOutcome] {
        &self.steps
    }

    /// How many invocations dispatched the recorded plan operations.
    ///
    /// The planner changes this count. Metadata and preflight probes are excluded.
    #[must_use]
    pub const fn dispatches(&self) -> usize {
        self.dispatches
    }

    /// Whether every operation is known to have succeeded.
    ///
    /// An [`Outcome::Unknown`] is not success: it is the absence of evidence,
    /// so this is false while any remains.
    #[must_use]
    pub fn is_complete(&self) -> bool {
        self.operations
            .iter()
            .all(|report| report.outcome().is_complete())
    }

    /// The concrete id a creating operation produced, if it bound one.
    ///
    /// Use [`Self::report`] for a typed receipt from the original slot.
    #[must_use]
    pub fn created(&self, step: usize) -> Option<&OsString> {
        self.bound.get(&(step, Part::Created))
    }
}

struct Progress<'a> {
    plan: &'a Plan,
    outcomes: Vec<Outcome>,
    reported: Vec<StepOutcome>,
    bound: HashMap<(usize, Part), OsString>,
    effect_seen: bool,
}

impl<'a> Progress<'a> {
    fn new(plan: &'a Plan, dispatch_capacity: usize) -> Self {
        Self {
            plan,
            outcomes: vec![Outcome::Skipped; plan.len()],
            reported: Vec::with_capacity(dispatch_capacity),
            bound: HashMap::new(),
            effect_seen: false,
        }
    }

    fn record_session(&mut self, index: usize, receipt: CreatedSession) {
        self.reported.push(StepOutcome::created_session(
            index,
            receipt,
            &mut self.bound,
        ));
        self.outcomes[index] = Outcome::Complete;
        self.effect_seen = true;
    }

    fn interrupted(&self, error: Error) -> Error {
        let source = if self.effect_seen {
            error.after_effect("plan")
        } else {
            error
        };
        let Some(&last) = self
            .reported
            .last()
            .and_then(|step| step.step.indices().last())
        else {
            return source;
        };
        // The planner dispatches contiguous operations in recording order.
        let completed = operation_reports(self.plan, &self.outcomes[..=last], &self.reported);
        Error::from_plan_interrupted(completed.into_boxed_slice(), Box::new(source))
    }

    fn finish(self) -> PlanResult {
        let operations = operation_reports(self.plan, &self.outcomes, &self.reported);
        PlanResult {
            operations,
            dispatches: self.reported.len(),
            steps: self.reported,
            bound: self.bound,
        }
    }
}

struct Execution<'a>(&'a Plan);

impl std::ops::Deref for Execution<'_> {
    type Target = Plan;

    fn deref(&self) -> &Plan {
        self.0
    }
}

impl Server {
    /// Execute a shared plan using the selected grouping strategy.
    ///
    /// # Errors
    ///
    /// Returns a validation, transport or pane observation error, including a
    /// failed capture hook. After an earlier step completes,
    /// [`Error::PlanInterrupted`] retains its typed results and replay evidence.
    ///
    /// # Cancel safety
    ///
    /// Dropping the future discards the report. Earlier mutations remain
    /// applied, and tmux may still finish the current invocation.
    pub async fn run_plan(&self, plan: &Plan, planner: Planner) -> Result<PlanResult, Error> {
        Execution(plan).run(self, planner).await
    }
}

#[cfg(feature = "control-mode")]
impl ControlSender {
    /// Execute each plan operation against the attached daemon.
    ///
    /// Commands that wait or print ambiguous payloads use a separate native client.
    /// Each operation retains its own outcome.
    ///
    /// # Errors
    ///
    /// Returns an error for an unsupported operation, a lost connection or a
    /// failed pane observation.
    /// [`Error::PlanInterrupted`] retains results for earlier completed steps.
    ///
    /// # Cancel safety
    ///
    /// Dropping the future discards its report. Earlier mutations remain
    /// applied. The driver drains a submitted control request or closes its
    /// connection before assigning a reply to another caller.
    pub async fn run_plan(&self, plan: &Plan) -> Result<PlanResult, Error> {
        Execution(plan).run_over_control_mode(self).await
    }
}

impl Execution<'_> {
    /// Run this plan, grouping it with `planner`.
    ///
    /// The result does not depend on the planner; the number of tmux
    /// invocations, and how precisely a failure can be attributed, do.
    ///
    /// # Errors
    ///
    /// Returns an error when tmux cannot be reached, a process cannot be
    /// captured, a slot dependency is invalid, or a creating operation does
    /// not return valid IDs, or a layout is invalid. Validation happens before
    /// the first recorded command. Version-sensitive layouts may query metadata. A
    /// command tmux *refuses* is reported through the returned [`PlanResult`].
    /// Typed creation and capture failures instead return errors.
    ///
    /// # Cancel safety
    ///
    /// The effect can be partial: steps already dispatched stay done, and the
    /// [`PlanResult`] naming them, with the ids of what they created, is lost
    /// with the future. A retry runs the whole plan again.
    async fn run(&self, server: &Server, planner: Planner) -> Result<PlanResult, Error> {
        self.validate()
            .map_err(|source| Error::InvalidPlan { source })?;
        self.validate_option_scopes()?;
        self.validate_layouts(server).await?;
        let mut server = server.clone();
        let steps = planner.steps(self);
        let mut progress = Progress::new(self.0, steps.len());

        for step in steps {
            if let [index] = step.indices() {
                if let Op::NewSession(request) = &self.steps()[*index] {
                    let receipt = server
                        .create_session_receipt(request.clone())
                        .await
                        .map_err(|error| progress.interrupted(error))?;
                    let generation = receipt.generation();
                    progress.record_session(*index, receipt);
                    server = server
                        .bound_to(generation)
                        .map_err(|error| progress.interrupted(error))?;
                    continue;
                }
            }
            server = server
                .for_discovery()
                .await
                .map_err(|error| progress.interrupted(error))?;
            if let [index] = step.indices() {
                if matches!(self.steps()[*index], Op::CapturePane(_)) {
                    let resolve =
                        |slot: usize, part: Part| progress.bound.get(&(slot, part)).cloned();
                    let command = self.steps()[*index].render(&resolve).ok_or_else(|| {
                        progress.interrupted(Error::invalid_command_input(0, "plan capture target"))
                    })?;
                    self.capture(&server, *index, &command, &mut progress)
                        .await?;
                    continue;
                }
            }
            let (result, creation) = self
                .dispatch(&server, &step, &progress.bound)
                .await
                .map_err(|error| progress.interrupted(error))?;

            let succeeded = result.success();
            let step_committed = (succeeded
                && step.indices().iter().any(|index| {
                    self.steps()
                        .get(*index)
                        .is_some_and(|op| !op.effects().read_only)
                }))
                || creation.is_some();
            progress.effect_seen |= step_committed;
            let mut step_outcomes = attribute(step.indices().len(), succeeded);
            for (position, index) in step.indices().iter().enumerate() {
                progress.outcomes[*index] = step_outcomes[position];
            }
            if succeeded || creation.is_some() {
                if let Some(receipt) = &creation {
                    bind_creation(&mut progress.bound, step.indices()[0], receipt);
                } else {
                    bind(&mut progress.bound, self.steps(), &step, result.stdout())
                        .map_err(|error| progress.interrupted(error))?;
                }
                // A merged step reports `Unknown` because nothing distinguishes
                // its members. A creation whose id came back is distinguished:
                // tmux prints the id only once it has made the object, so the
                // evidence that names the object also settles its outcome.
                for (position, index) in step.indices().iter().enumerate() {
                    if progress.bound.contains_key(&(*index, Part::Created)) {
                        progress.outcomes[*index] = Outcome::Complete;
                        step_outcomes[position] = Outcome::Complete;
                    }
                }
            }

            progress.reported.push(StepOutcome {
                creation,
                attribution: if step.indices().len() == 1 {
                    Attribution::PerCommand
                } else {
                    Attribution::Merged
                },
                command: step
                    .indices()
                    .first()
                    .and_then(|index| self.steps().get(*index))
                    .map_or("plan", Op::name),
                sensitive_input: result.command().sensitive_argument_count() > 0,
                step,
                outcomes: step_outcomes,
                stdout: result.stdout().to_vec(),
                stderr: result.stderr().to_vec(),
            });

            if !succeeded {
                break;
            }
        }

        Ok(progress.finish())
    }

    async fn capture(
        &self,
        server: &Server,
        index: usize,
        command: &Command,
        progress: &mut Progress<'_>,
    ) -> Result<(), Error> {
        let pane = command
            .target()
            .and_then(|target| target.to_str())
            .and_then(|target| target.parse::<PaneId>().ok())
            .ok_or_else(|| {
                progress.interrupted(Error::invalid_command_input(0, "plan capture target"))
            })?;
        let escapes = command.logical_words().any(|word| word == "-e");
        let bytes = server
            .capture_bound_grid(pane, escapes)
            .await
            .map_err(|error| progress.interrupted(error))?;
        progress.outcomes[index] = Outcome::Complete;
        progress.reported.push(StepOutcome {
            creation: None,
            step: Step::single(index),
            command: self.steps()[index].name(),
            sensitive_input: true,
            outcomes: vec![Outcome::Complete],
            attribution: Attribution::PerCommand,
            stdout: bytes,
            stderr: Vec::new(),
        });
        Ok(())
    }

    /// Send one invocation, sharing it when the step carries several.
    async fn dispatch(
        &self,
        server: &Server,
        step: &Step,
        bound: &HashMap<(usize, Part), OsString>,
    ) -> Result<(crate::CommandResult, Option<CreationReceipt>), Error> {
        let creation = step
            .indices()
            .first()
            .and_then(|index| self.steps().get(*index))
            .and_then(Op::creation_kind);
        let nonce = creation
            .map(|_| crate::internal::operation::nonce())
            .transpose()?;
        let projection = nonce.map(libtmux_core::CreationNonce::projection);
        let commands = self.render_step_with_projection(step, bound, projection.as_deref())?;
        let mut commands = commands.into_iter();
        let Some(first) = commands.next() else {
            return Err(Error::from_command_failed(
                "plan",
                None,
                String::from("a plan step carried no commands"),
            ));
        };

        if let (Some(kind), Some(nonce)) = (creation, nonce) {
            let mut chain = CommandChain::new(first);
            for command in commands {
                chain = chain.then(command);
            }
            let summary = chain.summary();
            let arguments = chain.into_argv(&["-N".into()]).0;
            let (result, receipt) = server
                .collect_creation(kind, arguments, summary, nonce, step.indices().len() > 1)
                .await?;
            return Ok((result, Some(receipt)));
        }

        let result = match commands.next() {
            None => server.cmd(first).await?,
            Some(second) => {
                let mut chain = CommandChain::new(first).then(second);
                for command in commands {
                    chain = chain.then(command);
                }
                server.chain(chain).await?
            }
        };
        Ok((result, None))
    }

    /// Refuse a plan that writes an option where tmux would not keep it.
    ///
    /// The direct path checks this as the write is built. A plan renders its
    /// own commands, so it reached tmux without passing that check, and a
    /// workspace file naming a session option under a window's `options:` had
    /// the whole plan report success for a change that landed somewhere else.
    ///
    /// Checked here rather than in `validate`, whose error describes a
    /// dependency between two steps; this is one step disagreeing with tmux.
    /// Before the first command either way.
    fn validate_option_scopes(&self) -> Result<(), Error> {
        for operation in self.steps() {
            let Some((name, requested)) = operation.declared_option_scope() else {
                continue;
            };
            // A name tmux cannot read is not one this can resolve either, and
            // tmux names it better in its own refusal.
            let Some(schema) = name.to_str().and_then(crate::option_schema) else {
                continue;
            };
            if !schema.accepts(requested) {
                return Err(Error::OptionScopeMismatch {
                    option: schema.name().to_owned(),
                    requested,
                    declared: schema.scopes(),
                });
            }
        }

        Ok(())
    }

    /// Refuse a `select-layout` value that `select-layout` itself cannot
    /// parse.
    ///
    /// A plan renders its own commands, so a recorded
    /// [`super::SelectLayout`] reaches tmux without passing
    /// [`crate::Window::select_layout`]'s guard: 3.3 and 3.3a exit on a layout
    /// value they cannot parse, taking every session on the socket with
    /// them. Checked here, alongside `validate_option_scopes`, rather than
    /// in `render`, which has no server to check a preset's version floor
    /// against. Before the first command either way.
    async fn validate_layouts(&self, server: &Server) -> Result<(), Error> {
        server.validate_layouts(layouts(self.steps())).await
    }

    /// Lower one invocation's operations into commands.
    fn render_step_with_projection(
        &self,
        step: &Step,
        bound: &HashMap<(usize, Part), OsString>,
        projection: Option<&str>,
    ) -> Result<Vec<Command>, Error> {
        // In a marked fold the decorations address a pane that has no id yet,
        // so they resolve to tmux's `{marked}` register instead of to a bound
        // value. Which slot part names that pane is the creating operation's
        // answer, and it is the same one the planner folded on: `Created` for
        // a split, the created window's `FirstPane` for a new window.
        let marked = step
            .is_marked()
            .then(|| step.indices()[0])
            .and_then(|index| {
                self.steps()
                    .get(index)
                    .and_then(Op::focused_pane)
                    .map(|part| (index, part))
            });
        let resolve = |slot: usize, part: Part| -> Option<OsString> {
            if marked == Some((slot, part)) {
                return Some(OsString::from("{marked}"));
            }
            bound.get(&(slot, part)).cloned()
        };

        let mut commands = Vec::with_capacity(step.len() + 2);
        for (position, index) in step.indices().iter().enumerate() {
            let op = &self.steps()[*index];
            let rendered = if position == 0 {
                projection
                    .and_then(|projection| op.render_creation(&resolve, projection))
                    .or_else(|| op.render(&resolve))
            } else {
                op.render(&resolve)
            };
            let command = rendered.ok_or_else(|| {
                Error::from_command_failed(
                    op.name(),
                    None,
                    format!(
                        "step {index} targets an object no earlier step created; \
                     a plan cannot address what it has not made"
                    ),
                )
            })?;
            commands.push(command);
            // Mark the new pane straight after creating it, so the
            // decorations that follow have a register to address.
            if step.is_marked() && position == 0 {
                commands.push(Command::new("select-pane").arg("-m"));
            }
        }
        if step.is_marked() {
            commands.push(Command::new("select-pane").arg("-M"));
        }
        Ok(commands)
    }
}

/// Decide each operation's outcome from one invocation's exit status.
///
/// A shared invocation that succeeded proves every member ran, so every member
/// is `Complete`. A shared invocation that failed proves only that one member
/// did: tmux reports the same status and stderr whichever it was, so blaming
/// the first would be a guess that is wrong whenever the failure was later.
fn attribute(members: usize, succeeded: bool) -> Vec<Outcome> {
    if succeeded {
        return vec![Outcome::Complete; members];
    }
    if members == 1 {
        return vec![Outcome::Failed];
    }
    vec![Outcome::Unknown; members]
}

fn bind_creation(
    bound: &mut HashMap<(usize, Part), OsString>,
    index: usize,
    receipt: &CreationReceipt,
) {
    match receipt {
        CreationReceipt::Session(receipt) => {
            bound.insert((index, Part::Created), receipt.session().as_ref().into());
            bound.insert((index, Part::FirstWindow), receipt.window().as_ref().into());
            bound.insert(
                (index, Part::FirstPane),
                receipt.pane().id().as_ref().into(),
            );
        }
        CreationReceipt::Window(receipt) => {
            bound.insert((index, Part::Created), receipt.window().as_ref().into());
            bound.insert(
                (index, Part::FirstPane),
                receipt.pane().id().as_ref().into(),
            );
        }
        CreationReceipt::Pane(receipt) => {
            bound.insert((index, Part::Created), receipt.pane().id().as_ref().into());
        }
    }
}

const WINDOW_BINDINGS: &[(Part, Scope)] = &[
    (Part::Created, Scope::Window),
    (Part::FirstPane, Scope::Pane),
];
const PANE_BINDINGS: &[(Part, Scope)] = &[(Part::Created, Scope::Pane)];

/// Record the ids a creating operation printed.
fn bind(
    bound: &mut HashMap<(usize, Part), OsString>,
    ops: &[Op],
    step: &Step,
    stdout: &[u8],
) -> Result<(), Error> {
    let Some(index) = step.indices().first().copied() else {
        return Ok(());
    };
    let Some(op) = ops.get(index) else {
        return Ok(());
    };
    let expected = match op.effects().creates {
        Some(Scope::Window) => WINDOW_BINDINGS,
        Some(Scope::Pane) => PANE_BINDINGS,
        None | Some(Scope::Session) => return Ok(()),
    };

    // A creating operation prints its ids on the first line, most specific
    // last: `$1 @2 %3`. Reading them positionally is what makes a session's
    // first window and pane addressable without a second round trip.
    let Some(line_end) = stdout.iter().position(|byte| *byte == b'\n') else {
        let field = expected.len() - 1;
        return Err(binding_shape_error(
            op,
            field,
            expected.get(field).map(|(_, scope)| binding_format(*scope)),
            Some(stdout.len()),
        ));
    };
    let ids: Vec<&[u8]> = stdout[..line_end].split(|byte| *byte == b' ').collect();
    if ids.len() != expected.len() {
        let field = ids.len().min(expected.len());
        return Err(binding_shape_error(
            op,
            field,
            expected.get(field).map(|(_, scope)| binding_format(*scope)),
            None,
        ));
    }

    let mut decoded = Vec::with_capacity(expected.len());
    for (id, (part, scope)) in ids.into_iter().zip(expected) {
        decoded.push(((index, *part), decode_binding(id, *scope)?));
    }
    bound.extend(decoded);
    Ok(())
}

fn binding_shape_error(
    op: &Op,
    field: usize,
    field_name: Option<&'static str>,
    offset: Option<usize>,
) -> Error {
    Error::from_decode_listing(
        op.name(),
        ListingDecodeError::new(FormatCodecError::row_mismatch(
            0,
            Some(field),
            field_name,
            offset,
        )),
    )
}

fn binding_format(scope: Scope) -> &'static str {
    match scope {
        Scope::Session => "session_id",
        Scope::Window => "window_id",
        Scope::Pane => "pane_id",
    }
}

fn decode_binding(bytes: &[u8], scope: Scope) -> Result<OsString, Error> {
    let (format, sigil) = match scope {
        Scope::Session => ("#{session_id}", '$'),
        Scope::Window => ("#{window_id}", '@'),
        Scope::Pane => ("#{pane_id}", '%'),
    };
    let text = std::str::from_utf8(bytes)
        .map_err(|_| Error::from_unreadable_format_value(format, IdParseError::new(sigil)))?;
    let invalid = |detail| Error::from_unreadable_format_value(format, detail);
    let rendered = match scope {
        Scope::Session => SessionId::from_str(text).map_err(invalid)?.to_string(),
        Scope::Window => WindowId::from_str(text).map_err(invalid)?.to_string(),
        Scope::Pane => PaneId::from_str(text).map_err(invalid)?.to_string(),
    };
    Ok(OsString::from(rendered))
}

/// Correlate dispatch evidence back to the operations that produced it.
fn operation_reports(
    plan: &Plan,
    outcomes: &[Outcome],
    steps: &[StepOutcome],
) -> Vec<OperationReport> {
    let mut dispatches = vec![None; outcomes.len()];
    for step in steps {
        for &index in step.step().indices() {
            dispatches[index] = Some(step);
        }
    }

    plan.steps()
        .iter()
        .zip(outcomes)
        .enumerate()
        .map(|(index, (op, &outcome))| {
            OperationReport::for_plan(
                plan,
                index,
                outcome,
                dispatches[index].map(StepOutcome::attribution),
                operation_value(op, outcome, dispatches[index]),
            )
        })
        .collect()
}

fn operation_value(
    op: &Op,
    outcome: Outcome,
    dispatch: Option<&StepOutcome>,
) -> Option<OperationValue> {
    match op {
        Op::NewSession(_) => dispatch?
            .creation
            .as_ref()?
            .as_session()
            .cloned()
            .map(OperationValue::CreatedSession),
        Op::NewWindow(_) => dispatch?
            .creation
            .as_ref()?
            .as_window()
            .cloned()
            .map(OperationValue::CreatedWindow),
        Op::SplitWindow(_) => dispatch?
            .creation
            .as_ref()?
            .as_pane()
            .cloned()
            .map(OperationValue::CreatedPane),
        Op::CapturePane(_) if outcome.is_complete() => Some(OperationValue::CapturedPane(
            TmuxText::from_bytes(dispatch?.stdout().to_vec()),
        )),
        _ if outcome.is_complete() => Some(OperationValue::Acknowledged),
        _ => None,
    }
}

#[cfg(feature = "control-mode")]
impl Execution<'_> {
    fn validate_control_layouts(&self, sender: &ControlSender) -> Result<(), Error> {
        let pending = crate::layout::prepare(layouts(self.steps()))?;
        if !pending.is_empty() {
            // The version the connection attached under: asking over it would
            // run the owner's `after-display-message` hook.
            let version = sender.version();
            crate::layout::resolve(&pending, version)?;
        }
        Ok(())
    }

    /// Keep separate outcomes for operations submitted through an attached client.
    ///
    /// Creation consumes its action receipt. Grid capture and client-blocking
    /// operations use ordinary clients on the qualified daemon.
    ///
    /// # Cancel safety
    ///
    /// The effect can be partial, as for [`Self::run`]: steps already sent
    /// stay done, and the result naming them is lost with the future.
    #[allow(
        clippy::too_many_lines,
        reason = "creation, isolated capture and control replies retain distinct evidence"
    )]
    async fn run_over_control_mode(&self, sender: &ControlSender) -> Result<PlanResult, Error> {
        self.validate()
            .map_err(|source| Error::InvalidPlan { source })?;
        self.validate_option_scopes()?;
        self.validate_control_layouts(sender)?;
        let server = sender.native_server().over_control_mode(sender).await?;
        let mut progress = Progress::new(self.0, self.len());

        for (index, op) in self.steps().iter().enumerate() {
            if let Op::NewSession(request) = op {
                let receipt = sender
                    .create_session(request.clone())
                    .await
                    .map_err(|error| progress.interrupted(error))?;
                progress.record_session(index, receipt);
                continue;
            }
            if op.creation_kind().is_some() {
                let step = Step::single(index);
                let (result, creation) = self
                    .dispatch(&server, &step, &progress.bound)
                    .await
                    .map_err(|error| progress.interrupted(error))?;
                let receipt = creation.ok_or(libtmux_core::Error::AfterCreate)?;
                bind_creation(&mut progress.bound, index, &receipt);
                progress.outcomes[index] = Outcome::Complete;
                progress.effect_seen = true;
                let sensitive_input = result.command().sensitive_argument_count() > 0;
                let (stdout, stderr) = result.into_streams();
                progress.reported.push(StepOutcome {
                    creation: Some(receipt),
                    step,
                    command: op.name(),
                    sensitive_input,
                    outcomes: vec![Outcome::Complete],
                    attribution: Attribution::PerCommand,
                    stdout,
                    stderr,
                });
                continue;
            }
            let resolve = |slot: usize, part: Part| progress.bound.get(&(slot, part)).cloned();
            let command = op
                .render(&resolve)
                .ok_or_else(|| {
                    Error::from_command_failed(
                        op.name(),
                        None,
                        format!(
                            "step {index} targets an object no earlier step created; \
                     a plan cannot address what it has not made"
                        ),
                    )
                })
                .map_err(|error| progress.interrupted(error))?;

            if matches!(op, Op::CapturePane(_)) {
                self.capture(&server, index, &command, &mut progress)
                    .await?;
                continue;
            }

            let sensitive_input = command.summary().sensitive_argument_count() > 0;
            let result = server
                .cmd(command)
                .await
                .map_err(|error| progress.interrupted(error))?;

            let succeeded = result.success();
            let outcome = if succeeded {
                Outcome::Complete
            } else {
                Outcome::Failed
            };
            progress.outcomes[index] = outcome;
            progress.effect_seen |= succeeded && !op.effects().read_only;

            let (stdout, stderr) = result.into_streams();
            if succeeded {
                let step = Step::single(index);
                bind(&mut progress.bound, self.steps(), &step, &stdout)
                    .map_err(|error| progress.interrupted(error))?;
            }

            progress.reported.push(StepOutcome {
                creation: None,
                step: Step::single(index),
                command: op.name(),
                sensitive_input,
                outcomes: vec![outcome],
                // One block per command, so tmux says which one failed.
                attribution: Attribution::PerCommand,
                stdout,
                stderr,
            });

            if !succeeded {
                break;
            }
        }

        Ok(progress.finish())
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::process::ExitStatusExt as _;
    use std::process::ExitStatus;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::PaneId;
    use crate::command::{CommandRequest, CommandResult, ProcessStatus};
    use crate::internal::executor::{DispatchFuture, Executor, ShutdownFuture};
    use crate::plan::{CapturePane, NewSession, Pause, SendKeys};

    #[derive(Clone, Copy)]
    enum SecondOutcome {
        DispatchError,
        Refused,
    }

    struct SequentialExecutor {
        calls: AtomicUsize,
        second: SecondOutcome,
    }

    impl Executor for SequentialExecutor {
        fn execute(&self, request: CommandRequest) -> DispatchFuture {
            let call = self.calls.fetch_add(1, Ordering::SeqCst);
            let second = self.second;
            DispatchFuture::new(async move {
                if call == 0 {
                    return Ok(CommandResult::new(
                        request.request_id(),
                        request.summary().clone(),
                        ProcessStatus::from_exit_status(ExitStatus::from_raw(0)),
                        Vec::new(),
                        Vec::new(),
                    ));
                }

                match second {
                    SecondOutcome::DispatchError => Err(Error::from_overloaded(
                        request.request_id().get(),
                        request.summary().clone(),
                        1,
                    )),
                    SecondOutcome::Refused => Ok(CommandResult::new(
                        request.request_id(),
                        request.summary().clone(),
                        ProcessStatus::from_exit_status(ExitStatus::from_raw(256)),
                        Vec::new(),
                        b"second operation refused".to_vec(),
                    )),
                }
            })
        }

        fn shutdown(&self) -> ShutdownFuture {
            ShutdownFuture::new(async { Ok(()) })
        }
    }

    fn two_step_plan(first_read_only: bool) -> Plan {
        let pane: PaneId = "%1".parse().expect("a pane id");
        let mut plan = Plan::new();
        if first_read_only {
            plan.add(Pause::new(std::time::Duration::ZERO));
        } else {
            plan.add(SendKeys::new(pane.clone()).text("first"));
        }
        plan.add(SendKeys::new(pane).text("second"));
        plan
    }

    struct CreationOutputExecutor {
        calls: AtomicUsize,
        stdout: &'static [u8],
    }

    impl Executor for CreationOutputExecutor {
        fn execute(&self, request: CommandRequest) -> DispatchFuture {
            let call = self.calls.fetch_add(1, Ordering::SeqCst);
            let stdout = if call == 0 {
                self.stdout.to_vec()
            } else {
                Vec::new()
            };
            DispatchFuture::new(async move {
                Ok(CommandResult::new(
                    request.request_id(),
                    request.summary().clone(),
                    ProcessStatus::from_exit_status(ExitStatus::from_raw(0)),
                    stdout,
                    Vec::new(),
                ))
            })
        }

        fn execute_operation(
            &self,
            request: CommandRequest,
            _operation: crate::internal::operation::OperationContext,
        ) -> DispatchFuture {
            self.execute(request)
        }

        fn shutdown(&self) -> ShutdownFuture {
            ShutdownFuture::new(async { Ok(()) })
        }
    }

    #[test]
    fn creation_binding_rejects_a_wrong_scope_without_partial_state() {
        let mut plan = Plan::new();
        plan.add(crate::plan::NewWindow::new(
            "$1".parse::<SessionId>().expect("session id"),
        ));
        let step = Planner::Sequential
            .steps(&plan)
            .into_iter()
            .next()
            .expect("one plan step");
        let mut bound = HashMap::new();

        let error = bind(
            &mut bound,
            plan.steps(),
            &step,
            b"@1 sentinel-binding-output\n",
        )
        .expect_err("the second id is not a pane");

        assert_eq!(error.kind(), crate::ErrorKind::Decode);
        assert!(bound.is_empty(), "a failed decode binds nothing");
        let diagnostic = format!("{error:?} {error}");
        assert!(!diagnostic.contains("sentinel-binding-output"));
    }

    #[tokio::test]
    async fn malformed_creation_output_stops_before_a_dependent_operation() {
        for stdout in [
            b"$1 %2 @3\n".as_slice(),
            b"$1 @2 sentinel-binding-output\n".as_slice(),
            b"$1 @2 %3".as_slice(),
        ] {
            let executor = Arc::new(CreationOutputExecutor {
                calls: AtomicUsize::new(0),
                stdout,
            });
            let server = Server::from_executor_for_test(executor.clone())
                .bound_to(crate::ServerGeneration::from_raw(222, 333))
                .expect("fixture generation");
            let mut plan = Plan::new();
            let session = plan.add(NewSession::new("work"));
            plan.add(SendKeys::new(session.pane()).text("do-not-send"));

            let outcome = server.run_plan(&plan, Planner::Sequential).await;

            assert_eq!(
                executor.calls.load(Ordering::SeqCst),
                1,
                "the dependent operation must not be dispatched",
            );
            let error = outcome.expect_err("malformed creation output fails the run");
            assert_eq!(
                error.operation_effect(),
                Some(libtmux_core::Effect::Unknown)
            );
            assert!(!error.is_transient());
            let diagnostic = format!("{error:?} {error}");
            assert!(!diagnostic.contains("sentinel-binding-output"));
        }
    }

    #[tokio::test]
    async fn a_later_dispatch_error_follows_the_first_mutating_plan_effect() {
        let executor = Arc::new(SequentialExecutor {
            calls: AtomicUsize::new(0),
            second: SecondOutcome::DispatchError,
        });
        let server = Server::from_executor_for_test(executor.clone())
            .bound_to(crate::ServerGeneration::from_raw(222, 333))
            .expect("fixture generation");

        let error = server
            .run_plan(&two_step_plan(false), Planner::Sequential)
            .await
            .expect_err("the second dispatch fails");

        assert_eq!(executor.calls.load(Ordering::SeqCst), 2);
        assert!(
            matches!(
                &error,
                Error::PlanInterrupted { completed, source, .. }
                    if completed.len() == 1 && source.kind() == crate::ErrorKind::PartialEffect
            ),
            "{error:?}",
        );
        assert!(!error.is_transient());
    }

    #[tokio::test]
    async fn a_dispatch_error_after_only_reads_keeps_its_retryability() {
        let executor = Arc::new(SequentialExecutor {
            calls: AtomicUsize::new(0),
            second: SecondOutcome::DispatchError,
        });
        let server = Server::from_executor_for_test(executor.clone())
            .bound_to(crate::ServerGeneration::from_raw(222, 333))
            .expect("fixture generation");

        let error = server
            .run_plan(&two_step_plan(true), Planner::Sequential)
            .await
            .expect_err("the second dispatch fails");

        assert_eq!(executor.calls.load(Ordering::SeqCst), 2);
        assert_eq!(error.kind(), crate::ErrorKind::Refused);
        assert!(error.is_transient());
        assert!(matches!(error, Error::PlanInterrupted { completed, .. } if completed.len() == 1));
    }

    #[tokio::test]
    async fn a_later_refusal_remains_plan_result_data_after_a_mutation() {
        let executor = Arc::new(SequentialExecutor {
            calls: AtomicUsize::new(0),
            second: SecondOutcome::Refused,
        });
        let server = Server::from_executor_for_test(executor.clone())
            .bound_to(crate::ServerGeneration::from_raw(222, 333))
            .expect("fixture generation");

        let result = server
            .run_plan(&two_step_plan(false), Planner::Sequential)
            .await
            .expect("tmux refusals remain inspectable plan data");

        assert_eq!(executor.calls.load(Ordering::SeqCst), 2);
        assert!(!result.is_complete());
        assert_eq!(result.operations()[0].outcome(), Outcome::Complete);
        assert_eq!(result.operations()[1].outcome(), Outcome::Failed);
        assert!(result.steps()[1].refusal().is_some());
    }

    #[tokio::test]
    async fn a_refusal_after_only_reads_remains_plan_result_data() {
        let executor = Arc::new(SequentialExecutor {
            calls: AtomicUsize::new(0),
            second: SecondOutcome::Refused,
        });
        let server = Server::from_executor_for_test(executor.clone())
            .bound_to(crate::ServerGeneration::from_raw(222, 333))
            .expect("fixture generation");

        let result = server
            .run_plan(&two_step_plan(true), Planner::Sequential)
            .await
            .expect("nothing changed before the refusal");

        assert_eq!(executor.calls.load(Ordering::SeqCst), 2);
        assert!(!result.is_complete());
        assert!(result.steps()[1].refusal().is_some());
    }

    #[test]
    fn raw_plan_output_is_absent_from_debug() {
        let secret = b"sentinel-plan-output";
        let pane: PaneId = "%1".parse().expect("a pane id");
        let mut plan = Plan::new();
        plan.add(CapturePane::new(pane));
        let step = Planner::Sequential
            .steps(&plan)
            .into_iter()
            .next()
            .expect("one plan step");
        let reported = StepOutcome {
            creation: None,
            step,
            outcomes: vec![Outcome::Failed],
            attribution: Attribution::PerCommand,
            command: "capture-pane",
            sensitive_input: true,
            stdout: secret.to_vec(),
            stderr: secret.to_vec(),
        };
        let result = PlanResult {
            operations: vec![OperationReport::new(
                0,
                crate::plan::OperationKind::CapturePane,
                Outcome::Failed,
                Some(Attribution::PerCommand),
                None,
            )],
            steps: vec![reported.clone()],
            bound: HashMap::new(),
            dispatches: 1,
        };
        let exposed = format!("{:?}", secret.to_vec());

        for diagnostic in [format!("{reported:?}"), format!("{result:?}")] {
            assert!(!diagnostic.contains(&exposed), "{diagnostic}");
        }
    }

    #[test]
    fn sensitive_refusal_withholds_tmux_output() {
        let secret = "sentinel-plan-secret";
        let pane: PaneId = "%1".parse().expect("a pane id");
        let mut plan = Plan::new();
        plan.add(CapturePane::new(pane));
        let step = Planner::Sequential
            .steps(&plan)
            .into_iter()
            .next()
            .expect("one plan step");
        let reported = StepOutcome {
            creation: None,
            step,
            outcomes: vec![Outcome::Failed],
            attribution: Attribution::PerCommand,
            command: "set-option",
            sensitive_input: true,
            stdout: Vec::new(),
            stderr: format!("bad value: {secret}\n").into_bytes(),
        };

        assert!(String::from_utf8_lossy(reported.stderr()).contains(secret));
        let refusal = reported.refusal().expect("the invocation failed");
        assert!(matches!(&refusal, Error::CommandFailed { .. }));
        let diagnostic = format!("{refusal:?} {refusal}");
        assert!(!diagnostic.contains(secret), "{diagnostic}");
    }
}
