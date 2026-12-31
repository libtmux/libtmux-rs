//! What an owned program hands back: its output, its limits and how a stop went.

use crate::{CaptureOptions, PaneExit, TmuxText};

/// How much of an owned program's output one read keeps.
///
/// A read keeps the newest lines. Bytes count each kept line and the newline
/// that ends it. A line is never cut: one that does not fit is left out with
/// everything older than it.
///
/// # Examples
///
/// ```
/// use libtmux_core::ProgramOutputLimits;
///
/// let limits = ProgramOutputLimits::default().max_lines(200).max_bytes(64 * 1024);
/// assert_eq!(limits.lines(), 200);
/// assert_eq!(limits.bytes(), 64 * 1024);
/// ```
///
/// versionadded: 0.4.9
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ProgramOutputLimits {
    max_lines: u32,
    max_bytes: usize,
}

impl ProgramOutputLimits {
    /// 2000 lines, which is the scrollback tmux keeps by default.
    pub const DEFAULT_LINES: u32 = 2000;

    /// 1 MiB, which holds 2000 lines of more than 500 bytes each.
    pub const DEFAULT_BYTES: usize = 1024 * 1024;

    /// Set the most lines a read keeps.
    #[must_use]
    pub const fn max_lines(self, lines: u32) -> Self {
        Self {
            max_lines: lines,
            ..self
        }
    }

    /// Set the most bytes a read keeps.
    #[must_use]
    pub const fn max_bytes(self, bytes: usize) -> Self {
        Self {
            max_bytes: bytes,
            ..self
        }
    }

    /// The most lines a read keeps.
    #[must_use]
    pub const fn lines(self) -> u32 {
        self.max_lines
    }

    /// The most bytes a read keeps.
    #[must_use]
    pub const fn bytes(self) -> usize {
        self.max_bytes
    }

    /// The capture that reads enough of a pane to fill these limits.
    ///
    /// It starts one row further into the scrollback than the line limit, so
    /// [`ProgramOutput::bounded`] can tell whether older output was left
    /// behind.
    ///
    /// # Examples
    ///
    /// ```
    /// use libtmux_core::{CaptureOptions, ProgramOutputLimits};
    ///
    /// let capture = ProgramOutputLimits::default().max_lines(50).capture();
    /// assert_eq!(capture, CaptureOptions::visible().start(-51));
    /// ```
    pub fn capture(self) -> CaptureOptions {
        let rows = i32::try_from(self.max_lines)
            .unwrap_or(i32::MAX)
            .saturating_add(1);
        CaptureOptions::visible().start(-rows)
    }
}

impl Default for ProgramOutputLimits {
    fn default() -> Self {
        Self {
            max_lines: Self::DEFAULT_LINES,
            max_bytes: Self::DEFAULT_BYTES,
        }
    }
}

/// The newest lines an owned program left on its terminal.
///
/// The lines are what the terminal shows, so the program's standard output and
/// standard error arrive together, in the order it wrote them, wrapped at the
/// pane's width. Blank rows at the end are left out, because a terminal does
/// not record whether the program printed them.
///
/// # Examples
///
/// ```
/// use libtmux_core::{ProgramOutput, ProgramOutputLimits, TmuxText};
///
/// let rows: Vec<TmuxText> = vec!["one".into(), "two".into(), "".into()];
/// let output = ProgramOutput::bounded(rows, ProgramOutputLimits::default().max_lines(1));
/// assert_eq!(output.lines(), ["two"]);
/// assert!(output.is_truncated());
/// ```
///
/// versionadded: 0.4.9
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ProgramOutput {
    lines: Vec<TmuxText>,
    truncated: bool,
}

impl ProgramOutput {
    /// Keep the newest captured rows that fit the limits.
    ///
    /// Blank rows at the end are dropped before anything is counted: they are
    /// the part of the screen the program never reached, or blank lines it
    /// printed last. Rows are then kept from the newest back until the line
    /// or byte limit is reached.
    ///
    /// # Examples
    ///
    /// ```
    /// use libtmux_core::{ProgramOutput, ProgramOutputLimits, TmuxText};
    ///
    /// let rows: Vec<TmuxText> = vec!["ready".into(), "done".into()];
    /// let output = ProgramOutput::bounded(rows, ProgramOutputLimits::default());
    /// assert_eq!(output.lines(), ["ready", "done"]);
    /// assert!(!output.is_truncated());
    /// ```
    #[must_use]
    pub fn bounded(mut rows: Vec<TmuxText>, limits: ProgramOutputLimits) -> Self {
        let written = rows
            .iter()
            .rposition(|row| !row.is_empty())
            .map_or(0, |last| last + 1);
        rows.truncate(written);

        let max_lines = usize::try_from(limits.lines()).unwrap_or(usize::MAX);
        let oldest_allowed = rows.len().saturating_sub(max_lines);
        let mut first = rows.len();
        let mut bytes = 0_usize;
        for (index, row) in rows.iter().enumerate().skip(oldest_allowed).rev() {
            bytes = bytes.saturating_add(row.len()).saturating_add(1);
            if bytes > limits.bytes() {
                break;
            }
            first = index;
        }
        rows.drain(..first);
        Self {
            lines: rows,
            truncated: first > 0,
        }
    }

    /// The kept lines, oldest first.
    #[must_use]
    pub fn lines(&self) -> &[TmuxText] {
        &self.lines
    }

    /// Take the kept lines, oldest first.
    #[must_use]
    pub fn into_lines(self) -> Vec<TmuxText> {
        self.lines
    }

    /// Whether output was left out.
    ///
    /// Older lines are left out to fit the limits. [`Self::incomplete`] marks
    /// output that was cut short for another reason.
    #[must_use]
    pub const fn is_truncated(&self) -> bool {
        self.truncated
    }

    /// Mark the output as missing lines the limits did not leave out.
    ///
    /// `Session::run_program` returns a report even when the program's
    /// scrollback could not be read. It then keeps what the screen showed, or
    /// nothing, and marks the output this way.
    ///
    /// # Examples
    ///
    /// ```
    /// use libtmux_core::ProgramOutput;
    ///
    /// let unread = ProgramOutput::default().incomplete();
    /// assert!(unread.lines().is_empty());
    /// assert!(unread.is_truncated());
    /// ```
    #[must_use]
    pub fn incomplete(self) -> Self {
        Self {
            truncated: true,
            ..self
        }
    }
}

/// How an owned program ended and what it left on its terminal.
///
/// # Examples
///
/// ```
/// use libtmux_core::{PaneExit, ProgramOutput, ProgramReport};
///
/// let report = ProgramReport::new(PaneExit::Exited(7), ProgramOutput::default());
/// assert_eq!(report.exit(), &PaneExit::Exited(7));
/// assert!(report.output().lines().is_empty());
/// ```
///
/// versionadded: 0.4.9
#[must_use = "the report says whether the program exited, was signalled or ran out of time"]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProgramReport {
    exit: PaneExit,
    output: ProgramOutput,
}

impl ProgramReport {
    /// Pair an exit with the output read after it.
    pub const fn new(exit: PaneExit, output: ProgramOutput) -> Self {
        Self { exit, output }
    }

    /// How the program ended, or why the wait for it stopped.
    #[must_use]
    pub const fn exit(&self) -> &PaneExit {
        &self.exit
    }

    /// The newest lines the program left on its terminal.
    #[must_use]
    pub const fn output(&self) -> &ProgramOutput {
        &self.output
    }

    /// Take the exit and the output apart.
    pub fn into_parts(self) -> (PaneExit, ProgramOutput) {
        (self.exit, self.output)
    }
}

/// What came of asking an owned program to stop.
///
/// A signal that was refused or not sent is an outcome and not an error. The
/// scope closes the program's terminal after each of these.
///
/// # Examples
///
/// ```
/// use libtmux_core::ProgramStop;
///
/// assert_ne!(ProgramStop::Requested, ProgramStop::AlreadyEnded);
/// ```
///
/// versionadded: 0.4.9
#[must_use = "the program may still be running after Requested, Refused or Unidentified"]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
#[non_exhaustive]
pub enum ProgramStop {
    /// `SIGTERM` was sent. The program may handle it, ignore it or end.
    Requested,
    /// The program had already ended, so nothing was sent.
    AlreadyEnded,
    /// The operating system would not deliver the signal, which is what a
    /// program running as another user gets.
    Refused,
    /// The pane's process could not be identified as the one the scope
    /// started, so nothing was sent. Something else respawned the pane, or
    /// tmux reported no process ID and the scope holds no pidfd.
    Unidentified,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(lines: &[&str]) -> Vec<TmuxText> {
        lines.iter().map(|line| TmuxText::from(*line)).collect()
    }

    #[test]
    fn rows_below_the_last_written_one_are_not_output() {
        let output = ProgramOutput::bounded(
            rows(&["one", "", "three", "", ""]),
            ProgramOutputLimits::default(),
        );
        assert_eq!(output.lines(), ["one", "", "three"]);
        assert!(!output.is_truncated());

        let blank = ProgramOutput::bounded(rows(&["", ""]), ProgramOutputLimits::default());
        assert_eq!(blank, ProgramOutput::default());
    }

    #[test]
    fn the_line_limit_keeps_the_newest_rows_and_says_so() {
        let limits = ProgramOutputLimits::default().max_lines(2);
        let output = ProgramOutput::bounded(rows(&["one", "two", "three", ""]), limits);
        assert_eq!(output.lines(), ["two", "three"]);
        assert!(output.is_truncated());

        let exact = ProgramOutput::bounded(rows(&["two", "three"]), limits);
        assert!(!exact.is_truncated());

        let none = ProgramOutput::bounded(rows(&["one"]), limits.max_lines(0));
        assert!(none.lines().is_empty());
        assert!(none.is_truncated());
    }

    #[test]
    fn the_byte_limit_drops_whole_rows_from_the_oldest_end() {
        // Each row costs its bytes and one newline: 4 + 4 + 6.
        let all = rows(&["one", "two", "three"]);
        let limits = ProgramOutputLimits::default();

        let fits = ProgramOutput::bounded(all.clone(), limits.max_bytes(14));
        assert_eq!(fits.lines(), ["one", "two", "three"]);
        assert!(!fits.is_truncated());

        let short = ProgramOutput::bounded(all.clone(), limits.max_bytes(13));
        assert_eq!(short.lines(), ["two", "three"]);
        assert!(short.is_truncated());

        let cut = ProgramOutput::bounded(all, limits.max_bytes(5));
        assert!(cut.lines().is_empty(), "a row is never split");
        assert!(cut.is_truncated());
    }

    #[test]
    fn the_capture_reads_one_row_past_the_line_limit() {
        let limits = ProgramOutputLimits::default();
        assert_eq!(limits.lines(), ProgramOutputLimits::DEFAULT_LINES);
        assert_eq!(limits.bytes(), ProgramOutputLimits::DEFAULT_BYTES);
        assert_eq!(limits.capture(), CaptureOptions::visible().start(-2001));
        assert_eq!(
            limits.max_lines(0).capture(),
            CaptureOptions::visible().start(-1)
        );
        assert_eq!(
            limits.max_lines(u32::MAX).capture(),
            CaptureOptions::visible().start(-i32::MAX)
        );
    }

    #[test]
    fn a_report_gives_back_what_it_was_built_from() {
        let output = ProgramOutput::bounded(rows(&["done"]), ProgramOutputLimits::default());
        let report = ProgramReport::new(PaneExit::Exited(0), output.clone());
        assert_eq!(report.exit(), &PaneExit::Exited(0));
        assert_eq!(report.output(), &output);
        assert_eq!(output.clone().into_lines(), rows(&["done"]));
        assert_eq!(report.into_parts(), (PaneExit::Exited(0), output));
    }

    #[test]
    fn incomplete_output_keeps_its_lines_and_reads_as_truncated() {
        let whole = ProgramOutput::bounded(rows(&["done"]), ProgramOutputLimits::default());
        assert!(!whole.is_truncated());
        let cut = whole.clone().incomplete();
        assert_eq!(cut.lines(), whole.lines());
        assert!(cut.is_truncated());
    }
}
