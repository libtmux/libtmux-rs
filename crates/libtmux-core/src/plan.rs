//! Describe tmux work before doing any of it.
//!
//! A [`Plan`] records operations without touching tmux, so it can be
//! inspected, explained, and only then run. That separation is what lets the
//! same recorded work dispatch as one command per operation or as a folded
//! `tmux a \; b`: the [`Planner`] decides how many processes it costs, and the
//! answer does not change.
//!
//! An operation may target an object an *earlier* operation will create. That
//! reference is a [`Slot`], and it carries the scope of what it points at, so
//! sending keys to the window a split is about to make is a compile error
//! rather than a target tmux rejects at run time:
//!
//! ```compile_fail
//! use libtmux_core::plan::{Plan, SplitWindow, SendKeys};
//! use libtmux_core::WindowId;
//!
//! let mut plan = Plan::new();
//! let pane = plan.add(SplitWindow::new("@1".parse::<WindowId>().unwrap()));
//! // `pane` is a Slot<Pane>; SelectWindow wants a window.
//! plan.add(libtmux_core::plan::SelectWindow::new(pane));
//! ```
//!
//! With the `serde` feature a plan is also a document: it serializes to JSON
//! and back without changing what it renders, so one can be written by hand,
//! stored, or sent somewhere else to run. Arguments stay exact -- text where
//! tmux was given text, bytes where it was given bytes no text format could
//! carry.
//!
//! # Examples
//!
//! ```
//! use libtmux_core::plan::{Plan, Planner, SendKeys, SplitWindow};
//! use libtmux_core::WindowId;
//!
//! let window = "@1".parse::<WindowId>()?;
//! let mut plan = Plan::new();
//! // A focused split can share its invocation with what decorates it; a
//! // detached one cannot, because the fold marks whichever pane is active.
//! let pane = plan.add(SplitWindow::new(window).focus());
//! plan.add(SendKeys::new(pane).text("cargo test").enter());
//!
//! // Two operations, but not necessarily two tmux processes.
//! assert_eq!(plan.len(), 2);
//! assert_eq!(Planner::Sequential.steps(&plan).len(), 2);
//! assert_eq!(Planner::Marked.steps(&plan).len(), 1);
//! # Ok::<(), libtmux_core::IdParseError>(())
//! ```

use std::ffi::OsString;
use std::fmt;
use std::marker::PhantomData;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::{Command, PaneId, SessionId, WindowId};

mod ops;
mod planner;
mod preview;
mod report;
#[cfg(feature = "serde")]
mod wire;

pub use ops::{
    CapturePane, KillPane, KillWindow, NewSession, NewWindow, Pause, RenameWindow, SelectLayout,
    SelectPane, SelectWindow, SendKeys, SetEnvironment, SetOption, SplitTarget, SplitWindow,
};
pub use planner::{Planner, Step, StepReason};
pub use preview::{InvocationPreview, OperationPreview, SlotDependency};
pub use report::{Attribution, OperationReport, OperationValue, Outcome, PlanReport, SlotReceipt};

/// What an operation does to tmux state.
///
/// Carried as data rather than left implicit so a planner, a safety policy,
/// and a documentation table all read the same answer.
///
/// # Examples
///
/// ```
/// use libtmux_core::plan::{CapturePane, KillPane, NewWindow, Operation, Scope};
///
/// assert!(CapturePane::EFFECTS.read_only);
/// assert!(CapturePane::EFFECTS.reads_output);
/// assert!(KillPane::EFFECTS.destructive);
/// assert_eq!(NewWindow::EFFECTS.creates, Some(Scope::Window));
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "a descriptor whose named fields are the API a caller reads"
)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Effects {
    /// The operation does not change tmux state.
    pub read_only: bool,
    /// The operation removes an object.
    pub destructive: bool,
    /// Running it twice leaves what running it once leaves.
    pub idempotent: bool,
    /// The scope of the object it creates, if it creates one.
    pub creates: Option<Scope>,
    /// It captures pane output, so its stdout is the answer.
    pub reads_output: bool,
}

impl Effects {
    /// An operation that changes state, creates nothing, and reads nothing.
    const MUTATING: Self = Self {
        read_only: false,
        destructive: false,
        idempotent: false,
        creates: None,
        reads_output: false,
    };
}

/// The tmux object an operation addresses or makes.
///
/// # Examples
///
/// ```
/// use libtmux_core::plan::{NewSession, Operation, Scope, SplitWindow};
///
/// assert_eq!(NewSession::EFFECTS.creates, Some(Scope::Session));
/// assert_eq!(SplitWindow::EFFECTS.creates, Some(Scope::Pane));
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "schema",
    schemars(description = "The tmux object an operation addresses or makes.")
)]
pub enum Scope {
    /// A tmux session.
    Session,
    /// A window within a session.
    Window,
    /// A pane within a window.
    Pane,
}

/// Why a plan dependency is invalid.
///
/// # Examples
///
/// ```
/// use libtmux_core::PaneId;
/// use libtmux_core::plan::{Plan, PlanValidationErrorKind, SendKeys};
///
/// let mut plan = Plan::new();
/// plan.add(SendKeys::new("%0".parse::<PaneId>()?).text("C-c").keys(["Enter"]));
/// let error = plan.validate().err().ok_or("mixed literal text and keys should fail")?;
/// assert_eq!(error.kind(), PlanValidationErrorKind::SendKeysTextWithKeys);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum PlanValidationErrorKind {
    /// The referenced source index is outside the plan.
    SourceMissing,
    /// The source is the same step or a later one.
    SourceNotEarlier,
    /// The source does not produce the referenced output.
    SourceOutputMissing,
    /// The source output is a different tmux object kind.
    SourceScopeMismatch,
    /// The slot came from a different recorded producer.
    SourceProvenanceMismatch,
    /// A `SendKeys` carries literal text together with named keys.
    ///
    /// This kind is not a cross-step dependency: `step` and `source_step`
    /// are the same step, and `expected_scope` is that step's own target
    /// scope rather than a source's.
    SendKeysTextWithKeys,
}

/// An invalid dependency between two plan steps, or a step whose own
/// arguments cannot render as one tmux command.
///
/// No tmux command is dispatched when validation fails.
///
/// # Examples
///
/// A slot from another plan is refused before anything reaches tmux:
///
/// ```
/// use libtmux_core::plan::{NewSession, Plan, PlanValidationErrorKind, SendKeys};
///
/// let mut first = Plan::new();
/// let pane = first.add(NewSession::new("first")).pane();
/// let mut second = Plan::new();
/// second.add(NewSession::new("second"));
/// second.add(SendKeys::new(pane).text("build"));
/// let error = second.validate().err().ok_or("a foreign slot should fail")?;
/// assert_eq!(error.kind(), PlanValidationErrorKind::SourceProvenanceMismatch);
/// assert_eq!((error.step(), error.source_step()), (1, 0));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PlanValidationError {
    step: usize,
    source_step: usize,
    kind: PlanValidationErrorKind,
    expected_scope: Scope,
    source_scope: Option<Scope>,
}

impl PlanValidationError {
    const fn new(
        step: usize,
        source_step: usize,
        kind: PlanValidationErrorKind,
        expected_scope: Scope,
        source_scope: Option<Scope>,
    ) -> Self {
        Self {
            step,
            source_step,
            kind,
            expected_scope,
            source_scope,
        }
    }

    /// The step carrying the invalid target.
    #[must_use]
    pub const fn step(&self) -> usize {
        self.step
    }

    /// The step the invalid target references.
    #[must_use]
    pub const fn source_step(&self) -> usize {
        self.source_step
    }

    /// The validation failure category.
    #[must_use]
    pub const fn kind(&self) -> PlanValidationErrorKind {
        self.kind
    }

    /// The tmux object kind the target requires.
    #[must_use]
    pub const fn expected_scope(&self) -> Scope {
        self.expected_scope
    }

    /// The source output's object kind, when that output exists.
    #[must_use]
    pub const fn source_scope(&self) -> Option<Scope> {
        self.source_scope
    }
}

impl fmt::Display for PlanValidationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.kind {
            PlanValidationErrorKind::SourceMissing => write!(
                formatter,
                "plan step {} has an invalid dependency on step {}: the source is absent",
                self.step, self.source_step,
            ),
            PlanValidationErrorKind::SourceNotEarlier => write!(
                formatter,
                "plan step {} has an invalid dependency on step {}: the source is not earlier",
                self.step, self.source_step,
            ),
            PlanValidationErrorKind::SourceOutputMissing => write!(
                formatter,
                "plan step {} has an invalid dependency on step {}: the source does not produce the requested {:?} output",
                self.step, self.source_step, self.expected_scope,
            ),
            PlanValidationErrorKind::SourceScopeMismatch => write!(
                formatter,
                "plan step {} has an invalid dependency on step {}: the source output is {:?}, not {:?}",
                self.step, self.source_step, self.source_scope, self.expected_scope,
            ),
            PlanValidationErrorKind::SourceProvenanceMismatch => write!(
                formatter,
                "plan step {} has an invalid dependency on step {}: the referenced output belongs to another plan",
                self.step, self.source_step,
            ),
            PlanValidationErrorKind::SendKeysTextWithKeys => write!(
                formatter,
                "plan step {} sends literal text together with named keys: -l is needed to send the text literally, and -l would literalize the keys too",
                self.step,
            ),
        }
    }
}

impl std::error::Error for PlanValidationError {}

#[derive(Clone, Copy)]
pub(in crate::plan) struct SlotUse {
    pub(in crate::plan) source_step: usize,
    pub(in crate::plan) part: Part,
    expected_scope: Scope,
    producer: ProducerIdentity,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::plan) struct ProducerIdentity(u64);

static NEXT_PRODUCER_ID: AtomicU64 = AtomicU64::new(1);

impl ProducerIdentity {
    const fn unbound() -> Self {
        Self(0)
    }

    fn fresh() -> Self {
        // `try_update` replaces `fetch_update` but postdates the MSRV.
        #[allow(deprecated)]
        let Ok(id) = NEXT_PRODUCER_ID
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
        else {
            // Reuse would let a slot bind to another plan's step, which is the
            // wrong tmux object rather than a failed one. Zero cannot stand in:
            // it is the unbound identity a deserialized slot carries until it
            // is rebound.
            #[allow(clippy::disallowed_methods)]
            std::process::abort();
        };
        Self(id)
    }

    const fn matches(self, other: Self) -> bool {
        self.0 == other.0
    }
}

/// How an operation directly affects tmux objects.
///
/// This is not confinement: operations can launch commands or send terminal
/// input whose indirect effects are unrestricted.
///
/// # Examples
///
/// ```
/// use libtmux_core::plan::{CapturePane, KillWindow, Operation, Safety, SendKeys};
///
/// assert_eq!(CapturePane::SAFETY, Safety::ReadOnly);
/// assert_eq!(SendKeys::SAFETY, Safety::Mutating);
/// assert_eq!(KillWindow::SAFETY, Safety::Destructive);
/// ```
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Safety {
    /// Its direct tmux action reads state and changes nothing.
    ReadOnly,
    /// Its direct tmux action changes state without removing a tmux object.
    ///
    /// It need not be reversible and may launch a command or send terminal
    /// input.
    Mutating,
    /// Its direct tmux action removes a tmux object.
    Destructive,
}

/// A typed reference to the object a recorded operation will create.
///
/// Returned by [`Plan::add`]. The type parameter is the scope it points at, so
/// a slot for a pane cannot be handed to an operation that wants a window.
/// A slot is only meaningful inside the plan that produced it.
///
/// # Examples
///
/// ```
/// use libtmux_core::plan::{NewWindow, Plan, SendKeys};
/// use libtmux_core::SessionId;
///
/// let mut plan = Plan::new();
/// let window = plan.add(NewWindow::new("$0".parse::<SessionId>()?).name("build"));
/// // A new window owns a first pane, reachable without listing anything.
/// plan.add(SendKeys::new(window.pane()).text("just check").enter());
/// # Ok::<(), libtmux_core::IdParseError>(())
/// ```
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(bound = ""))]
#[cfg_attr(feature = "serde", serde(deny_unknown_fields))]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(bound = ""))]
pub struct Slot<T> {
    index: usize,
    part: Part,
    #[cfg_attr(feature = "serde", serde(skip, default = "ProducerIdentity::unbound"))]
    producer: ProducerIdentity,
    #[cfg_attr(feature = "serde", serde(skip))]
    scope: PhantomData<fn() -> T>,
}

/// Which of a creating operation's objects a slot points at.
///
/// `new-session` prints a session, its first window, and that window's first
/// pane from one command, so all three are addressable without a second round
/// trip.
///
/// # Examples
///
/// ```
/// use libtmux_core::plan::{NewSession, Part, Plan, Planner, SelectPane, SelectWindow};
///
/// let mut plan = Plan::new();
/// let session = plan.add(NewSession::new("work"));
/// plan.add(SelectWindow::new(session.window()));
/// plan.add(SelectPane::new(session.pane()));
/// let preview = plan.preview_with(Planner::Sequential)?;
/// let parts: Vec<_> = preview.iter()
///     .flat_map(|invocation| invocation.operations())
///     .flat_map(|operation| operation.dependencies())
///     .map(|dependency| dependency.part())
///     .collect();
/// assert_eq!(parts, [Part::FirstWindow, Part::FirstPane]);
/// # Ok::<(), libtmux_core::plan::PlanValidationError>(())
/// ```
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum Part {
    /// The object the operation is named for.
    Created,
    /// The first window of a created session.
    FirstWindow,
    /// The first pane of a created session or window.
    FirstPane,
}

impl<T> Slot<T> {
    const fn new(index: usize, part: Part, producer: ProducerIdentity) -> Self {
        Self {
            index,
            part,
            producer,
            scope: PhantomData,
        }
    }

    /// The index of the operation that creates this object.
    #[must_use]
    pub const fn step(&self) -> usize {
        self.index
    }
}

// Derived impls would demand `T: Clone` and friends, which is wrong: a slot is
// an index and tags, and the type tag is never held.
impl<T> Clone for Slot<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for Slot<T> {}

impl<T> fmt::Debug for Slot<T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Slot")
            .field("step", &self.index)
            .field("part", &self.part)
            .finish_non_exhaustive()
    }
}

impl<T> PartialEq for Slot<T> {
    fn eq(&self, other: &Self) -> bool {
        self.index == other.index
            && self.part == other.part
            && self.producer.matches(other.producer)
    }
}

impl<T> Eq for Slot<T> {}

/// Marker for a slot that points at a session.
///
/// # Examples
///
/// ```
/// use libtmux_core::plan::{NewSession, NewWindow, Plan, SessionSlot, Slot};
///
/// let mut plan = Plan::new();
/// let session: Slot<SessionSlot> = plan.add(NewSession::new("build"));
/// plan.add(NewWindow::new(session).name("logs"));
/// assert!(plan.validate().is_ok());
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct SessionSlot;

/// Marker for a slot that points at a window.
///
/// # Examples
///
/// ```
/// use libtmux_core::SessionId;
/// use libtmux_core::plan::{NewWindow, Plan, SendKeys, Slot, WindowSlot};
///
/// let mut plan = Plan::new();
/// let window: Slot<WindowSlot> = plan.add(NewWindow::new("$0".parse::<SessionId>()?));
/// plan.add(SendKeys::new(window.pane()).text("cargo test").enter());
/// assert!(plan.validate().is_ok());
/// # Ok::<(), libtmux_core::IdParseError>(())
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct WindowSlot;

/// Marker for a slot that points at a pane.
///
/// # Examples
///
/// ```
/// use libtmux_core::WindowId;
/// use libtmux_core::plan::{PaneSlot, Plan, SendKeys, Slot, SplitWindow};
///
/// let mut plan = Plan::new();
/// let pane: Slot<PaneSlot> = plan.add(SplitWindow::new("@0".parse::<WindowId>()?));
/// plan.add(SendKeys::new(pane).text("cargo test").enter());
/// assert!(plan.validate().is_ok());
/// # Ok::<(), libtmux_core::IdParseError>(())
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct PaneSlot;

impl Slot<SessionSlot> {
    /// The first window tmux made with this session.
    #[must_use]
    pub const fn window(self) -> Slot<WindowSlot> {
        Slot::new(self.index, Part::FirstWindow, self.producer)
    }

    /// The first pane of this session's first window.
    #[must_use]
    pub const fn pane(self) -> Slot<PaneSlot> {
        Slot::new(self.index, Part::FirstPane, self.producer)
    }
}

impl Slot<WindowSlot> {
    /// The first pane tmux made with this window.
    #[must_use]
    pub const fn pane(self) -> Slot<PaneSlot> {
        Slot::new(self.index, Part::FirstPane, self.producer)
    }
}

/// A `-t` target naming a pane, resolved when the plan runs.
///
/// # Examples
///
/// ```
/// use libtmux_core::PaneId;
/// use libtmux_core::plan::{PaneTarget, Plan, SendKeys};
///
/// let target: PaneTarget = "%7".parse::<PaneId>()?.into();
/// let mut plan = Plan::new();
/// plan.add(SendKeys::new(target).text("cargo test").enter());
/// assert!(plan.validate().is_ok());
/// # Ok::<(), libtmux_core::IdParseError>(())
/// ```
#[derive(Clone, Debug, Eq, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(deny_unknown_fields))]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "schema",
    schemars(description = "A `-t` target naming a pane, resolved when the plan runs.")
)]
pub enum PaneTarget {
    /// A pane that already exists.
    Id(
        #[cfg_attr(
            feature = "serde",
            serde(serialize_with = "wire::id", deserialize_with = "wire::parse_id")
        )]
        #[cfg_attr(feature = "schema", schemars(schema_with = "wire::pane_id_schema"))]
        PaneId,
    ),
    /// The pane an earlier step creates.
    Slot(
        /// Reference to the pane produced by an earlier step of this plan.
        Slot<PaneSlot>,
    ),
}

/// A `-t` target naming a window, resolved when the plan runs.
///
/// # Examples
///
/// ```
/// use libtmux_core::plan::{NewSession, Plan, RenameWindow, WindowTarget};
///
/// let mut plan = Plan::new();
/// let session = plan.add(NewSession::new("work"));
/// let target: WindowTarget = session.window().into();
/// plan.add(RenameWindow::new(target, "editor"));
/// assert!(plan.validate().is_ok());
/// ```
#[derive(Clone, Debug, Eq, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(deny_unknown_fields))]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "schema",
    schemars(description = "A `-t` target naming a window, resolved when the plan runs.")
)]
pub enum WindowTarget {
    /// A window that already exists.
    Id(
        #[cfg_attr(
            feature = "serde",
            serde(serialize_with = "wire::id", deserialize_with = "wire::parse_id")
        )]
        #[cfg_attr(feature = "schema", schemars(schema_with = "wire::window_id_schema"))]
        WindowId,
    ),
    /// The window an earlier step creates.
    Slot(
        /// Reference to the window produced by an earlier step of this plan.
        Slot<WindowSlot>,
    ),
}

/// A `-t` target naming a session, resolved when the plan runs.
///
/// # Examples
///
/// ```
/// use libtmux_core::plan::{NewSession, NewWindow, Plan, SessionTarget};
///
/// let mut plan = Plan::new();
/// let target: SessionTarget = plan.add(NewSession::new("work")).into();
/// plan.add(NewWindow::new(target).name("editor"));
/// assert!(plan.validate().is_ok());
/// ```
#[derive(Clone, Debug, Eq, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(deny_unknown_fields))]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "schema",
    schemars(description = "A `-t` target naming a session, resolved when the plan runs.")
)]
pub enum SessionTarget {
    /// A session that already exists.
    Id(
        #[cfg_attr(
            feature = "serde",
            serde(serialize_with = "wire::id", deserialize_with = "wire::parse_id")
        )]
        #[cfg_attr(feature = "schema", schemars(schema_with = "wire::session_id_schema"))]
        SessionId,
    ),
    /// The session an earlier step creates.
    Slot(
        /// Reference to the session produced by an earlier step of this plan.
        Slot<SessionSlot>,
    ),
}

macro_rules! target_conversions {
    ($target:ty, $id:ty, $marker:ty, $scope:expr) => {
        impl From<$id> for $target {
            fn from(id: $id) -> Self {
                Self::Id(id)
            }
        }

        impl From<Slot<$marker>> for $target {
            fn from(slot: Slot<$marker>) -> Self {
                Self::Slot(slot)
            }
        }

        impl $target {
            pub(in crate::plan) fn slot(&self) -> Option<SlotUse> {
                match self {
                    Self::Id(_) => None,
                    Self::Slot(slot) => Some(SlotUse {
                        source_step: slot.index,
                        part: slot.part,
                        expected_scope: $scope,
                        producer: slot.producer,
                    }),
                }
            }

            #[cfg(feature = "serde")]
            pub(in crate::plan) fn rebind(&mut self, producers: &[Option<ProducerIdentity>]) {
                if let Self::Slot(slot) = self {
                    if let Some(Some(producer)) = producers.get(slot.index) {
                        slot.producer = *producer;
                    }
                }
            }

            /// The tmux `-t` token, once any slot has been resolved.
            pub(crate) fn token(
                &self,
                resolve: &dyn Fn(usize, Part) -> Option<OsString>,
            ) -> Option<OsString> {
                match self {
                    Self::Id(id) => Some(OsString::from(id.to_string())),
                    Self::Slot(slot) => resolve(slot.index, slot.part),
                }
            }
        }
    };
}

target_conversions!(PaneTarget, PaneId, PaneSlot, Scope::Pane);
target_conversions!(WindowTarget, WindowId, WindowSlot, Scope::Window);
target_conversions!(SessionTarget, SessionId, SessionSlot, Scope::Session);

/// An operation that can be recorded in a [`Plan`].
///
/// Implemented by this crate's operation types, not by callers: a plan folds
/// operations into shared tmux invocations, and that is only sound for the
/// commands whose rendering and results it knows.
///
/// # Examples
///
/// ```
/// use libtmux_core::plan::{CapturePane, Operation, Safety};
///
/// fn can_read_output<O: Operation>() -> bool {
///     O::SAFETY == Safety::ReadOnly && O::EFFECTS.reads_output
/// }
/// assert!(can_read_output::<CapturePane>());
/// ```
pub trait Operation: Into<Op> {
    /// What [`Plan::add`] hands back, which is a [`Slot`] when this creates
    /// something and `()` when it does not.
    type Creates: FromStep;

    /// What the operation does to tmux state.
    const EFFECTS: Effects;

    /// How the operation directly affects tmux objects.
    const SAFETY: Safety;

    /// The lowest tmux release that accepts it, when it is not universal.
    const MIN_VERSION: Option<(u32, u32)> = None;
}

/// An operation that may share one tmux invocation with its neighbours.
///
/// A folded run of commands returns one merged stdout with no per-command
/// boundary, so an operation whose output *is* its answer cannot be folded:
/// its lines would be indistinguishable from its neighbours'. This trait is
/// implemented only for the operations where that cannot happen, which makes
/// [`Plan::chain`] reject the others at compile time.
///
/// ```compile_fail
/// use libtmux_core::plan::{CapturePane, Plan, SendKeys};
/// use libtmux_core::PaneId;
///
/// let pane = "%1".parse::<PaneId>().unwrap();
/// let mut plan = Plan::new();
/// // CapturePane is not Chainable: its stdout is the answer.
/// plan.chain(CapturePane::new(pane));
/// ```
pub trait Chainable: Operation {}

/// Turns a recorded step index into whatever [`Plan::add`] returns for it.
///
/// # Examples
///
/// Use `Plan::add` in ordinary code. A recorded producer can also recover its
/// typed slot from that same plan:
///
/// ```
/// use libtmux_core::plan::{FromStep, NewSession, Plan, SessionSlot, Slot};
///
/// let mut plan = Plan::new();
/// let session = plan.add(NewSession::new("work"));
/// let same: Slot<SessionSlot> = FromStep::from_step(0, &plan);
/// assert_eq!(same, session);
/// ```
pub trait FromStep {
    /// Build the handle for the operation recorded at `index`.
    ///
    /// # Panics
    ///
    /// The [`Slot`] implementation panics when `index` is outside the plan.
    fn from_step(index: usize, plan: &Plan) -> Self;
}

impl FromStep for () {
    fn from_step(_: usize, _: &Plan) {}
}

impl<T> FromStep for Slot<T> {
    fn from_step(index: usize, plan: &Plan) -> Self {
        let producer = plan.producers[index].unwrap_or_else(ProducerIdentity::unbound);
        Self::new(index, Part::Created, producer)
    }
}

macro_rules! operation_set {
    ($( $(#[$meta:meta])* $variant:ident($operation:ty) => $name:literal ),+ $(,)?) => {
        /// One recorded operation.
        ///
        /// A plan holds these rather than boxed trait objects: the set of commands is
        /// closed, so an enum keeps a plan allocation-free per step, `Clone`, and
        /// inspectable without downcasting.
        ///
        /// # Examples
        ///
        /// ```
        /// use libtmux_core::plan::{NewSession, Op, OperationKind, Scope};
        ///
        /// let operation: Op = NewSession::new("work").into();
        /// assert_eq!(operation.kind(), OperationKind::NewSession);
        /// assert_eq!(operation.effects().creates, Some(Scope::Session));
        /// ```
        #[derive(Clone, Debug)]
        #[non_exhaustive]
        #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
        #[cfg_attr(feature = "serde", serde(deny_unknown_fields))]
        #[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
        #[cfg_attr(feature = "schema", schemars(description = "One recorded operation.\n\nA plan holds these rather than boxed trait objects: the set of commands is\nclosed, so an enum keeps a plan allocation-free per step, `Clone`, and\ninspectable without downcasting."))]
        pub enum Op {
            $(
                $(#[$meta])*
                $variant($operation),
            )+
        }

        /// Which operation a result describes, without retaining its arguments.
        ///
        /// # Examples
        ///
        /// ```
        /// use libtmux_core::plan::{NewSession, OperationKind, Plan};
        ///
        /// let mut plan = Plan::new();
        /// plan.add(NewSession::new("work"));
        /// assert_eq!(plan.steps()[0].kind(), OperationKind::NewSession);
        /// assert_eq!(OperationKind::NewSession.name(), "new-session");
        /// ```
        #[derive(Clone, Copy, Debug, Eq, PartialEq)]
        #[non_exhaustive]
        pub enum OperationKind {
            $(
                $(#[$meta])*
                $variant,
            )+
        }

        impl OperationKind {
            /// Every kind, in the order the plan grammar declares them.
            ///
            /// A consumer projecting this set into a schema reads it from here
            /// rather than restating it, which is what keeps the two from
            /// drifting as operations are added.
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            /// The tmux subcommand this operation runs.
            #[must_use]
            pub const fn name(self) -> &'static str {
                match self {
                    $(Self::$variant => $name,)+
                }
            }

            /// How this operation directly affects tmux objects.
            ///
            /// # Examples
            ///
            /// ```
            /// use libtmux_core::plan::{OperationKind, Safety};
            ///
            /// assert_eq!(OperationKind::CapturePane.safety(), Safety::ReadOnly);
            /// assert_eq!(OperationKind::KillPane.safety(), Safety::Destructive);
            /// ```
            #[must_use]
            pub const fn safety(self) -> Safety {
                match self {
                    $(Self::$variant => <$operation as Operation>::SAFETY,)+
                }
            }

            /// Find an operation kind by its externally tagged serde name.
            ///
            /// # Examples
            ///
            /// ```
            /// use libtmux_core::plan::OperationKind;
            ///
            /// assert_eq!(
            ///     OperationKind::from_wire_name("CapturePane"),
            ///     Some(OperationKind::CapturePane),
            /// );
            /// assert_eq!(OperationKind::from_wire_name("Unknown"), None);
            /// ```
            #[cfg(feature = "serde")]
            #[must_use]
            pub fn from_wire_name(name: &str) -> Option<Self> {
                match name {
                    $(stringify!($variant) => Some(Self::$variant),)+
                    _ => None,
                }
            }

            const fn effects(self) -> Effects {
                match self {
                    $(Self::$variant => <$operation as Operation>::EFFECTS,)+
                }
            }
        }

        impl Op {
            /// Which operation this is, without exposing its arguments.
            #[must_use]
            pub const fn kind(&self) -> OperationKind {
                match self {
                    $(Self::$variant(_) => OperationKind::$variant,)+
                }
            }

            /// What this operation does to tmux state.
            #[must_use]
            pub const fn effects(&self) -> Effects {
                self.kind().effects()
            }

            /// How this operation directly affects tmux objects.
            #[must_use]
            pub const fn safety(&self) -> Safety {
                self.kind().safety()
            }
        }
    };
}

operation_set! {
    /// Create a session.
    NewSession(NewSession) => "new-session",
    /// Create a window.
    NewWindow(NewWindow) => "new-window",
    /// Split a window into a new pane.
    SplitWindow(SplitWindow) => "split-window",
    /// Send text or keys to a pane.
    SendKeys(SendKeys) => "send-keys",
    /// Make a pane active.
    SelectPane(SelectPane) => "select-pane",
    /// Make a window active.
    SelectWindow(SelectWindow) => "select-window",
    /// Rename a window.
    RenameWindow(RenameWindow) => "rename-window",
    /// Set a tmux option.
    SetOption(SetOption) => "set-option",
    /// Set a variable in a session's environment.
    SetEnvironment(SetEnvironment) => "set-environment",
    /// Rearrange a window's panes.
    SelectLayout(SelectLayout) => "select-layout",
    /// Capture a pane's contents.
    CapturePane(CapturePane) => "capture-pane",
    /// Destroy a pane.
    KillPane(KillPane) => "kill-pane",
    /// Destroy a window.
    KillWindow(KillWindow) => "kill-window",
    /// Wait before the next operation runs.
    Pause(Pause) => "run-shell",
}

impl Op {
    /// The tmux subcommand this operation runs.
    #[must_use]
    pub const fn name(&self) -> &'static str {
        self.kind().name()
    }

    /// Whether this operation may share a tmux invocation with its neighbours.
    ///
    /// The compile-time answer is [`Chainable`]; this is the same answer for a
    /// planner, which works over recorded operations rather than typed ones.
    #[must_use]
    pub const fn is_chainable(&self) -> bool {
        // An operation that reads output cannot fold: its lines would be
        // indistinguishable from a neighbour's in one merged stdout. Nor can
        // one that creates an object, because the id it prints is read back by
        // position.
        !self.effects().reads_output && self.effects().creates.is_none()
    }

    /// Which of this operation's created objects is the pane it left active.
    ///
    /// `None` when it creates nothing, or creates without taking focus. The
    /// `{marked}` fold marks the *active* pane, so an operation that does not
    /// leave its own pane active cannot be folded with what decorates it: the
    /// mark would land on whichever pane was already there.
    #[doc(hidden)]
    #[must_use]
    pub const fn focused_pane(&self) -> Option<Part> {
        match self {
            Self::SplitWindow(op) if op.focuses() => Some(Part::Created),
            Self::NewWindow(op) if op.focuses() => Some(Part::FirstPane),
            _ => None,
        }
    }

    /// Whether this step's own recorded arguments cannot render as one tmux
    /// invocation, independent of anything another step did.
    ///
    /// This is the other half of what [`Plan::validate`] checks: `slots`
    /// catches an invalid dependency *between* steps, this catches a step
    /// whose own fields conflict.
    fn self_conflict(&self) -> Option<PlanValidationErrorKind> {
        match self {
            Self::SendKeys(op) if op.text_conflicts_with_keys() => {
                Some(PlanValidationErrorKind::SendKeysTextWithKeys)
            }
            _ => None,
        }
    }

    /// The targets this operation resolves before it can render.
    fn slots(&self) -> [Option<SlotUse>; 2] {
        match self {
            Self::NewSession(_) | Self::Pause(_) => [None, None],
            Self::NewWindow(op) => [op.target.slot(), None],
            Self::SplitWindow(op) => [op.target.slot(), None],
            Self::SendKeys(op) => [op.target.slot(), None],
            Self::SelectPane(op) => [op.target.slot(), None],
            Self::SelectWindow(op) => [op.target.slot(), None],
            Self::RenameWindow(op) => [op.target.slot(), None],
            Self::SetOption(op) => [op.target(), None],
            Self::SetEnvironment(op) => [op.target.slot(), None],
            Self::SelectLayout(op) => [op.target.slot(), None],
            Self::CapturePane(op) => [op.target.slot(), None],
            Self::KillPane(op) => [op.target.slot(), None],
            Self::KillWindow(op) => [op.target.slot(), None],
        }
    }

    #[cfg(feature = "serde")]
    fn rebind_slots(&mut self, producers: &[Option<ProducerIdentity>]) {
        match self {
            Self::NewSession(_) | Self::Pause(_) => {}
            Self::NewWindow(op) => op.target.rebind(producers),
            Self::SplitWindow(op) => op.target.rebind(producers),
            Self::SendKeys(op) => op.target.rebind(producers),
            Self::SelectPane(op) => op.target.rebind(producers),
            Self::SelectWindow(op) => op.target.rebind(producers),
            Self::RenameWindow(op) => op.target.rebind(producers),
            Self::SetOption(op) => op.rebind_slots(producers),
            Self::SetEnvironment(op) => op.target.rebind(producers),
            Self::SelectLayout(op) => op.target.rebind(producers),
            Self::CapturePane(op) => op.target.rebind(producers),
            Self::KillPane(op) => op.target.rebind(producers),
            Self::KillWindow(op) => op.target.rebind(producers),
        }
    }

    fn output_scope(&self, part: Part) -> Option<Scope> {
        let created = self.effects().creates?;
        match (part, created) {
            (Part::Created, scope) => Some(scope),
            (Part::FirstWindow, Scope::Session) => Some(Scope::Window),
            (Part::FirstPane, Scope::Session | Scope::Window) => Some(Scope::Pane),
            _ => None,
        }
    }

    /// Where a step tells tmux to keep an option, for the steps that write one.
    #[doc(hidden)]
    #[must_use]
    pub fn declared_option_scope(&self) -> Option<(&std::ffi::OsStr, crate::OptionScope)> {
        match self {
            Self::SetOption(op) => op.declared_scope(),
            _ => None,
        }
    }

    /// The receipt kind produced by this creating operation.
    #[doc(hidden)]
    #[must_use]
    pub const fn creation_kind(&self) -> Option<crate::CreationKind> {
        match self {
            Self::NewSession(_) => Some(crate::CreationKind::Session),
            Self::NewWindow(_) => Some(crate::CreationKind::Window),
            Self::SplitWindow(_) => Some(crate::CreationKind::Pane),
            _ => None,
        }
    }

    /// Render creation with the driver-supplied nonce projection.
    #[doc(hidden)]
    pub fn render_creation(
        &self,
        resolve: &dyn Fn(usize, Part) -> Option<OsString>,
        projection: &str,
    ) -> Option<Command> {
        match self {
            Self::NewSession(op) => Some(Command::new_session(op, projection)),
            Self::NewWindow(op) => op.render_with_projection(resolve, projection),
            Self::SplitWindow(op) => op.render_with_projection(resolve, projection),
            _ => None,
        }
    }

    /// Lower this operation into the tmux command that performs it.
    ///
    /// `resolve` supplies the concrete id for a target that names an earlier
    /// step, and `capture` asks a creating operation to print what it made.
    #[doc(hidden)]
    pub fn render(&self, resolve: &dyn Fn(usize, Part) -> Option<OsString>) -> Option<Command> {
        match self {
            Self::NewSession(op) => Some(Command::new_session(op, NewSession::RECEIPT_FORMAT)),
            Self::NewWindow(op) => op.render(resolve),
            Self::SplitWindow(op) => op.render(resolve),
            Self::SendKeys(op) => op.render(resolve),
            Self::SelectPane(op) => op.render(resolve),
            Self::SelectWindow(op) => op.render(resolve),
            Self::RenameWindow(op) => op.render(resolve),
            Self::SetOption(op) => op.render(resolve),
            Self::SetEnvironment(op) => op.render(resolve),
            Self::SelectLayout(op) => op.render(resolve),
            Self::CapturePane(op) => op.render(resolve),
            Self::KillPane(op) => op.render(resolve),
            Self::KillWindow(op) => op.render(resolve),
            Self::Pause(op) => Some(op.render()),
        }
    }
}

/// Operations recorded but not yet run.
///
/// # Examples
///
/// ```
/// use libtmux_core::plan::{Plan, RenameWindow, SendKeys};
/// use libtmux_core::{PaneId, WindowId};
///
/// let mut plan = Plan::new();
/// plan.add(SendKeys::new("%1".parse::<PaneId>()?).text("clear").enter());
/// plan.add(RenameWindow::new("@1".parse::<WindowId>()?, "ready"));
///
/// // Nothing has run: the plan can be read first.
/// let rendered = plan.preview();
/// assert_eq!(rendered.len(), 2);
/// assert!(rendered[0].as_ref().is_some_and(|c| c.summary().to_string().contains("send-keys")));
/// # Ok::<(), libtmux_core::IdParseError>(())
/// ```
#[derive(Clone, Default)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(with = "Vec<Op>"))]
// A plan is its steps, so it reads as a list rather than an object wrapping
// one. That is the shape a plan written by hand wants.
pub struct Plan {
    steps: Vec<Op>,
    producers: Vec<Option<ProducerIdentity>>,
}

impl fmt::Debug for Plan {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Plan")
            .field("steps", &self.steps)
            .finish_non_exhaustive()
    }
}

impl Plan {
    /// Start an empty plan.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            steps: Vec::new(),
            producers: Vec::new(),
        }
    }

    /// Record one operation and return a handle to what it creates.
    ///
    /// # Examples
    ///
    /// ```
    /// use libtmux_core::plan::{Plan, SplitWindow};
    /// use libtmux_core::WindowId;
    ///
    /// let mut plan = Plan::new();
    /// let pane = plan.add(SplitWindow::new("@1".parse::<WindowId>()?));
    /// assert_eq!(pane.step(), 0);
    /// # Ok::<(), libtmux_core::IdParseError>(())
    /// ```
    pub fn add<O: Operation>(&mut self, operation: O) -> O::Creates {
        let index = self.steps.len();
        self.steps.push(operation.into());
        self.producers
            .push(O::EFFECTS.creates.map(|_| ProducerIdentity::fresh()));
        O::Creates::from_step(index, self)
    }

    /// Record an operation that is allowed to share a tmux invocation.
    ///
    /// Identical to [`Plan::add`] except that the compiler rejects an
    /// operation whose output could not be told apart from its neighbours'.
    /// Use it to say that intent at the call site; a folding [`Planner`]
    /// reaches the same grouping on its own.
    ///
    /// # Examples
    ///
    /// ```
    /// use libtmux_core::plan::{Plan, SendKeys};
    /// use libtmux_core::PaneId;
    ///
    /// let mut plan = Plan::new();
    /// plan.chain(SendKeys::new("%1".parse::<PaneId>()?).text("make").enter());
    /// # Ok::<(), libtmux_core::IdParseError>(())
    /// ```
    pub fn chain<O: Chainable>(&mut self, operation: O) -> O::Creates {
        self.add(operation)
    }

    /// The recorded operations, in order.
    #[must_use]
    pub fn steps(&self) -> &[Op] {
        &self.steps
    }

    /// How many operations are recorded.
    #[must_use]
    pub fn len(&self) -> usize {
        self.steps.len()
    }

    /// Whether nothing is recorded.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }

    /// Check every step before a run can change tmux state.
    ///
    /// # Errors
    ///
    /// Returns an error when a slot names an absent or non-earlier step, when
    /// that step does not produce the required tmux object, or when a step's
    /// own arguments cannot render as one tmux command -- such as
    /// [`SendKeys`] carrying literal text together with named keys.
    pub fn validate(&self) -> Result<(), PlanValidationError> {
        for (step, operation) in self.steps.iter().enumerate() {
            if let Some(kind) = operation.self_conflict() {
                return Err(PlanValidationError::new(
                    step,
                    step,
                    kind,
                    Scope::Pane,
                    None,
                ));
            }
            for slot_use in operation.slots().into_iter().flatten() {
                let Some(source) = self.steps.get(slot_use.source_step) else {
                    return Err(PlanValidationError::new(
                        step,
                        slot_use.source_step,
                        PlanValidationErrorKind::SourceMissing,
                        slot_use.expected_scope,
                        None,
                    ));
                };
                if slot_use.source_step >= step {
                    return Err(PlanValidationError::new(
                        step,
                        slot_use.source_step,
                        PlanValidationErrorKind::SourceNotEarlier,
                        slot_use.expected_scope,
                        source.output_scope(slot_use.part),
                    ));
                }

                let Some(source_scope) = source.output_scope(slot_use.part) else {
                    return Err(PlanValidationError::new(
                        step,
                        slot_use.source_step,
                        PlanValidationErrorKind::SourceOutputMissing,
                        slot_use.expected_scope,
                        None,
                    ));
                };
                if source_scope != slot_use.expected_scope {
                    return Err(PlanValidationError::new(
                        step,
                        slot_use.source_step,
                        PlanValidationErrorKind::SourceScopeMismatch,
                        slot_use.expected_scope,
                        Some(source_scope),
                    ));
                }
                let provenance_matches = self
                    .producers
                    .get(slot_use.source_step)
                    .and_then(Option::as_ref)
                    .is_some_and(|producer| producer.matches(slot_use.producer));
                if !provenance_matches {
                    return Err(PlanValidationError::new(
                        step,
                        slot_use.source_step,
                        PlanValidationErrorKind::SourceProvenanceMismatch,
                        slot_use.expected_scope,
                        Some(source_scope),
                    ));
                }
            }
        }
        Ok(())
    }

    /// Render every operation without running any of them.
    ///
    /// An operation whose target is an object no earlier step has created yet
    /// renders as `None`: it needs an id that only exists once the plan runs.
    /// [`Self::preview_with`] shows that dependency and its invocation group.
    #[must_use]
    pub fn preview(&self) -> Vec<Option<Command>> {
        self.steps
            .iter()
            .map(|op| op.render(&|_, _| None))
            .collect()
    }

    /// Describe each planned invocation without dispatching or retaining arguments.
    ///
    /// A target drawn from an earlier operation appears as a slot dependency.
    /// Operations with concrete targets carry a [`crate::CommandSummary`].
    /// The chosen planner supplies the groups and their reasons.
    ///
    /// # Errors
    ///
    /// Rejects an invalid dependency before constructing the preview.
    ///
    /// # Examples
    ///
    /// ```
    /// use libtmux_core::plan::{NewSession, NewWindow, Part, Plan, Planner, Scope};
    ///
    /// let mut plan = Plan::new();
    /// let session = plan.add(NewSession::new("work"));
    /// plan.add(NewWindow::new(session).name("editor"));
    /// let preview = plan.preview_with(Planner::Sequential)?;
    /// let dependency = &preview[1].operations()[0].dependencies()[0];
    /// assert_eq!(dependency.source_step(), session.step());
    /// assert_eq!(dependency.part(), Part::Created);
    /// assert_eq!(dependency.scope(), Scope::Session);
    /// # Ok::<(), libtmux_core::plan::PlanValidationError>(())
    /// ```
    pub fn preview_with(
        &self,
        planner: Planner,
    ) -> Result<Vec<InvocationPreview>, PlanValidationError> {
        self.validate()?;
        Ok(planner
            .explain(self)
            .into_iter()
            .map(|(step, reason)| InvocationPreview::new(self, step, reason))
            .collect())
    }
}

#[cfg(feature = "serde")]
impl serde::Serialize for Plan {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::Error as _;

        self.validate().map_err(S::Error::custom)?;
        serde::Serialize::serialize(&self.steps, serializer)
    }
}

#[cfg(feature = "serde")]
impl<'de> serde::Deserialize<'de> for Plan {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error as _;

        let plan = Self {
            steps: Vec::<Op>::deserialize(deserializer)?,
            producers: Vec::new(),
        };
        let mut plan = plan;
        plan.producers = plan
            .steps
            .iter()
            .map(|operation| {
                operation
                    .effects()
                    .creates
                    .map(|_| ProducerIdentity::fresh())
            })
            .collect();
        for operation in &mut plan.steps {
            operation.rebind_slots(&plan.producers);
        }
        plan.validate().map_err(D::Error::custom)?;
        Ok(plan)
    }
}

/// Every recorded layout, paired with the panes its window will hold.
///
/// The count is a floor: the window's own pane, plus the splits the plan adds
/// to it beforehand. tmux refuses a tree with fewer cells than panes, so a
/// floor can miss such a refusal but never invent one -- a window the plan did
/// not build may already hold more panes than the plan can see.
pub fn layouts(steps: &[Op]) -> impl Iterator<Item = (&std::ffi::OsStr, usize)> {
    steps.iter().enumerate().filter_map(|(step, op)| match op {
        Op::SelectLayout(layout) => {
            Some((layout.layout(), panes_in(&steps[..step], &layout.target)))
        }
        _ => None,
    })
}

fn panes_in(before: &[Op], window: &WindowTarget) -> usize {
    // A split may target a pane an earlier step made, not just the window,
    // so track which pane identities (creating step, which output) trace
    // back to this window, seeded from its own implicit first pane.
    let mut known: Vec<(usize, Part)> = window
        .slot()
        .map(|first| (first.source_step, Part::FirstPane))
        .into_iter()
        .collect();
    let mut panes = 1;
    for (step, op) in before.iter().enumerate() {
        match op {
            Op::SplitWindow(split) => {
                let belongs = match &split.target {
                    SplitTarget::Window(target) => target == window,
                    SplitTarget::Pane(pane) => pane
                        .slot()
                        .is_some_and(|slot| known.contains(&(slot.source_step, slot.part))),
                };
                if belongs {
                    panes += 1;
                    known.push((step, Part::Created));
                }
            }
            // Attributing a killed pane to a window would need tmux, so a plan
            // that kills one first falls back to the floor rather than risk
            // refusing a layout that fits.
            Op::KillPane(_) => return 1,
            _ => {}
        }
    }
    panes
}
