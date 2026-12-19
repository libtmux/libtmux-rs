use std::ffi::{OsStr, OsString};
use std::fmt;

use crate::pane_program::PaneCommand;
use crate::{Command, CreationNonce, PaneKey, PaneProgram, SplitDirection, TmuxArg, WindowKey};

/// A detached pane split shared by plans and native clients.
///
/// # Examples
///
/// ```
/// use libtmux_core::{SplitDirection, SplitPane};
/// let request = SplitPane::new(SplitDirection::Right).command("exec sleep 30");
/// assert!(!format!("{request:?}").contains("sleep"));
/// ```
#[derive(Clone, Eq, PartialEq)]
#[must_use = "a request has no effect until a transport submits it"]
pub struct SplitPane {
    direction: SplitDirection,
    start_directory: Option<TmuxArg>,
    pub(crate) command: Option<PaneCommand>,
    size: Option<PaneSize>,
    environment: Vec<(OsString, OsString)>,
    full: bool,
    zoom: bool,
    select: bool,
}

/// The size requested for a newly split pane.
///
/// # Examples
///
/// ```
/// use libtmux_core::{CreationNonce, NewSession, PaneSize, SplitDirection, SplitPane};
///
/// let created = NewSession::new("work")
///     .decode("/example/socket".as_ref(), b"123 456 %7 $8 @9\n")?;
/// let request = SplitPane::new(SplitDirection::Right).size(PaneSize::Percent(35));
/// let arguments = request.ordinary_arguments(
///     created.pane(), CreationNonce::from_bytes([0x42; 16]),
/// );
/// assert!(arguments.iter().any(|argument| argument == "35%"));
/// # Ok::<(), libtmux_core::Error>(())
/// ```
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum PaneSize {
    /// A number of rows or columns along the split direction.
    Cells(u32),
    /// A percentage of the space being divided.
    Percent(u32),
}

impl fmt::Display for PaneSize {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cells(value) => write!(formatter, "{value}"),
            Self::Percent(value) => write!(formatter, "{value}%"),
        }
    }
}

impl SplitPane {
    /// Describe a split placing the new pane in this direction.
    pub const fn new(direction: SplitDirection) -> Self {
        Self {
            direction,
            start_directory: None,
            command: None,
            size: None,
            environment: Vec::new(),
            full: false,
            zoom: false,
            select: false,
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

    /// Run an executable with literal arguments in the new pane.
    ///
    /// Replaces a previous [shell command](Self::command) or program.
    pub fn program(mut self, program: PaneProgram) -> Self {
        self.command = Some(PaneCommand::Program(program));
        self
    }

    /// Set the new pane's size in cells or as a percentage.
    pub const fn size(mut self, size: PaneSize) -> Self {
        self.size = Some(size);
        self
    }

    /// Set a sensitive environment assignment for the new process.
    pub fn environment(mut self, name: impl Into<OsString>, value: impl Into<OsString>) -> Self {
        self.environment.push((name.into(), value.into()));
        self
    }

    /// Span the full window along the split axis.
    pub const fn full(mut self) -> Self {
        self.full = true;
        self
    }

    /// Zoom the newly created pane.
    pub const fn zoom(mut self) -> Self {
        self.zoom = true;
        self
    }

    /// Leave the new pane active.
    pub const fn select(mut self) -> Self {
        self.select = true;
        self
    }

    /// Encode a command after resolving its exact window or pane target.
    #[doc(hidden)]
    pub fn command_for_target(&self, target: &OsStr, projection: &str) -> Command {
        let (axis, before) = self.direction.flags();
        let mut command = Command::new("split-window")
            .arg("-P")
            .arg("-F")
            .arg(projection)
            .arg("-t")
            .arg(target)
            .arg(axis);
        if before {
            command = command.arg("-b");
        }
        if !self.select {
            command = command.arg("-d");
        }
        if self.full {
            command = command.arg("-f");
        }
        if self.zoom {
            command = command.arg("-Z");
        }
        if let Some(size) = self.size {
            command = command.arg("-l").arg(size.to_string());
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

    /// Encode a split of this exact generation-bound pane.
    #[cfg(any(unix, windows))]
    #[must_use]
    pub fn ordinary_arguments(&self, pane: &PaneKey, nonce: CreationNonce) -> Vec<OsString> {
        self.guarded_arguments(pane.generation(), OsStr::new(pane.id().as_ref()), nonce)
    }

    /// Encode a split of the observed window's active pane.
    #[cfg(any(unix, windows))]
    #[must_use]
    pub fn ordinary_window_arguments(
        &self,
        window: &WindowKey,
        nonce: CreationNonce,
    ) -> Vec<OsString> {
        self.guarded_arguments(window.generation(), OsStr::new(window.id().as_ref()), nonce)
    }

    #[cfg(any(unix, windows))]
    fn guarded_arguments(
        &self,
        generation: crate::ServerGeneration,
        target: &OsStr,
        nonce: CreationNonce,
    ) -> Vec<OsString> {
        crate::CommandChain::new(generation.queue_guard())
            .then(self.command_for_target(target, &nonce.projection()))
            .into_argv(&["-N".into()])
            .0
    }
}

impl fmt::Debug for SplitPane {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SplitPane")
            .field("direction", &self.direction)
            .field("has_start_directory", &self.start_directory.is_some())
            .field("has_command", &self.command.is_some())
            .field("size", &self.size)
            .field("environment_count", &self.environment.len())
            .field("full", &self.full)
            .field("zoom", &self.zoom)
            .field("select", &self.select)
            .finish()
    }
}

impl From<SplitDirection> for SplitPane {
    fn from(direction: SplitDirection) -> Self {
        Self::new(direction)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NewSession;

    #[test]
    fn pane_size_display_formats_cells_and_percent() {
        assert_eq!(PaneSize::Cells(24).to_string(), "24");
        assert_eq!(PaneSize::Percent(35).to_string(), "35%");
    }

    #[test]
    fn split_pane_encodes_flags_dir_env_and_redacts_debug() {
        let created = NewSession::new("work")
            .decode("/example/socket".as_ref(), b"123 456 %7 $8 @9\n")
            .expect("valid receipt");
        let nonce = CreationNonce::from_bytes([0x11; 16]);
        let request = SplitPane::from(SplitDirection::Above)
            .start_directory("/tmp/dir#1")
            .size(PaneSize::Cells(12))
            .environment("SECRET_KEY", "super-secret")
            .command("echo secret-cmd")
            .full()
            .zoom()
            .select();

        let debug = format!("{request:?}");
        assert!(!debug.contains("secret-cmd"));
        assert!(!debug.contains("super-secret"));
        assert!(debug.contains("has_start_directory: true"));
        assert!(debug.contains("has_command: true"));
        assert!(debug.contains("environment_count: 1"));
        assert!(debug.contains("full: true"));
        assert!(debug.contains("zoom: true"));
        assert!(debug.contains("select: true"));

        let argv = request.ordinary_arguments(created.pane(), nonce);
        for flag in ["-N", "-P", "-F", "-v", "-b", "-f", "-Z", "-l", "12", "-c"] {
            assert!(
                argv.iter().any(|arg| arg == flag),
                "missing flag {flag} in {argv:?}"
            );
        }
        assert!(argv.iter().any(|arg| arg == "/tmp/dir##1"));
        assert!(argv.iter().any(|arg| arg == "%7"));
        // `select()` omits `-d`.
        assert!(!argv.iter().any(|arg| arg == "-d"));
    }

    #[test]
    fn split_window_targets_window_and_program_replaces_command() {
        let created = NewSession::new("work")
            .decode("/example/socket".as_ref(), b"123 456 %7 $8 @9\n")
            .expect("valid receipt");
        let nonce = CreationNonce::from_bytes([0x22; 16]);
        let program = PaneProgram::new("awk")
            .expect("valid program")
            .args(["{print}", "#{pane_id}"]);
        let request = SplitPane::new(SplitDirection::Right)
            .command("ignored-shell")
            .program(program);

        let argv = request.ordinary_window_arguments(&created.window_key(), nonce);
        assert!(argv.iter().any(|arg| arg == "@9"));
        assert!(argv.iter().any(|arg| arg == "-d"));
        assert!(argv.iter().any(|arg| arg == "awk"));
        assert!(argv.iter().any(|arg| arg == "#{pane_id}"));
        assert!(!argv.iter().any(|arg| arg == "ignored-shell"));
    }
}
