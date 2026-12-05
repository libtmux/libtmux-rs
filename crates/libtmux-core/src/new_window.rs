use std::ffi::{OsStr, OsString};
use std::fmt;

use crate::pane_program::PaneCommand;
use crate::{Command, CreationNonce, PaneProgram, SessionKey, TmuxArg};

/// A detached window request shared by plans and native clients.
///
/// Ordinary names and directories are literal. Environment values and the
/// shell command remain sensitive command operands.
///
/// # Examples
///
/// ```
/// use libtmux_core::NewWindow;
/// let request = NewWindow::new("build#{literal}").command("exec sleep 30");
/// assert!(!format!("{request:?}").contains("sleep"));
/// ```
#[derive(Clone, Eq, PartialEq)]
#[must_use = "a request has no effect until a transport submits it"]
pub struct NewWindow {
    name: Option<TmuxArg>,
    start_directory: Option<TmuxArg>,
    pub(crate) command: Option<PaneCommand>,
    index: Option<i64>,
    placement: Option<WindowPlacement>,
    environment: Vec<(OsString, OsString)>,
    replace_existing: bool,
    select: bool,
}

/// Where a new window goes relative to its target index.
///
/// # Examples
///
/// ```
/// use libtmux_core::{CreationNonce, NewSession, NewWindow, WindowPlacement};
///
/// let created = NewSession::new("work")
///     .decode("/example/socket".as_ref(), b"123 456 %7 $8 @9\n")?;
/// let request = NewWindow::new("editor")
///     .index(2)
///     .placement(WindowPlacement::Before);
/// let arguments = request.ordinary_arguments(
///     &created.session_key(), CreationNonce::from_bytes([0x42; 16]),
/// );
/// assert!(arguments.iter().any(|argument| argument == "-b"));
/// assert!(arguments.iter().any(|argument| argument == "$8:2"));
/// # Ok::<(), libtmux_core::Error>(())
/// ```
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum WindowPlacement {
    /// Insert before the target index, shifting existing windows.
    Before,
    /// Insert after the target index.
    After,
}

impl NewWindow {
    /// Describe a detached window whose name tmux chooses.
    pub const fn unnamed() -> Self {
        Self {
            name: None,
            start_directory: None,
            command: None,
            index: None,
            placement: None,
            environment: Vec::new(),
            replace_existing: false,
            select: false,
        }
    }

    /// Describe a window with a literal name, or explicit format expansion.
    pub fn new(name: impl Into<TmuxArg>) -> Self {
        Self {
            name: Some(name.into()),
            ..Self::unnamed()
        }
    }

    /// Set a literal working directory, or opt into expansion with `TmuxArg`.
    pub fn start_directory(mut self, directory: impl Into<TmuxArg>) -> Self {
        self.start_directory = Some(directory.into());
        self
    }

    /// Run a sensitive shell command instead of the default shell.
    ///
    /// Use [`Self::program`] to pass a literal executable and arguments.
    pub fn command(mut self, command: impl Into<OsString>) -> Self {
        self.command = Some(PaneCommand::Shell(command.into()));
        self
    }

    /// Run an executable with literal arguments in the new window's first pane.
    ///
    /// Replaces a previous [shell command](Self::command) or program.
    pub fn program(mut self, program: PaneProgram) -> Self {
        self.command = Some(PaneCommand::Program(program));
        self
    }

    /// Create at this index rather than the first free index.
    pub fn index(mut self, index: impl Into<i64>) -> Self {
        self.index = Some(index.into());
        self
    }

    /// Insert before or after the target index.
    pub const fn placement(mut self, placement: WindowPlacement) -> Self {
        self.placement = Some(placement);
        self
    }

    /// Set a sensitive environment assignment for the new process.
    pub fn environment(mut self, name: impl Into<OsString>, value: impl Into<OsString>) -> Self {
        self.environment.push((name.into(), value.into()));
        self
    }

    /// Replace an existing window at the requested index.
    pub const fn replace_existing(mut self) -> Self {
        self.replace_existing = true;
        self
    }

    /// Leave the new window active in the target session.
    pub const fn select(mut self) -> Self {
        self.select = true;
        self
    }

    /// Encode a command after a plan or driver has resolved the session ID.
    #[doc(hidden)]
    pub fn command_for_target(&self, session: &OsStr, projection: &str) -> Command {
        let mut target = session.to_owned();
        target.push(":");
        if let Some(index) = self.index {
            target.push(index.to_string());
        }
        let mut command = Command::new("new-window")
            .arg("-P")
            .arg("-F")
            .arg(projection)
            .arg("-t")
            .arg(target);
        if !self.select {
            command = command.arg("-d");
        }
        match self.placement {
            Some(WindowPlacement::Before) => command = command.arg("-b"),
            Some(WindowPlacement::After) => command = command.arg("-a"),
            None => {}
        }
        if self.replace_existing {
            command = command.arg("-k");
        }
        if let Some(name) = &self.name {
            command = command.arg("-n").arg(name.as_os_str());
        }
        if let Some(directory) = &self.start_directory {
            command = command.arg("-c").arg(directory.as_os_str());
        }
        for (name, value) in &self.environment {
            command = command
                .arg("-e")
                .sensitive_arg(crate::assignment(name, value));
        }
        if let Some(process) = &self.command {
            command = process.append_to(command);
        }
        command
    }

    /// Encode non-starting creation guarded by the observed daemon generation.
    #[cfg(any(unix, windows))]
    #[must_use]
    pub fn ordinary_arguments(&self, session: &SessionKey, nonce: CreationNonce) -> Vec<OsString> {
        let command =
            self.command_for_target(OsStr::new(session.id().as_ref()), &nonce.projection());
        crate::CommandChain::new(session.generation().queue_guard())
            .then(command)
            .into_argv(&["-N".into()])
            .0
    }
}

impl fmt::Debug for NewWindow {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("NewWindow")
            .field("has_name", &self.name.is_some())
            .field("has_start_directory", &self.start_directory.is_some())
            .field("has_command", &self.command.is_some())
            .field("environment_count", &self.environment.len())
            .field("index", &self.index)
            .field("placement", &self.placement)
            .field("replace_existing", &self.replace_existing)
            .field("select", &self.select)
            .finish()
    }
}

impl<T: Into<OsString>> From<T> for NewWindow {
    fn from(name: T) -> Self {
        Self::new(name.into())
    }
}
