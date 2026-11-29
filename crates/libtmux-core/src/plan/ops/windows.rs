//! Operations that make or address a window.

use crate::escape_format;
use std::ffi::OsString;
use std::fmt;

use super::{
    Chainable, Effects, Op, Operation, Safety, Scope, SessionTarget, Slot, WindowSlot, WindowTarget,
};
use super::{Resolver, WINDOW_FORMAT};
use crate::Command;

/// Create a window in a session.
///
/// # Examples
///
/// ```
/// use libtmux_core::plan::{NewSession, NewWindow, Plan, SendKeys};
///
/// let mut plan = Plan::new();
/// let session = plan.add(NewSession::new("work"));
/// let window = plan.add(NewWindow::new(session).name("editor"));
/// plan.add(SendKeys::new(window.pane()).text("vim").enter());
/// assert!(plan.validate().is_ok());
/// ```
#[derive(Clone)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(deny_unknown_fields))]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "schema",
    schemars(description = "Create a window in a session.")
)]
pub struct NewWindow {
    pub(crate) target: SessionTarget,
    #[cfg_attr(
        feature = "serde",
        serde(
            serialize_with = "crate::plan::wire::optional_argument",
            deserialize_with = "crate::plan::wire::parse_optional_argument"
        )
    )]
    #[cfg_attr(
        feature = "schema",
        schemars(with = "Option<crate::plan::wire::Argument>")
    )]
    name: Option<OsString>,
    #[cfg_attr(
        feature = "serde",
        serde(
            serialize_with = "crate::plan::wire::optional_argument",
            deserialize_with = "crate::plan::wire::parse_optional_argument"
        )
    )]
    #[cfg_attr(
        feature = "schema",
        schemars(with = "Option<crate::plan::wire::Argument>")
    )]
    start_directory: Option<OsString>,
    #[cfg_attr(
        feature = "serde",
        serde(
            serialize_with = "crate::plan::wire::optional_argument",
            deserialize_with = "crate::plan::wire::parse_optional_argument"
        )
    )]
    #[cfg_attr(
        feature = "schema",
        schemars(with = "Option<crate::plan::wire::Argument>")
    )]
    command: Option<OsString>,
    #[cfg_attr(
        feature = "serde",
        serde(
            serialize_with = "crate::plan::wire::pairs",
            deserialize_with = "crate::plan::wire::parse_pairs"
        )
    )]
    #[cfg_attr(
        feature = "schema",
        schemars(with = "Vec<(crate::plan::wire::Argument, crate::plan::wire::Argument)>")
    )]
    environment: Vec<(OsString, OsString)>,
    index: Option<u32>,
    focus: bool,
}

impl NewWindow {
    /// Create a detached window in this session.
    #[must_use]
    pub fn new(target: impl Into<SessionTarget>) -> Self {
        Self {
            target: target.into(),
            name: None,
            start_directory: None,
            command: None,
            environment: Vec::new(),
            index: None,
            focus: false,
        }
    }

    /// Place the window at this index rather than the next free one.
    #[must_use]
    pub const fn index(mut self, index: u32) -> Self {
        self.index = Some(index);
        self
    }

    /// Set a variable in the window's environment before it starts.
    #[must_use]
    pub fn environment(mut self, name: impl Into<OsString>, value: impl Into<OsString>) -> Self {
        self.environment.push((name.into(), value.into()));
        self
    }

    /// Leave the new window, and so its pane, active.
    ///
    /// A focused creation is what makes the `{marked}` fold available: the
    /// register the fold marks is the active pane.
    #[must_use]
    pub const fn focus(mut self) -> Self {
        self.focus = true;
        self
    }

    pub(crate) const fn focuses(&self) -> bool {
        self.focus
    }

    /// Name the window.
    ///
    /// The name is literal. Pass the original text; the plan escapes tmux
    /// format markers before dispatch.
    #[must_use]
    pub fn name(mut self, name: impl Into<OsString>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// Start the window's pane in this directory.
    ///
    /// The path is literal. Pass the original text; the plan escapes tmux
    /// format markers before dispatch.
    #[must_use]
    pub fn start_directory(mut self, directory: impl Into<OsString>) -> Self {
        self.start_directory = Some(directory.into());
        self
    }

    /// Run this instead of a shell in the window's pane.
    #[must_use]
    pub fn command(mut self, command: impl Into<OsString>) -> Self {
        self.command = Some(command.into());
        self
    }

    /// Borrow the shared request options after recording the plan target.
    #[doc(hidden)]
    pub fn request(&self) -> crate::NewWindow {
        let mut request = self
            .name
            .as_ref()
            .map_or_else(crate::NewWindow::unnamed, crate::NewWindow::new);
        if let Some(index) = self.index {
            request = request.index(index);
        }
        if let Some(directory) = &self.start_directory {
            request = request.start_directory(directory);
        }
        if let Some(command) = &self.command {
            request = request.command(command);
        }
        for (name, value) in &self.environment {
            request = request.environment(name, value);
        }
        if self.focus {
            request = request.select();
        }
        request
    }

    pub(crate) fn render_with_projection(
        &self,
        resolve: Resolver<'_>,
        projection: &str,
    ) -> Option<Command> {
        Some(
            self.request()
                .command_for_target(&self.target.token(resolve)?, projection),
        )
    }

    pub(crate) fn render(&self, resolve: Resolver<'_>) -> Option<Command> {
        self.render_with_projection(resolve, WINDOW_FORMAT)
    }
}

impl fmt::Debug for NewWindow {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("NewWindow")
            .field("target", &self.target)
            .field("has_name", &self.name.is_some())
            .field("has_start_directory", &self.start_directory.is_some())
            .field("has_command", &self.command.is_some())
            .field("environment_count", &self.environment.len())
            .field("index", &self.index)
            .field("focus", &self.focus)
            .finish()
    }
}

operation!(
    NewWindow,
    creates = Slot<WindowSlot>,
    effects = Effects {
        creates: Some(Scope::Window),
        ..Effects::MUTATING
    },
    safety = Safety::Mutating
);

/// Make a window the active one.
///
/// # Examples
///
/// ```
/// use libtmux_core::plan::{NewSession, NewWindow, Plan, SelectWindow};
///
/// let mut plan = Plan::new();
/// let session = plan.add(NewSession::new("work"));
/// let window = plan.add(NewWindow::new(session).name("editor"));
/// plan.add(SelectWindow::new(window));
/// assert!(plan.validate().is_ok());
/// ```
#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(deny_unknown_fields))]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "schema",
    schemars(description = "Make a window the active one.")
)]
pub struct SelectWindow {
    pub(crate) target: WindowTarget,
}

impl SelectWindow {
    /// Focus this window.
    #[must_use]
    pub fn new(target: impl Into<WindowTarget>) -> Self {
        Self {
            target: target.into(),
        }
    }

    pub(crate) fn render(&self, resolve: Resolver<'_>) -> Option<Command> {
        Some(
            Command::new("select-window")
                .arg("-t")
                .arg(self.target.token(resolve)?),
        )
    }
}

operation!(
    SelectWindow,
    creates = (),
    effects = Effects {
        idempotent: true,
        ..Effects::MUTATING
    },
    safety = Safety::Mutating,
    chainable
);

/// Rename a window.
///
/// # Examples
///
/// ```
/// use libtmux_core::WindowId;
/// use libtmux_core::plan::{Plan, RenameWindow};
///
/// let mut plan = Plan::new();
/// plan.add(RenameWindow::new("@0".parse::<WindowId>()?, "build#1"));
/// assert!(plan.validate().is_ok());
/// # Ok::<(), libtmux_core::IdParseError>(())
/// ```
#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(deny_unknown_fields))]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(description = "Rename a window."))]
pub struct RenameWindow {
    pub(crate) target: WindowTarget,
    #[cfg_attr(
        feature = "serde",
        serde(
            serialize_with = "crate::plan::wire::argument",
            deserialize_with = "crate::plan::wire::parse_argument"
        )
    )]
    #[cfg_attr(feature = "schema", schemars(with = "crate::plan::wire::Argument"))]
    name: OsString,
}

impl RenameWindow {
    /// Give this window a new name.
    ///
    /// The name is literal. Pass the original text; the plan escapes tmux
    /// format markers before dispatch.
    #[must_use]
    pub fn new(target: impl Into<WindowTarget>, name: impl Into<OsString>) -> Self {
        Self {
            target: target.into(),
            name: name.into(),
        }
    }

    pub(crate) fn render(&self, resolve: Resolver<'_>) -> Option<Command> {
        Some(
            Command::new("rename-window")
                .arg("-t")
                .arg(self.target.token(resolve)?)
                .arg("--")
                .arg(escape_format(&self.name)),
        )
    }
}

operation!(
    RenameWindow,
    creates = (),
    effects = Effects {
        idempotent: true,
        ..Effects::MUTATING
    },
    safety = Safety::Mutating,
    chainable
);

/// Destroy a window.
///
/// # Examples
///
/// Recording a kill performs no I/O:
///
/// ```
/// use libtmux_core::WindowId;
/// use libtmux_core::plan::{KillWindow, Op, Safety, WindowTarget};
///
/// let window: WindowId = "@7".parse()?;
/// let kill = KillWindow::new(window.clone());
/// assert!(matches!(kill.target(), WindowTarget::Id(id) if id == &window));
/// let recorded: Op = kill.into();
/// assert_eq!(recorded.safety(), Safety::Destructive);
/// # Ok::<(), libtmux_core::IdParseError>(())
/// ```
#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(deny_unknown_fields))]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(description = "Destroy a window."))]
pub struct KillWindow {
    pub(crate) target: WindowTarget,
}

impl KillWindow {
    /// Kill this window.
    #[must_use]
    pub fn new(target: impl Into<WindowTarget>) -> Self {
        Self {
            target: target.into(),
        }
    }

    /// The window this operation will destroy.
    #[must_use]
    pub const fn target(&self) -> &WindowTarget {
        &self.target
    }

    pub(crate) fn render(&self, resolve: Resolver<'_>) -> Option<Command> {
        Some(
            Command::new("kill-window")
                .arg("-t")
                .arg(self.target.token(resolve)?),
        )
    }
}

operation!(
    KillWindow,
    creates = (),
    effects = Effects {
        destructive: true,
        ..Effects::MUTATING
    },
    safety = Safety::Destructive,
    chainable
);

/// Rearrange a window's panes into a named or described layout.
///
/// Applied once the pane count is final: tmux rebalances a layout on the next
/// split, so applying it earlier is work the next split undoes.
/// Plan execution checks every layout before dispatching recorded operations;
/// constructing or previewing this operation performs no I/O.
///
/// # Examples
///
/// ```
/// use libtmux_core::WindowId;
/// use libtmux_core::plan::{Plan, SelectLayout, SplitWindow};
///
/// let window: WindowId = "@0".parse()?;
/// let mut plan = Plan::new();
/// plan.add(SplitWindow::new(window.clone()));
/// plan.add(SelectLayout::new(window, "tiled"));
/// assert!(plan.validate().is_ok());
/// # Ok::<(), libtmux_core::IdParseError>(())
/// ```
#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(deny_unknown_fields))]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "schema",
    schemars(
        description = "Rearrange a window's panes into a named or described layout.\n\nApplied once the pane count is final: tmux rebalances a layout on the next\nsplit, so applying it earlier is work the next split undoes.\nPlan execution checks every layout before dispatching recorded operations;\nconstructing or previewing this operation performs no I/O."
    )
)]
pub struct SelectLayout {
    pub(crate) target: WindowTarget,
    #[cfg_attr(
        feature = "serde",
        serde(
            serialize_with = "crate::plan::wire::argument",
            deserialize_with = "crate::plan::wire::parse_argument"
        )
    )]
    #[cfg_attr(feature = "schema", schemars(with = "crate::plan::wire::Argument"))]
    pub(crate) layout: OsString,
}

impl SelectLayout {
    /// Lay this window out.
    #[must_use]
    pub fn new(target: impl Into<WindowTarget>, layout: impl Into<OsString>) -> Self {
        Self {
            target: target.into(),
            layout: layout.into(),
        }
    }

    pub(crate) fn render(&self, resolve: Resolver<'_>) -> Option<Command> {
        Some(
            Command::new("select-layout")
                .arg("-t")
                .arg(self.target.token(resolve)?)
                .arg("--")
                .arg(self.layout.clone()),
        )
    }

    /// The layout value this operation would send, unvalidated.
    ///
    /// `render` has no server to check it against; the validation lives in
    /// the executor, before the plan's first command, which is
    /// what this exists for.
    pub(crate) fn layout(&self) -> &std::ffi::OsStr {
        &self.layout
    }
}

operation!(
    SelectLayout,
    creates = (),
    effects = Effects {
        idempotent: true,
        ..Effects::MUTATING
    },
    safety = Safety::Mutating,
    chainable
);
