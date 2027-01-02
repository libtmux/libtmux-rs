//! What an owned program hands back: its output, its limits and how a stop went.

use crate::{
    CaptureOptions, Command, CreationNonce, OrdinaryPaneObservation, OrdinaryPaneProbe, PaneExit,
    PaneId, TmuxText,
};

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
/// pane's width. tmux keeps tabs, trims trailing spaces, and strips escape
/// sequences. Each row is a [`TmuxText`], preserving raw bytes;
/// `display_lossy()` replaces invalid UTF-8. Blank rows at the end are left
/// out, because a terminal does not record whether the program printed them.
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

    /// Whether output was left out, or may have been.
    ///
    /// Older lines are left out to fit the limits, and tmux drops them when
    /// the pane's scrollback is full. The scope leaves a mark at the top of the
    /// scrollback before it starts the program, and this is false only while
    /// the mark is still there. It is therefore true as well once the program
    /// or another client has cleared the scrollback, and always in a pane with
    /// a `history-limit` of 0. It is true for a program on the alternate
    /// screen, which hides the lines of the main one, and in a pane that is
    /// lower than it was when the program started, because tmux deletes the
    /// lines below the cursor as a window gets lower. It is true while tmux
    /// has not closed the pane of a program that has ended, because there may
    /// be output it has not read.
    ///
    /// Two losses are not noticed: lines deleted as a window got lower, when
    /// the pane is at least as high as it was when the program started, and
    /// the end of the output when tmux has missed it. [`Self::incomplete`]
    /// marks output that was cut short for another reason.
    #[must_use]
    pub const fn is_truncated(&self) -> bool {
        self.truncated
    }

    /// Mark the output as missing lines the limits did not leave out.
    ///
    /// `Session::run_program` returns a report even when the program's
    /// scrollback could not be read. It then keeps what the screen showed, or
    /// nothing, and marks the output this way. So does a read that cannot show
    /// that the pane still has every line.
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

/// The pane a program scope created, and how tmux tells what it holds.
///
/// `pane_pid` names the program for as long as tmux reports one. tmux 3.8
/// reports none once the pane's terminal is closed, and
/// `pane_start_command` then stands in for it. Both are recorded in an option
/// of the pane as the program starts. tmux can then make the comparison in
/// the command that acts on the answer, also for a scope that was cancelled
/// before it learned the program's process ID.
///
/// Each start has a token of its own, in the command of its placeholder and in
/// its record. What tmux prints for a new window can come from a user's hook
/// and name another pane, also one that holds another scope's program. Only a
/// pane with the token is this start's.
///
/// tmux 3.7 and later give up on a format 100 ms after they began it, and keep
/// the part they have. The record therefore ends in the token, which is there
/// only when everything before it is, and a record without it proves nothing. A
/// spare made in the same sequence then takes its place.
#[derive(Clone, Copy, Debug)]
pub struct ProgramPane<'a> {
    pane: &'a PaneId,
    start: CreationNonce,
}

impl<'a> ProgramPane<'a> {
    /// What runs in the new pane until the program replaces it.
    ///
    /// tmux removes a pane whose process ends while `remain-on-exit` is off,
    /// and the exit status goes with it. The option can only be set on a pane
    /// that exists, so the pane starts with something that does not end.
    ///
    /// It first puts a mark in the scrollback, which stays there when the
    /// program takes the pane over: a row with one blank cell, in a colour that
    /// no program is likely to give one. It then goes to the bottom of the
    /// screen and scrolls once. The shell does nothing with the token.
    #[must_use]
    pub fn placeholder(start: CreationNonce) -> [String; 4] {
        let script = r"printf '\033[38;2;108;116;109m \033[39m\033[999B\n'; exec sleep 2147483647";
        ["/bin/sh", "-c", script, &Self::token(start)].map(str::to_owned)
    }

    /// The mark as `capture-pane -e` prints it.
    const MARK: &'static [u8] = b"\x1b[38;2;108;116;109m \x1b[39m";

    /// Holds what [`Self::content`] gave as the program started.
    const RECORD: &'static str = "@libtmux-program";

    /// Holds the same, for a record that tmux cut off.
    const SPARE: &'static str = "@libtmux-program-spare";

    /// Name the pane by its ID, which it keeps wherever it is moved, and the start it is for.
    #[must_use]
    pub const fn new(pane: &'a PaneId, start: CreationNonce) -> Self {
        Self { pane, start }
    }

    /// The pane's ID.
    #[must_use]
    pub const fn id(self) -> &'a PaneId {
        self.pane
    }

    fn token(start: CreationNonce) -> String {
        format!("libtmux-{}", start.encoded())
    }

    /// The process ID, the start command and the token that ends a whole record.
    fn content(self) -> String {
        format!("#{{pane_pid}} {}", self.command())
    }

    fn command(self) -> String {
        format!("#{{pane_start_command}} {}", Self::token(self.start))
    }

    /// The format that is true while the pane has the placeholder of this start.
    ///
    /// A user's hook can start something else with a copy of the token in it.
    fn waiting(start: CreationNonce) -> String {
        format!(
            "#{{m:/bin/sh -c *exec sleep 2147483647* {},#{{pane_start_command}}}}",
            Self::token(start)
        )
    }

    /// List every pane, and say which one has the placeholder of this start.
    pub fn list(start: CreationNonce) -> Command {
        let waiting = Self::waiting(start);
        let row = format!("{} #{{pane_id}} #{{?{waiting},1,0}}", Self::token(start));
        Command::new("list-panes").arg("-a").arg("-F").arg(row)
    }

    /// The panes that [`Self::list`] found, or nothing when tmux cut off a row.
    ///
    /// Other rows are what a user's hook printed.
    #[must_use]
    pub fn listed(start: CreationNonce, printed: &[u8]) -> Option<Vec<PaneId>> {
        let token = Self::token(start);
        let mut panes = Vec::new();
        for row in String::from_utf8_lossy(printed).lines() {
            if row.is_empty() {
                return None;
            }
            let Some(row) = row.strip_prefix(&token) else {
                continue;
            };
            let (pane, waits) = row.trim_start().split_once(' ')?;
            let pane = pane.parse().ok()?;
            match waits {
                "0" => {}
                // A window that several sessions show is listed for each of them.
                "1" if panes.contains(&pane) => {}
                "1" => panes.push(pane),
                _ => return None,
            }
        }
        Some(panes)
    }

    /// Record what the pane holds now as the program.
    ///
    /// Send this in one sequence with the `respawn-pane` that starts it, right
    /// after it. tmux runs a user's `after-set-option` hook once this is done,
    /// and another client can respawn the pane while that hook runs.
    ///
    /// tmux expands the option's name too, and a name it gave up on must not
    /// end the sequence.
    pub fn record(self) -> Command {
        self.set(Self::RECORD, &self.content())
    }

    /// Record the same once more, directly after [`Self::record`].
    ///
    /// A user's `after-set-option` hook runs in between and could have put
    /// another process in the pane. With such a hook there is no spare.
    pub fn record_spare(self) -> Command {
        let content = format!("#{{?#{{after-set-option}},,{}}}", self.content());
        self.set(Self::SPARE, &content)
    }

    /// Put the spare in the place of a record that is not whole.
    ///
    /// Both were made in the sequence that started the program, so this is
    /// right at any later time, whatever the pane holds by then. Without a
    /// whole spare of this start it does nothing.
    pub fn restore_record(self) -> Command {
        Command::new("if-shell")
            .arg("-F")
            .arg("-t")
            .arg(self.pane.as_ref())
            .arg(self.ends_in_token(Self::SPARE))
            .arg(format!(
                "set-option -qpF -t {} {} '#{{{}}}'",
                self.pane,
                Self::RECORD,
                Self::SPARE
            ))
    }

    fn ends_in_token(self, option: &str) -> String {
        format!("#{{m:* {},#{{{option}}}}}", Self::token(self.start))
    }

    fn set(self, option: &str, format: &str) -> Command {
        Command::new("set-option")
            .arg("-qpF")
            .arg("-t")
            .arg(self.pane.as_ref())
            .arg(option)
            .arg(format)
    }

    /// Record a pane in which tmux could not start a process.
    pub fn record_empty(self) -> Command {
        let empty = either(&equal("#{pane_pid}", ""), &equal("#{pane_pid}", "-1"));
        Command::new("if-shell")
            .arg("-F")
            .arg("-t")
            .arg(self.pane.as_ref())
            .arg(empty)
            .arg(format!(
                "set-option -qpF -t {} {} '{}'",
                self.pane,
                Self::RECORD,
                self.content()
            ))
    }

    /// Read the pane's output and discard it, unless a user's pipe reads it already.
    ///
    /// tmux before 3.7 closes a pane's terminal when it collects the pane's
    /// process, and looks for unread output first only when the pane has a
    /// pipe open. The pipe makes lost output rarer on those releases. It does
    /// not end it, on those releases or on later ones.
    pub fn drain(self) -> Command {
        Command::new("if-shell")
            .arg("-F")
            .arg("-t")
            .arg(self.pane.as_ref())
            .arg("#{pane_pipe}")
            .arg("")
            .arg(format!("pipe-pane -t {} 'exec cat >/dev/null'", self.pane))
    }

    /// Read the oldest row of the pane, for [`Self::is_marked`].
    pub fn oldest_row(self) -> Command {
        // tmux takes a row above its scrollback for the first one there is.
        Command::new("capture-pane")
            .arg("-p")
            .arg("-e")
            .arg("-t")
            .arg(self.pane.as_ref())
            .arg("-S")
            .arg("-2147483647")
            .arg("-E")
            .arg("-2147483647")
    }

    /// Whether the pane still has every row since the program started.
    ///
    /// tmux drops rows from the top, and whatever clears the scrollback clears
    /// the mark. No row can have gone while the mark is still the oldest one.
    #[must_use]
    pub fn is_marked(printed: &[u8]) -> bool {
        printed.split(|&byte| byte == b'\n').next() == Some(Self::MARK)
    }

    /// Read the pane, and ask in the same request whether it holds the program.
    #[must_use]
    pub fn probe(self, nonce: CreationNonce) -> OrdinaryPaneProbe {
        OrdinaryPaneProbe::new(self.pane.clone(), nonce).with_program(self.start)
    }

    /// What tmux is given to refuse when the pane is not to be touched.
    const KEPT: &'static str = "libtmux-program-kept";

    /// Begin a sequence that ends here unless the pane holds what the scope put there.
    pub fn guard(self) -> Command {
        Command::new("if-shell")
            .arg("-F")
            .arg("-t")
            .arg(self.pane.as_ref())
            .arg(self.condition())
            .arg("")
            .arg(Self::KEPT)
    }

    /// Whether [`Self::guard`] ended the sequence that printed this to standard error.
    #[must_use]
    pub fn is_kept(stderr: &[u8]) -> bool {
        String::from_utf8_lossy(stderr).contains(Self::KEPT)
    }

    /// Remove the pane if it holds the program, or the placeholder before it.
    ///
    /// tmux checks and removes in one step. A refusal exits with status 1 and
    /// says nothing of the cause: tmux gives up on a condition 100 ms after
    /// it began, and what is left of it reads as false.
    pub fn remove(self) -> Command {
        Command::new("if-shell")
            .arg("-F")
            .arg("-t")
            .arg(self.pane.as_ref())
            .arg(self.condition())
            .arg(format!("kill-pane -t {}", self.pane))
            .arg(format!("run-shell -C {}", Self::KEPT))
    }

    /// The format that is true while the pane holds what the scope put there.
    pub(crate) fn condition(self) -> String {
        let record = format!("#{{{}}}", Self::RECORD);
        let start_command = format!("#{{s/^[-0-9]* //:{}}}", Self::RECORD);
        let reported = equal(&self.content(), &record);
        let unreported = both(
            &equal("#{pane_pid}", ""),
            &equal(&self.command(), &start_command),
        );
        let waiting = both(&equal(&record, ""), &Self::waiting(self.start));
        let inside = either(&reported, &either(&unreported, &waiting));
        // A target that is gone can resolve to another pane. tmux after 3.8 takes the
        // terminal's name from a pane that `respawn-pane -E` emptied.
        both(
            &equal("#{pane_id}", self.pane.as_ref()),
            &both("#{!=:#{pane_tty},}", &inside),
        )
    }

    /// The format that gives one digit for each [`ProgramHold`].
    ///
    /// Once tmux gives up, each choice left is empty, so it gives no wrong one.
    pub(crate) fn hold(self) -> String {
        format!(
            "#{{?{},1,#{{?{},0,2}}}}",
            self.condition(),
            self.ends_in_token(Self::RECORD)
        )
    }
}

/// What [`ProgramPane::probe`] found in a pane.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProgramHold {
    /// The program, or the placeholder before it.
    Program(ProgramSight),
    /// Something another client put there.
    Other,
    /// Neither can be told, because the pane has no whole record of the program.
    Unrecorded,
}

impl ProgramHold {
    /// Read it from an observation, which has none unless the probe asked for it.
    #[must_use]
    pub fn of(observed: &OrdinaryPaneObservation) -> Option<Self> {
        observed.program()
    }
}

/// What [`ProgramPane::probe`] found out about a program its pane still holds.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProgramSight {
    /// Whether tmux reported a process ID, which 3.8 does not once the terminal is closed.
    pub named: bool,
    /// How far the program has got.
    pub stage: ProgramStage,
    /// Whether the mark of [`ProgramPane::placeholder`] is still to come.
    pub unmarked: bool,
    /// The height of the pane.
    pub height: u32,
    /// Whether the program is on the alternate screen, which hides the main one.
    pub(crate) alternate: bool,
    /// How many rows the scrollback has.
    pub(crate) history: u32,
}

impl ProgramSight {
    /// Make output of the rows a capture printed after this look.
    ///
    /// `height` is what the pane had when the program started. `marked` is
    /// [`ProgramPane::is_marked`] of a later look at the oldest row. The mark
    /// itself is not output.
    #[must_use]
    pub fn output(
        &self,
        mut rows: Vec<TmuxText>,
        limits: ProgramOutputLimits,
        height: u32,
        marked: bool,
    ) -> ProgramOutput {
        let older = usize::try_from(self.history.saturating_add(self.height))
            .unwrap_or(usize::MAX)
            .saturating_sub(rows.len());
        if marked && older == 0 {
            rows.drain(..rows.len().min(1));
        }
        let output = ProgramOutput::bounded(rows, limits);
        // tmux deletes the rows below the cursor as a window gets lower.
        let lower = self.height < height;
        let open = matches!(self.stage, ProgramStage::Ended { .. });
        if marked && older <= 1 && !open && !self.alternate && !lower {
            output
        } else {
            output.incomplete()
        }
    }
}

/// How far a program has got.
///
/// `pane_dead` does not say so: tmux before 3.7 sets it for a pane whose
/// terminal is closed, and the process can still be running.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProgramStage {
    /// tmux has recorded no exit.
    Running,
    /// tmux has recorded how the process ended and may not have read all it printed.
    ///
    /// It closes the pane once it has, and once a pipe the pane has took it.
    Ended {
        /// Whether the pane has a pipe.
        piped: bool,
    },
    /// tmux has closed the pane too.
    Closed,
}

impl ProgramStage {
    pub(crate) const fn new(ended: bool, dead: bool, piped: bool) -> Self {
        match (ended, dead) {
            (false, _) => Self::Running,
            (true, false) => Self::Ended { piped },
            (true, true) => Self::Closed,
        }
    }
}

fn equal(left: &str, right: &str) -> String {
    format!("#{{==:{left},{right}}}")
}

fn both(left: &str, right: &str) -> String {
    format!("#{{&&:{left},{right}}}")
}

fn either(left: &str, right: &str) -> String {
    format!("#{{||:{left},{right}}}")
}

/// What came of asking an owned program to stop.
///
/// A signal that was refused or not sent is an outcome and not an error. The
/// scope closes the program's terminal after each of these, and leaves a pane
/// that something else respawned.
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
    /// started, so nothing was sent. Something else respawned the pane, whose
    /// process may have ended since, or tmux reported no process ID and the
    /// scope holds no pidfd.
    Unidentified,
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: CreationNonce = CreationNonce::from_bytes([0xab; 16]);
    const TOKEN: &str = "libtmux-abababababababababababababababab";

    fn rows(lines: &[&str]) -> Vec<TmuxText> {
        lines.iter().map(|line| TmuxText::from(*line)).collect()
    }

    #[test]
    fn a_program_pane_is_removed_only_by_a_condition_on_what_it_holds() {
        let pane = "%7".parse().unwrap();
        let mut argv = Vec::new();
        ProgramPane::new(&pane, START)
            .remove()
            .extend_argv(&mut argv);
        assert_eq!(argv[..4], ["if-shell", "-F", "-t", "%7"]);
        let condition = "#{&&:#{==:#{pane_id},%7},#{&&:#{!=:#{pane_tty},},#{||:\
             #{==:#{pane_pid} #{pane_start_command} TOKEN,#{@libtmux-program}},#{||:\
             #{&&:#{==:#{pane_pid},},#{==:#{pane_start_command} TOKEN,#{s/^[-0-9]* //:@libtmux-program}}},\
             #{&&:#{==:#{@libtmux-program},},#{m:/bin/sh -c *exec sleep 2147483647* TOKEN,#{pane_start_command}}}}}}}";
        assert_eq!(argv[4], *condition.replace("TOKEN", TOKEN));
        assert_eq!(
            argv[5..],
            ["kill-pane -t %7", "run-shell -C libtmux-program-kept"]
        );
    }

    #[test]
    fn a_start_finds_its_placeholder_by_its_token() {
        let listed =
            |rows: &str| ProgramPane::listed(START, rows.replace("TOKEN", TOKEN).as_bytes());
        let pane = |id: &str| id.parse::<PaneId>().unwrap();

        // A hook prints rows of its own, and a window shown twice is listed twice.
        let rows = "TOKEN %1 0\nTOKEN %2 1\nhook output\nTOKEN %3 0\nTOKEN %2 1\n";
        assert_eq!(listed(rows), Some(vec![pane("%2")]));
        assert_eq!(listed("TOKEN %1 0\n"), Some(Vec::new()));
        // What tmux leaves of a row it gave up on.
        for cut in ["\n", "TOKEN  \n", "TOKEN %2 \n"] {
            assert_eq!(listed(&format!("TOKEN %1 0\n{cut}")), None, "{cut:?}");
        }
    }

    #[test]
    fn a_program_pane_keeps_the_pipe_it_has() {
        let pane = "%7".parse().unwrap();
        let mut argv = Vec::new();
        ProgramPane::new(&pane, START)
            .drain()
            .extend_argv(&mut argv);
        let pipe = "pipe-pane -t %7 'exec cat >/dev/null'";
        let expected = ["if-shell", "-F", "-t", "%7", "#{pane_pipe}", "", pipe];
        assert_eq!(argv, expected);
    }

    #[test]
    fn a_program_pane_is_recorded_as_empty_only_without_a_process() {
        let pane = "%7".parse().unwrap();
        let mut argv = Vec::new();
        ProgramPane::new(&pane, START)
            .record_empty()
            .extend_argv(&mut argv);
        assert_eq!(argv[..4], ["if-shell", "-F", "-t", "%7"]);
        assert_eq!(argv[4], "#{||:#{==:#{pane_pid},},#{==:#{pane_pid},-1}}");
        let record =
            "set-option -qpF -t %7 @libtmux-program '#{pane_pid} #{pane_start_command} TOKEN'";
        assert_eq!(argv[5..], [&*record.replace("TOKEN", TOKEN)]);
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
    fn output_is_whole_only_while_the_mark_is_there_and_every_row_was_read() {
        // Two rows of scrollback, one of them the mark, and a screen of two.
        let sight = ProgramSight {
            named: true,
            stage: ProgramStage::Running,
            unmarked: false,
            alternate: false,
            height: 2,
            history: 2,
        };
        let limits = ProgramOutputLimits::default();
        let all = ["", "one", "two", ""];
        for (name, sight, rows, marked, kept, truncated) in [
            ("all", sight, &all[..], true, &all[1..3], false),
            (
                "all but the mark",
                sight,
                &all[1..],
                true,
                &all[1..3],
                false,
            ),
            ("a row is older", sight, &all[2..], true, &all[2..3], true),
            (
                "a blank row is older",
                sight,
                &["", ""][..],
                true,
                &all[..0],
                true,
            ),
            ("no mark", sight, &all[..], false, &all[..3], true),
            (
                "alternate screen",
                ProgramSight {
                    alternate: true,
                    ..sight
                },
                &all[..],
                true,
                &all[1..3],
                true,
            ),
            (
                "an open pane",
                ProgramSight {
                    stage: ProgramStage::Ended { piped: false },
                    ..sight
                },
                &all[..],
                true,
                &all[1..3],
                true,
            ),
            (
                "a lower screen",
                ProgramSight {
                    height: 1,
                    history: 3,
                    ..sight
                },
                &all[..],
                true,
                &all[1..3],
                true,
            ),
            (
                "a higher screen",
                ProgramSight {
                    height: 4,
                    history: 0,
                    ..sight
                },
                &all[..],
                true,
                &all[1..3],
                false,
            ),
        ] {
            let output = sight.output(tests::rows(rows), limits, 2, marked);
            assert_eq!(output.lines(), kept, "{name}");
            assert_eq!(output.is_truncated(), truncated, "{name}");
        }
    }

    #[test]
    fn the_mark_is_the_first_row_or_not_there() {
        assert!(ProgramPane::is_marked(b"\x1b[38;2;108;116;109m \x1b[39m\n"));
        for other in [
            b"".as_slice(),
            b"\n",
            b"one\n\x1b[38;2;108;116;109m \x1b[39m\n",
        ] {
            assert!(!ProgramPane::is_marked(other), "{other:?}");
        }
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
