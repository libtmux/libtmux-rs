//! Shared requests and command encoding for an owned terminal program.

use std::ffi::{OsStr, OsString};
use std::fmt;
use std::num::NonZeroU32;
use std::path::Path;

use crate::driver::CommandResult;
use crate::{Command, CommandChain, CreatedSession, CreationNonce, NewSession, PaneId, PaneKey};
use crate::{PaneProgram, SessionId, TmuxArg, TmuxText};

/// Configure a literal program in a new detached tmux session.
///
/// The working directory must exist on the tmux host. Environment values
/// and executable arguments are treated as data. The initial terminal size
/// is measured in columns and rows.
///
/// # Examples
///
/// ```
/// use libtmux_core::{PaneProgram, ProgramRequest};
///
/// let program = PaneProgram::new("printf")?.args(["%s\\n", "last line"]);
/// let request = ProgramRequest::new(program).size(100, 32);
/// # let _ = request;
/// # Ok::<(), std::io::Error>(())
/// ```
#[derive(Clone)]
#[must_use]
pub struct ProgramRequest {
    program: PaneProgram,
    directory: Option<TmuxArg>,
    environment: Vec<(OsString, OsString)>,
    size: Option<(u32, u32)>,
    retain: bool,
}

impl ProgramRequest {
    /// Run this executable and its literal arguments.
    pub const fn new(program: PaneProgram) -> Self {
        Self {
            program,
            directory: None,
            environment: Vec::new(),
            size: None,
            retain: false,
        }
    }

    /// Set the starting directory on the tmux host.
    pub fn start_directory(mut self, directory: impl Into<TmuxArg>) -> Self {
        self.directory = Some(directory.into());
        self
    }

    /// Set an environment value for this program's session.
    pub fn environment(mut self, name: impl Into<OsString>, value: impl Into<OsString>) -> Self {
        self.environment.push((name.into(), value.into()));
        self
    }

    /// Set the initial terminal's columns and rows.
    pub const fn size(mut self, columns: u32, rows: u32) -> Self {
        self.size = Some((columns, rows));
        self
    }

    /// Return the program owner alongside a successful run's final screen.
    pub const fn retain(mut self, retain: bool) -> Self {
        self.retain = retain;
        self
    }

    #[doc(hidden)]
    #[must_use]
    pub const fn retained(&self) -> bool {
        self.retain
    }

    #[doc(hidden)]
    pub fn session(&self, nonce: CreationNonce) -> NewSession {
        let name = format!("libtmux-program-{}", nonce.encoded());
        let placeholder = PaneProgram {
            executable: "/bin/sh".into(),
            arguments: vec![
                "-c".into(),
                "exec /bin/sleep 86400".into(),
                name.clone().into(),
            ],
        };
        let mut request = NewSession::new(name)
            .window_name("program")
            .program(placeholder);
        if let Some(directory) = &self.directory {
            request = request.start_directory(directory.clone());
        }
        if let Some((columns, rows)) = self.size {
            request = request.size(columns, rows);
        }
        for (name, value) in &self.environment {
            request = request.environment(name, value);
        }
        request
    }

    #[doc(hidden)]
    pub fn program(self) -> PaneProgram {
        self.program
    }
}

impl fmt::Debug for ProgramRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ProgramRequest")
            .field("size", &self.size)
            .field("retain", &self.retain)
            .finish_non_exhaustive()
    }
}

/// How the retained terminal process ended.
///
/// # Examples
///
/// ```
/// use libtmux_core::ProgramExit;
///
/// assert_ne!(ProgramExit::Status(7), ProgramExit::Status(0));
/// ```
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ProgramExit {
    /// The process exited with this status.
    Status(u8),
    /// The signal in tmux's native spelling for the host.
    Signal(TmuxText),
}

/// A collected process outcome and its final visible terminal screen.
///
/// Standard output and standard error reach the same terminal. The screen is
/// bounded by the terminal geometry and the client's output limit. Capture
/// omits scrollback, trailing empty rows and output from tmux capture hooks.
///
/// # Examples
///
/// ```
/// # fn report(completion: libtmux_core::ProgramCompletion) {
/// for line in completion.screen {
///     println!("{}", line.to_string_lossy());
/// }
/// # }
/// # report(libtmux_core::ProgramCompletion {
/// #     exit: libtmux_core::ProgramExit::Status(7),
/// #     screen: vec![libtmux_core::TmuxText::from("last line")],
/// # });
/// ```
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProgramCompletion {
    /// The process's exit status or signal.
    pub exit: ProgramExit,
    /// Rows from the visible terminal after the exit hook.
    pub screen: Vec<TmuxText>,
}

const TOKEN: &str = "@libtmux_program";
const PID: &str = "@libtmux_program_pid";
const TTY: &str = "@libtmux_program_tty";
const EXITED: &str = "@libtmux_program_exit";

#[doc(hidden)]
#[derive(Clone, Debug)]
pub struct ProgramLease {
    receipt: CreatedSession,
    token: String,
}

impl ProgramLease {
    #[must_use]
    pub fn new(receipt: CreatedSession, nonce: CreationNonce) -> Self {
        Self {
            receipt,
            token: nonce.encoded(),
        }
    }

    #[must_use]
    pub const fn pane(&self) -> &PaneKey {
        self.receipt.pane()
    }

    #[must_use]
    pub fn session(&self) -> SessionId {
        self.receipt.session()
    }

    #[must_use]
    pub fn pane_id(&self) -> PaneId {
        self.pane().id()
    }

    fn target(&self, command: &'static str) -> Command {
        Command::new(command)
            .arg("-t")
            .arg(self.pane_id().to_string())
    }

    fn placement(&self) -> String {
        let generation = self.pane().generation();
        let fields = [
            ("pid", generation.pid().to_string()),
            ("start_time", generation.unix_start_time().to_string()),
            ("session_id", self.session().to_string()),
            ("window_id", self.receipt.window().to_string()),
            ("pane_id", self.pane_id().to_string()),
            ("window_linked_sessions", "1".to_owned()),
        ];
        fields
            .into_iter()
            .rev()
            .fold("1".to_owned(), |rest, (field, value)| {
                format!("#{{&&:#{{==:#{{{field}}},{value}}},{rest}}}")
            })
    }

    fn token(&self) -> String {
        format!("#{{==:#{{{TOKEN}}},{}}}", self.token)
    }

    fn active() -> String {
        format!("#{{&&:#{{{PID}}},#{{==:#{{pane_pid}},#{{{PID}}}}}}}")
    }

    fn terminal() -> String {
        format!("#{{&&:#{{{TTY}}},#{{==:#{{pane_tty}},#{{{TTY}}}}}}}")
    }

    fn ready(&self) -> String {
        format!(
            "#{{&&:#{{pane_dead}},#{{==:#{{{EXITED}}},{}}}}}",
            self.token
        )
    }

    fn condition(&self, clause: &str) -> String {
        format!(
            "#{{&&:{},#{{&&:{},{clause}}}}}",
            self.placement(),
            self.token()
        )
    }

    fn pinned(&self, clause: &str) -> String {
        self.condition(&format!("#{{&&:{},{clause}}}", Self::terminal()))
    }

    fn guard(&self, condition: String) -> Command {
        self.target("if-shell")
            .arg("-F")
            .arg(condition)
            .arg("")
            .arg("}")
    }

    fn placeholder(&self) -> String {
        format!(
            "#{{&&:{},#{{m:*libtmux-program-{}*,#{{pane_start_command}}}}}}",
            self.placement(),
            self.token
        )
    }

    fn gate(&self) -> String {
        format!("libtmux-run-{}", self.token)
    }

    fn observation_marker(&self) -> String {
        format!("libtmux-program:{}:", self.token)
    }

    fn list_pane(&self, format: &str) -> Command {
        self.target("list-panes")
            .arg("-f")
            .arg(format!("#{{==:#{{pane_id}},{}}}", self.pane_id()))
            .arg("-F")
            .arg(format!("{}{format}", self.observation_marker()))
    }

    /// Select the one matching native pane row from a command's output.
    #[must_use]
    pub fn observation_row<'a>(&self, output: &'a [u8]) -> Option<&'a [u8]> {
        let marker = self.observation_marker();
        let mut rows = output
            .split_inclusive(|byte| *byte == b'\n')
            .filter_map(|row| row.strip_suffix(b"\n")?.strip_prefix(marker.as_bytes()));
        let row = rows.next()?;
        rows.next().is_none().then_some(row)
    }

    pub fn prepare(&self) -> CommandChain {
        let pane = self.pane_id().to_string();
        let session = self.session().to_string();
        let set = || self.target("set-option").arg("-p");
        // An inherited hook could suspend the launch before its identity is recorded.
        CommandChain::new(self.guard(self.placeholder()))
            .then(
                Command::new("set-hook")
                    .arg("-t")
                    .arg(&session)
                    .arg("after-set-option")
                    .arg("if-shell -F 0 '' ''"),
            )
            .then(self.guard(self.placeholder()))
            .then(set().arg("remain-on-exit").arg("on"))
            .then(set().arg("remain-on-exit-format").arg(""))
            .then(set().arg(TOKEN).arg(&self.token))
            .then(set().arg("-F").arg(PID).arg("#{pane_pid}"))
            .then(
                Command::new("set-hook")
                    .arg("-t")
                    .arg(session)
                    .arg("pane-died")
                    .arg(format!("set-option -qp -t {pane} {EXITED} {}", self.token)),
            )
    }

    pub fn launch(&self, program: PaneProgram, tmux: &OsStr, socket: &Path) -> CommandChain {
        let gate = PaneProgram {
            executable: "/bin/sh".into(),
            arguments: [
                OsString::from("-c"),
                r#""$1" -N -S "$2" wait-for "$0" || exit; shift 2; exec "$@""#.into(),
                self.gate().into(),
                tmux.into(),
                socket.as_os_str().into(),
                program.executable,
            ]
            .into_iter()
            .chain(program.arguments)
            .collect(),
        };
        CommandChain::new(self.guard(self.condition(&Self::active())))
            .then(self.target("respawn-pane").arg("-k").pane_program(gate))
            .then(
                self.target("set-option")
                    .arg("-pF")
                    .arg(PID)
                    .arg("#{pane_pid}"),
            )
            .then(
                self.target("set-option")
                    .arg("-pF")
                    .arg(TTY)
                    .arg("#{pane_tty}"),
            )
            .then(self.list_pane("#{pane_tty}"))
    }

    pub fn gate_waiter(&self) -> CommandChain {
        CommandChain::new(self.guard(self.pinned(&Self::active())))
            .then(Command::new("wait-for").arg("-l").arg(self.gate()))
    }

    pub fn release_gate(&self, waiter: OsString) -> CommandChain {
        CommandChain::new(self.guard(self.pinned(&Self::active()))).then(
            Command::new("wait-for")
                .arg("-w")
                .arg(waiter)
                .arg(self.gate()),
        )
    }

    pub fn observation(&self) -> Command {
        self.list_pane(&format!(
            "{}|{}|{}|#{{pane_pid}}|#{{pane_height}}|#{{pane_dead_status}}|#{{pane_dead_signal}}",
            self.pinned("1"),
            Self::active(),
            self.ready(),
        ))
    }

    pub fn capture(&self, height: u32) -> CommandChain {
        CommandChain::new(self.guard(self.pinned(&self.ready())))
            .then(
                self.target("if-shell")
                    .arg("-F")
                    .arg(format!("#{{==:#{{pane_height}},{height}}}"))
                    .arg("")
                    .arg(self.height_change_marker()),
            )
            .then(self.target("capture-pane").arg("-p"))
    }

    fn height_change_marker(&self) -> String {
        format!("libtmux-program-height-{}", self.token)
    }

    #[must_use]
    pub fn capture_height_changed(&self, result: &CommandResult) -> bool {
        result.exit_code() == Some(1)
            && result.stdout().is_empty()
            && result.stderr()
                == format!("unknown command: {}\n", self.height_change_marker()).as_bytes()
    }

    /// Read the captured viewport before any output added by hooks.
    ///
    /// # Errors
    /// Returns a refusal or a framing error if the viewport is incomplete.
    pub fn decode_screen(
        height: NonZeroU32,
        capture: CommandResult,
    ) -> Result<Vec<TmuxText>, crate::Error> {
        let status = capture.exit_code();
        let (stdout, stderr) = capture.into_streams();
        let capture = crate::OrdinaryPaneObservation::decode_capture_rows(
            status,
            stdout,
            &stderr,
            false,
            u64::from(height.get()),
        )?;
        let mut screen: Vec<_> = capture
            .split(|byte| *byte == b'\n')
            .map(|line| TmuxText::from(line.to_vec()))
            .collect();
        while screen.last().is_some_and(|line| line.as_bytes().is_empty()) {
            screen.pop();
        }
        Ok(screen)
    }

    pub fn cleanup(&self) -> CommandChain {
        let still_owned = format!("#{{||:{},{}}}", Self::active(), self.ready());
        CommandChain::new(self.guard(self.pinned(&still_owned))).then(self.target("kill-pane"))
    }

    pub fn cleanup_preparation(&self) -> CommandChain {
        CommandChain::new(self.guard(self.placeholder())).then(self.target("kill-pane"))
    }

    pub fn cleanup_gate(&self) -> CommandChain {
        CommandChain::new(self.guard(self.condition(&Self::active())))
            .then(self.target("kill-pane"))
    }

    pub fn send_line(&self, text: OsString) -> CommandChain {
        let guard = || self.guard(self.pinned(&Self::active()));
        CommandChain::new(guard())
            .then(
                self.target("send-keys")
                    .arg("-l")
                    .arg("--")
                    .sensitive_arg(text),
            )
            .then(guard())
            .then(self.target("send-keys").arg("Enter"))
    }

    pub fn resize(&self, columns: u32, rows: u32) -> CommandChain {
        let single = format!("#{{&&:{},#{{==:#{{window_panes}},1}}}}", Self::active());
        CommandChain::new(self.guard(self.pinned(&single))).then(
            Command::new("resize-window")
                .arg("-t")
                .arg(self.receipt.window().to_string())
                .arg("-x")
                .arg(columns.to_string())
                .arg("-y")
                .arg(rows.to_string()),
        )
    }
}
