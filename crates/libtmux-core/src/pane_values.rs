use crate::driver::Error;
use crate::{Command, TmuxText, TmuxVersion};
use std::fmt;

/// What came of waiting for a pane to do something.
///
/// Running out of time is an outcome rather than an error, because a caller
/// retries "it has not happened yet" and "tmux could not be reached"
/// differently, and an error kind would make them look alike.
///
/// # Examples
///
/// ```
/// use libtmux_core::PaneWait;
///
/// assert_ne!(PaneWait::TimedOut, PaneWait::Dead);
/// ```
#[must_use = "the pane wait may return Arrived, Dead, or TimedOut"]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
#[non_exhaustive]
pub enum PaneWait {
    /// What was waited for happened.
    Arrived,
    /// The pane's process ended before it happened. Waiting longer cannot
    /// change the answer, which is why this is not a timeout.
    Dead,
    /// The time ran out with the pane still alive.
    TimedOut,
}

/// The exit evidence tmux retained for a pane, or why the wait stopped.
///
/// # Examples
///
/// ```
/// use libtmux_core::PaneExit;
///
/// let signal = PaneExit::Signalled("15".into());
/// assert_ne!(signal, PaneExit::Exited(143));
/// ```
#[must_use = "the pane may have exited, disappeared, or reached the wait deadline"]
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
#[non_exhaustive]
pub enum PaneExit {
    /// The pane process exited with this `pane_dead_status`, including zero.
    Exited(u8),
    /// The signal tmux reported in `pane_dead_signal`, in its original spelling.
    Signalled(TmuxText),
    /// The daemon no longer has this pane. Its exit status is unavailable.
    Gone,
    /// No complete exit report or pane removal was observed in time.
    TimedOut,
}

/// How far back a capture reaches, and in what form.
///
/// Line numbers follow tmux: zero is the top of the visible screen, negative
/// numbers are scrollback, and positive numbers run down the screen.
///
/// # Examples
///
/// ```
/// use libtmux_core::CaptureOptions;
///
/// let history = CaptureOptions::history().start(-200).join_wrapped();
/// assert_ne!(history, CaptureOptions::visible());
/// ```
#[must_use = "options describe a capture but do not perform one"]
#[allow(
    clippy::struct_excessive_bools,
    reason = "each field is one independent capture-pane flag, and tmux \
              combines them freely; there is no state to factor out"
)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct CaptureOptions {
    start: Option<CaptureBound>,
    end: Option<CaptureBound>,
    escape_sequences: bool,
    join_wrapped: bool,
    line_flags: bool,
    trailing_spaces: bool,
    trim_blank_cells: bool,
    pending_escape: bool,
}

impl CaptureOptions {
    /// Whether the requested capture joins wrapped rows.
    #[doc(hidden)]
    #[must_use]
    pub const fn is_joined(self) -> bool {
        self.join_wrapped
    }

    /// Whether the requested capture reads the incomplete escape sequence.
    #[doc(hidden)]
    #[must_use]
    pub const fn is_pending_escape(self) -> bool {
        self.pending_escape
    }

    /// The tmux spellings of the requested capture bounds.
    #[doc(hidden)]
    #[must_use]
    pub fn range_arguments(self) -> (Option<String>, Option<String>) {
        (
            self.start.map(|bound| bound.to_string()),
            self.end.map(|bound| bound.to_string()),
        )
    }

    /// Capture the visible screen, which is what tmux does by default.
    pub const fn visible() -> Self {
        Self {
            start: None,
            end: None,
            escape_sequences: false,
            join_wrapped: false,
            line_flags: false,
            trailing_spaces: false,
            trim_blank_cells: false,
            pending_escape: false,
        }
    }

    /// Capture everything tmux still holds, scrollback included.
    pub const fn history() -> Self {
        Self {
            start: Some(CaptureBound::Limit),
            ..Self::visible()
        }
    }

    /// Start the capture at a line.
    pub const fn start(mut self, line: i32) -> Self {
        self.start = Some(CaptureBound::Line(line));
        self
    }

    /// End the capture at a line.
    pub const fn end(mut self, line: i32) -> Self {
        self.end = Some(CaptureBound::Line(line));
        self
    }

    /// Keep the terminal escape sequences rather than the text alone.
    pub const fn escape_sequences(mut self) -> Self {
        self.escape_sequences = true;
        self
    }

    /// Keep the spaces tmux would otherwise strip from each line's end.
    ///
    /// `capture-pane` trims trailing spaces unless told not to, so a captured
    /// line is normally shorter than the pane is wide and a caller comparing
    /// against what a program printed sees the difference. This is tmux's
    /// `-N`.
    ///
    /// [`Self::join_wrapped`] already keeps them, and additionally joins
    /// lines the pane wrapped; this keeps them without joining anything.
    ///
    #[must_use = "options describe a capture but do not perform one"]
    pub const fn trailing_spaces(mut self) -> Self {
        self.trailing_spaces = true;
        self
    }

    /// Drop the positions at each line's end that hold no character at all.
    ///
    /// A pane's grid is rectangular, so a short line is padded with cells that
    /// were never written. tmux includes them unless told not to; this is its
    /// `-T`. Distinct from [`Self::trailing_spaces`], which is about spaces a
    /// program actually printed -- one asks for the pane's shape, the other
    /// for what was written into it.
    ///
    /// [`Self::join_wrapped`] implies this.
    ///
    #[must_use = "options describe a capture but do not perform one"]
    pub const fn trim_blank_cells(mut self) -> Self {
        self.trim_blank_cells = true;
        self
    }

    /// Capture the escape sequence the pane has begun but not finished.
    ///
    /// tmux's `-P`, and narrower than it sounds: the answer is only the bytes
    /// of an escape sequence that arrived incomplete, not output waiting to be
    /// drawn. A pane in the middle of nothing answers with nothing. It
    /// diagnoses a program that stopped mid-sequence; it is not a way to read
    /// output early.
    ///
    #[must_use = "options describe a capture but do not perform one"]
    pub const fn pending_escape(mut self) -> Self {
        self.pending_escape = true;
        self
    }

    /// Ask tmux for the per-line flags, which mark where prompts begin.
    ///
    /// Only `Pane::capture_lines` reads these; a plain capture would carry
    /// them as text at the front of every line.
    /// Include the per-line markers tmux records for prompts and output.
    #[doc(hidden)]
    pub const fn line_flags(mut self) -> Self {
        self.line_flags = true;
        self
    }

    /// Return a wrapped line as one line rather than as the rows it occupies.
    pub const fn join_wrapped(mut self) -> Self {
        self.join_wrapped = true;
        self
    }

    /// Whether a joined line still needs its blank-cell padding trimmed.
    ///
    /// tmux 3.2a's `-J` carries the unwritten cells past a wrapped line's
    /// last printed row into the join; every later release, `-T` (3.4) or
    /// not, already drops them. This crate trims the same padding itself
    /// rather than adding a version gate for one release. Skipped when the
    /// caller asked to keep exactly what a program printed with
    /// [`Self::trailing_spaces`], and moot without [`Self::join_wrapped`],
    /// where every row is tmux's own and already trimmed.
    #[doc(hidden)]
    #[must_use]
    pub const fn needs_wrap_trim(&self) -> bool {
        self.join_wrapped && !self.trailing_spaces
    }

    /// Lower these options into a `capture-pane` command for one pane.
    ///
    /// Takes the release so a flag cannot reach tmux without the check that
    /// guards it: the two transports render this command from one place, and
    /// a version is the price of rendering it at all.
    ///
    /// # Errors
    ///
    /// Returns [`Error::UnsupportedCapability`] when a requested flag needs a
    /// newer tmux than `version`.
    #[doc(hidden)]
    pub fn lower(self, pane: &str, version: &TmuxVersion) -> Result<Command, Error> {
        self.require_supported(version)?;
        Ok(self.into_command(pane))
    }

    /// Check the daemon flags before probing the native capture client.
    ///
    /// # Errors
    ///
    /// Returns [`Error::UnsupportedCapability`] for a flag the daemon lacks.
    #[doc(hidden)]
    pub fn require_supported(self, version: &TmuxVersion) -> Result<(), Error> {
        if self.line_flags {
            version.require("capture-pane -F", crate::version::since::CAPTURE_LINE_FLAGS)?;
        }
        if self.trim_blank_cells {
            version.require(
                "capture-pane -T",
                crate::version::since::CAPTURE_TRIM_BLANK_CELLS,
            )?;
        }

        Ok(())
    }

    /// Lower these options into a `capture-pane` command for one pane.
    fn into_command(self, pane: &str) -> Command {
        let mut command = Command::new("capture-pane").arg("-p").arg("-t").arg(pane);
        if let Some(start) = self.start {
            command = command.arg("-S").arg(start.to_string());
        }
        if let Some(end) = self.end {
            command = command.arg("-E").arg(end.to_string());
        }
        if self.line_flags {
            command = command.arg("-F");
        }
        if self.escape_sequences {
            command = command.arg("-e");
        }
        if self.join_wrapped {
            command = command.arg("-J");
        }
        if self.trailing_spaces {
            command = command.arg("-N");
        }
        if self.trim_blank_cells {
            command = command.arg("-T");
        }
        if self.pending_escape {
            command = command.arg("-P");
        }
        command
    }
}

/// One end of a capture range.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum CaptureBound {
    /// tmux's `-`: as far as the history goes in that direction.
    Limit,
    /// A line number.
    Line(i32),
}

/// One line of a capture, with what tmux knows about it.
///
/// Decoded from `capture-pane -F` output. The marks come from the OSC 133 sequences
/// a shell emits around its prompt, so they are present only when the pane's
/// shell emits them.
///
/// # Examples
///
/// ```
/// use libtmux_core::{CapturedLine, TmuxText};
///
/// let line = CapturedLine::parse(&TmuxText::from("PW prompt"));
/// assert!(line.starts_prompt && line.wrapped);
/// assert_eq!(line.text, "prompt");
/// ```
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
#[non_exhaustive]
pub struct CapturedLine {
    /// The line's text, without the flags tmux prefixed to it.
    pub text: TmuxText,
    /// Whether a shell prompt begins on this line.
    pub starts_prompt: bool,
    /// Whether a command's output begins on this line.
    pub starts_output: bool,
    /// Whether the line continues onto the next row rather than ending.
    pub wrapped: bool,
}

impl CapturedLine {
    /// Split one `capture-pane -F` row into its flags and its text.
    ///
    /// tmux writes the flags, then a space, then the line, and writes `-` when
    /// a line has none, so the separator is always present.
    #[doc(hidden)]
    #[must_use]
    pub fn parse(row: &TmuxText) -> Self {
        let bytes = row.as_bytes();
        let (flags, text) = bytes
            .iter()
            .position(|byte| *byte == b' ')
            .map_or((bytes, [].as_slice()), |index| {
                (&bytes[..index], &bytes[index + 1..])
            });

        Self {
            starts_prompt: flags.contains(&b'P'),
            starts_output: flags.contains(&b'O'),
            wrapped: flags.contains(&b'W'),
            text: TmuxText::from_bytes(text),
        }
    }
}

impl fmt::Display for CaptureBound {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Limit => formatter.write_str("-"),
            Self::Line(line) => write!(formatter, "{line}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejected_capture_flags_never_produce_a_command() {
        let older = TmuxVersion::parse_output(b"tmux 3.3a\n").unwrap();
        let supported = TmuxVersion::parse_output(b"tmux 3.4\n").unwrap();
        let options = CaptureOptions::visible().trim_blank_cells();
        assert!(options.lower("%7", &older).is_err());
        let command = options.lower("%7", &supported).unwrap();
        assert!(command.logical_words().any(|word| word == "-T"));
    }

    #[test]
    fn capture_line_markers_preserve_non_utf8_content() {
        let line = CapturedLine::parse(&TmuxText::from_bytes(b"PW \xffliteral"));
        assert!(line.starts_prompt && line.wrapped);
        assert!(!line.starts_output);
        assert_eq!(line.text.as_bytes(), b"\xffliteral");
    }
}
