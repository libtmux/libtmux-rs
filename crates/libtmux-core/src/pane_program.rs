use std::ffi::{OsStr, OsString};
use std::{fmt, io};

use crate::{Command, Operand};

/// An executable and its literal arguments for a tmux pane.
///
/// The pane resolves the executable through its working directory or search
/// path. Arguments are passed as distinct operating-system strings, including
/// empty ones. NUL bytes cannot be passed to a process. The executable and
/// arguments are redacted in command diagnostics. A creation receipt identifies
/// the pane. The program may exit before you observe it.
///
/// The subprocess transport accepts operating-system strings. A command sent
/// directly over a control connection must fit one UTF-8 record. Such a command
/// refuses arguments containing non-UTF-8 bytes, carriage returns or newlines.
///
/// # Examples
///
/// ```
/// use libtmux_core::{NewSession, PaneProgram};
///
/// let program = PaneProgram::new("sleep")?.arg("30");
/// let request = NewSession::new("work").program(program);
/// let operands = request.operands("format");
/// assert_eq!(operands[7].as_os_str(), "sleep");
/// assert_eq!(operands[8].as_os_str(), "30");
/// # Ok::<(), std::io::Error>(())
/// ```
#[derive(Clone, Eq, PartialEq)]
#[must_use]
pub struct PaneProgram {
    pub(crate) executable: OsString,
    pub(crate) arguments: Vec<OsString>,
}

impl PaneProgram {
    /// Describe an executable that takes no arguments.
    ///
    /// With no arguments, tmux starts `/usr/bin/env`, which replaces itself
    /// with the executable. `env` would take a name that contains `=` for a
    /// variable, and `nice -n 0` starts that one. Both pass the environment
    /// on as it is. The name is passed as data.
    ///
    /// # Errors
    ///
    /// Returns `InvalidInput` for an empty name, a NUL byte or a leading
    /// hyphen. Use a path such as `./-name` for a name beginning with a hyphen.
    pub fn new(executable: impl Into<OsString>) -> io::Result<Self> {
        let executable = executable.into();
        let bytes = executable.as_encoded_bytes();
        if bytes.is_empty() || bytes.contains(&0) || bytes.starts_with(b"-") {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "pane executable needs a nonempty name without NUL or a leading hyphen",
            ));
        }
        Ok(Self {
            executable,
            arguments: Vec::new(),
        })
    }

    /// Append one argument, preserving its word boundary.
    pub fn arg(mut self, argument: impl Into<OsString>) -> Self {
        self.arguments.push(argument.into());
        self
    }

    /// Append arguments in iteration order.
    pub fn args(mut self, arguments: impl IntoIterator<Item = impl Into<OsString>>) -> Self {
        self.arguments.extend(arguments.into_iter().map(Into::into));
        self
    }
}

impl fmt::Debug for PaneProgram {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PaneProgram")
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Eq, PartialEq)]
pub(crate) enum PaneCommand {
    Shell(OsString),
    Program(PaneProgram),
}

impl PaneCommand {
    fn words(&self) -> impl Iterator<Item = &OsStr> {
        // tmux runs one word through default-shell -c and uses execvp for
        // multiple words. A launcher keeps the executable out of shell source
        // while supplying exactly zero arguments to it. It is not a shell,
        // which drops variables whose names it cannot use.
        const LAUNCHER: &[&str] = &["/usr/bin/env"];
        const LAUNCHER_FOR_EQUALS: &[&str] = &["nice", "-n", "0"];
        let (prefix, executable, arguments) = match self {
            Self::Shell(command) => (&[][..], command, &[][..]),
            Self::Program(program) => (
                if !program.arguments.is_empty() {
                    &[]
                } else if program.executable.as_encoded_bytes().contains(&b'=') {
                    LAUNCHER_FOR_EQUALS
                } else {
                    LAUNCHER
                },
                &program.executable,
                program.arguments.as_slice(),
            ),
        };
        prefix
            .iter()
            .map(OsStr::new)
            .chain([executable.as_os_str()])
            .chain(arguments.iter().map(OsString::as_os_str))
    }

    pub(crate) fn append_to(&self, command: Command) -> Command {
        self.words().fold(command.arg("--"), Command::sensitive_arg)
    }

    pub(crate) fn operands(&self) -> impl Iterator<Item = Operand> + '_ {
        std::iter::once(Operand::flag("--")).chain(self.words().map(Operand::sensitive))
    }
}
