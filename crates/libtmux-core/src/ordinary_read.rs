//! Ordinary subprocess observations without acquiring a control client.

use std::ffi::OsString;
use std::path::Path;

use crate::program::{ProgramHold, ProgramPane, ProgramSight, ProgramStage};
use crate::{
    CommandKind, CreationNonce, Error, ObservePane, PaneExit, PaneId, PaneKey, TmuxText,
    TmuxVersion, parse_number,
};

/// Reads the PID and whole-second start time of a running daemon.
///
/// The ordinary client uses a nonce-bound diagnostic from `run-shell -C`.
/// This avoids running the user's `after-display-message` hook while
/// discovering the generation of a handle.
///
/// # Examples
///
/// ```
/// use libtmux_core::{CreationNonce, OrdinaryGenerationProbe};
///
/// let probe = OrdinaryGenerationProbe::new(CreationNonce::from_bytes([0x42; 16]));
/// assert_eq!(probe.arguments()[0], "-N");
/// ```
pub struct OrdinaryGenerationProbe {
    marker: String,
}

impl std::fmt::Debug for OrdinaryGenerationProbe {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("OrdinaryGenerationProbe(<redacted>)")
    }
}

impl OrdinaryGenerationProbe {
    /// Prepare a request with fresh driver-supplied entropy.
    #[must_use]
    pub fn new(nonce: CreationNonce) -> Self {
        Self {
            marker: format!("libtmux-generation:{}:", nonce.encoded()),
        }
    }

    /// Encode a non-starting client for an already-running daemon.
    #[must_use]
    pub fn arguments(&self) -> Vec<OsString> {
        [
            "-N",
            "run-shell",
            "-C",
            &format!("{}#{{pid}},#{{start_time}}", self.marker),
        ]
        .map(OsString::from)
        .into()
    }

    /// Run a native read only on the daemon that supplied the handle.
    ///
    /// Only drivers preparing a typed read may use this. The match branch
    /// holds the entire read because a `run-shell -C` diagnostic does not
    /// stop later commands. Unlike invalid syntax, it fires no error hook.
    ///
    /// # Errors
    ///
    /// Rejects arguments outside the text grammar of the generated reads.
    #[doc(hidden)]
    pub fn guard_read(
        &self,
        expected: crate::ServerGeneration,
        arguments: &[OsString],
    ) -> Result<Vec<OsString>, Error> {
        // Tokio carries -N in the request prefix when lowering a listing.
        let (flags, words) = arguments.split_at(usize::from(
            arguments.first().is_some_and(|word| word == "-N"),
        ));
        let mut line = String::new();
        for word in words {
            if !line.is_empty() {
                line.push(' ');
            }
            if word == ";" {
                line.push(';');
            } else {
                line.push_str(
                    &crate::command::render_control_mode_token(word).ok_or(Error::FramedRead)?,
                );
            }
        }
        let mut argv = flags.to_vec();
        expected
            .queue_condition()
            .arg(line)
            .sensitive_arg(format!(
                "run-shell -C '{}#{{pid}},#{{start_time}}'",
                self.marker
            ))
            .extend_argv(&mut argv);
        Ok(argv)
    }

    /// Classify only the exact diagnostic from this queue's refusal branch.
    ///
    /// # Errors
    ///
    /// Returns the mismatched generation or a decode error for a malformed report.
    #[doc(hidden)]
    pub fn check_read(
        &self,
        expected: crate::ServerGeneration,
        result: &crate::driver::CommandResult,
        late: bool,
    ) -> Result<(), crate::driver::Error> {
        if !probe_message(result.stderr())
            .is_some_and(|bytes| bytes.starts_with(self.marker.as_bytes()))
        {
            return Ok(());
        }
        let found = self.decode(result.exit_code(), result.stdout(), result.stderr(), late)?;
        Err(Self::changed(expected, found))
    }

    pub(crate) fn changed(
        expected: crate::ServerGeneration,
        found: crate::ServerGeneration,
    ) -> crate::driver::Error {
        if found == expected {
            return Error::InvalidKey.into();
        }
        crate::driver::Error::ServerGenerationChanged { expected, found }
    }

    /// Read exactly one matching diagnostic with two decimal fields.
    ///
    /// # Errors
    ///
    /// Returns an observation error on a late, interrupted, unrelated or malformed reply.
    pub fn decode(
        &self,
        status: Option<i32>,
        stdout: &[u8],
        stderr: &[u8],
        late: bool,
    ) -> Result<crate::ServerGeneration, Error> {
        if late {
            return Err(Error::LateObservation {
                operation: CommandKind::ServerGeneration,
            });
        }
        if status != Some(1) || !stdout.is_empty() {
            return Err(Error::FramedRead);
        }
        Self::parse_generation(probe_report(stderr, &self.marker).ok_or(Error::InvalidKey)?)
    }

    pub(crate) fn capture_refusal(&self) -> String {
        // list-commands formats one row without running display-message or its hook.
        format!(
            "list-commands -F '{}#{{pid}},#{{start_time}}' display-message",
            self.marker
        )
    }

    pub(crate) fn decode_capture_refusal(
        &self,
        bytes: &[u8],
    ) -> Result<crate::ServerGeneration, Error> {
        let row = marked_report(bytes, &self.marker).ok_or(Error::FramedRead)?;
        Self::parse_generation(row)
    }

    pub(crate) fn parse_generation(report: &str) -> Result<crate::ServerGeneration, Error> {
        let (pid, started) = report.split_once(',').ok_or(Error::InvalidKey)?;
        let pid = parse_number::<u32>(pid)
            .filter(|pid| *pid > 0)
            .ok_or(Error::InvalidKey)?;
        let started = parse_number::<i64>(started)
            .filter(|seconds| crate::snapshot::unix_time(*seconds).is_some())
            .ok_or(Error::InvalidKey)?;
        Ok(crate::ServerGeneration::from_raw(pid, started))
    }
}

fn probe_report<'a>(stderr: &'a [u8], marker: &str) -> Option<&'a str> {
    marked_report(probe_message(stderr)?, marker)
}

fn marked_report<'a>(message: &'a [u8], marker: &str) -> Option<&'a str> {
    std::str::from_utf8(marked_bytes(message, marker)?).ok()
}

fn marked_bytes<'a>(message: &'a [u8], marker: &str) -> Option<&'a [u8]> {
    message.strip_prefix(marker.as_bytes())?.strip_suffix(b"\n")
}

fn probe_message(stderr: &[u8]) -> Option<&[u8]> {
    stderr.strip_prefix(b"unknown command: ")
}

/// A hook-free metadata request bound to a nonce chosen by the native driver.
///
/// The driver supplies fresh OS entropy for each request. The intentionally
/// unknown command is expanded and rejected by `run-shell -C`; it never
/// acquires a control client or invokes an observation's `after-` hook.
///
/// # Examples
///
/// ```
/// use libtmux_core::{CreationNonce, OrdinaryPaneProbe};
///
/// let nonce = CreationNonce::from_bytes([0x42; 16]);
/// let probe = OrdinaryPaneProbe::new("%7".parse()?, nonce);
/// let arguments = probe.arguments();
/// assert_eq!(arguments[1], "run-shell");
/// # Ok::<(), libtmux_core::IdParseError>(())
/// ```
pub struct OrdinaryPaneProbe {
    pane: PaneId,
    marker: String,
    nonce: CreationNonce,
    include_exit: bool,
    include_program: bool,
}

impl std::fmt::Debug for OrdinaryPaneProbe {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("OrdinaryPaneProbe")
            .field("pane", &self.pane)
            .finish_non_exhaustive()
    }
}

impl OrdinaryPaneProbe {
    /// Prepare a probe using a fresh nonce supplied by the native driver.
    #[must_use]
    pub fn new(pane: PaneId, nonce: CreationNonce) -> Self {
        Self {
            pane,
            marker: format!("libtmux-pane:{}:", nonce.encoded()),
            nonce,
            include_exit: false,
            include_program: false,
        }
    }

    /// Request the exit evidence in the same report as the death flag.
    #[doc(hidden)]
    #[must_use]
    pub fn with_exit(mut self) -> Self {
        self.include_exit = true;
        self.marker = format!("libtmux-pane:exit:{}:", self.nonce.encoded());
        self
    }

    /// Request, with the exit, whether the pane holds the program a scope started.
    pub(crate) fn with_program(self) -> Self {
        let probe = self.with_exit();
        Self {
            include_program: true,
            marker: format!("libtmux-pane:program:{}:", probe.nonce.encoded()),
            ..probe
        }
    }

    /// Encode an ordinary, non-starting client with an exact pane target.
    #[must_use]
    pub fn arguments(&self) -> Vec<OsString> {
        let program = if self.include_program {
            let hold = ProgramPane::new(&self.pane).hold();
            format!(
                ",#{{history_limit}},#{{history_collected}},#{{alternate_on}},#{{pane_pid}},{hold}"
            )
        } else {
            String::new()
        };
        let exit = if self.include_exit {
            ",#{pane_dead_status},#{q:pane_dead_signal}"
        } else {
            ""
        };
        [
            "-N",
            "run-shell",
            "-C",
            "-t",
            self.pane.as_ref(),
            &format!(
                "{}#{{pid}},#{{start_time}},#{{pane_id}},#{{pane_height}},#{{version}},#{{history_size}},#{{pane_dead}}{program}{exit}",
                self.marker
            ),
        ]
        .map(OsString::from)
        .into()
    }

    /// Decode the ordinary client's response for the exact requested pane.
    #[doc(hidden)]
    pub fn decode_result(
        self,
        socket: &Path,
        result: &crate::driver::CommandResult,
        late: bool,
    ) -> Result<OrdinaryPaneObservation, Error> {
        if !late
            && matches!(
                result.refusal_for("observe pane"),
                Some(crate::driver::Error::ObjectGone {
                    kind: crate::driver::ObjectKind::Pane, id, ..
                }) if id == self.pane.as_ref()
            )
        {
            return Err(Error::PaneNotFound(self.pane));
        }
        self.decode(
            socket,
            result.exit_code(),
            result.stdout(),
            result.stderr(),
            late,
        )
    }

    /// Validate the exact diagnostic and qualify its pane generation and extent.
    ///
    /// # Errors
    ///
    /// Rejects late, malformed, unrelated or unsupported reports. A complete
    /// report naming a different pane returns [`Error::StalePane`]. tmux can
    /// select an attached client's current pane when the requested pane is
    /// gone. Payload bytes and the nonce are excluded from errors.
    pub fn decode(
        &self,
        socket: &Path,
        status: Option<i32>,
        stdout: &[u8],
        stderr: &[u8],
        late: bool,
    ) -> Result<OrdinaryPaneObservation, Error> {
        if let Some(error) = Error::absent_socket(socket, status, stdout, stderr, late) {
            return Err(error);
        }
        if late {
            return Err(Error::LateObservation {
                operation: CommandKind::ListPanes,
            });
        }
        if status != Some(1) || !stdout.is_empty() {
            return Err(Error::FramedRead);
        }
        if let Some(error) = crate::version::unsupported_probe(stderr.trim_ascii()) {
            return Err(error.into());
        }
        let report = probe_message(stderr)
            .and_then(|message| marked_bytes(message, &self.marker))
            .ok_or(Error::InvalidKey)?;
        let (metadata, exit) = if self.include_exit {
            split_exit(report)?
        } else {
            (report, None)
        };
        let report = std::str::from_utf8(metadata).map_err(|_| Error::InvalidKey)?;
        let (report, program) = if self.include_program {
            let (report, program) = split_program(report)?;
            (report, Some(program))
        } else {
            (report, None)
        };
        let fields: Vec<_> = report.split(',').collect();
        let [pid, started, pane, height, version, history, dead] = fields.as_slice() else {
            return Err(Error::InvalidKey);
        };
        if parse_number::<u32>(pid).is_none_or(|pid| pid == 0)
            || parse_number::<u64>(started).is_none()
        {
            return Err(Error::InvalidKey);
        }
        let qualified = TmuxVersion::parse_output(format!("tmux {version}\n").as_bytes())?;
        qualified.ensure_supported()?;
        if exit.is_none()
            && [pane, height, history, dead]
                .iter()
                .all(|field| field.is_empty())
        {
            return Err(Error::PaneNotFound(self.pane.clone()));
        }
        let reported = pane.parse::<PaneId>().map_err(|_| Error::InvalidKey)?;
        let height = parse_number::<u32>(height)
            .filter(|height| *height > 0)
            .ok_or(Error::InvalidKey)?;
        let history = parse_number::<u32>(history).ok_or(Error::InvalidKey)?;
        let dead = match *dead {
            "0" => false,
            "1" => true,
            _ => return Err(Error::InvalidKey),
        };
        // With an attached client, run-shell may fall back to its current pane.
        if reported != self.pane {
            return Err(Error::StalePane);
        }
        let key = ObservePane::decode_rows(
            socket,
            &self.pane,
            format!("{pid} {started} {pane}\n").as_bytes(),
        )?;
        let program =
            program.map(|program| program.hold(ProgramStage::new(exit.is_some(), dead), history));
        Ok(OrdinaryPaneObservation {
            key,
            height,
            history,
            dead,
            exit,
            program,
            version: (*version).to_owned(),
            nonce: self.nonce,
        })
    }
}

fn split_exit(report: &[u8]) -> Result<(&[u8], Option<PaneExit>), Error> {
    let mut fields = report.rsplitn(3, |&byte| byte == b',');
    let signal = fields.next().ok_or(Error::InvalidKey)?;
    let status = fields.next().ok_or(Error::InvalidKey)?;
    let metadata = fields.next().ok_or(Error::InvalidKey)?;
    let exit = match (status, signal) {
        (b"", b"") => None,
        (code, b"") => {
            let code = std::str::from_utf8(code).map_err(|_| Error::InvalidKey)?;
            Some(PaneExit::Exited(
                parse_number(code).ok_or(Error::InvalidKey)?,
            ))
        }
        (b"", bytes) if !bytes.iter().any(u8::is_ascii_control) => {
            Some(PaneExit::Signalled(TmuxText::from(bytes.to_vec())))
        }
        _ => return Err(Error::InvalidKey),
    };
    Ok((metadata, exit))
}

/// The fields a probe adds for a program.
struct ProgramFields {
    /// The digit of [`ProgramPane::hold`].
    held: u8,
    named: bool,
    /// The most rows the pane's scrollback holds.
    limit: u32,
    /// How many rows tmux dropped from it, which tmux before 3.8 does not say.
    dropped: Option<u32>,
    /// Whether the program is on the alternate screen.
    alternate: bool,
}

impl ProgramFields {
    fn hold(&self, stage: ProgramStage, history: u32) -> ProgramHold {
        match self.held {
            b'1' => ProgramHold::Program(ProgramSight {
                named: self.named,
                stage,
                missing_rows: self.may_miss_rows(history),
                alternate: self.alternate,
            }),
            b'0' => ProgramHold::Other,
            held => ProgramHold::Unrecorded {
                hooked: held == b'3',
            },
        }
    }

    /// Whether a pane that now holds `history` rows of scrollback lacks others.
    ///
    /// A full scrollback loses its oldest tenth. tmux 3.8 counts those rows.
    /// Before that, one within a tenth of its limit may have lost some. A pane
    /// without scrollback loses each row that leaves the screen, uncounted.
    /// The alternate screen hides the rows of the main one.
    fn may_miss_rows(&self, history: u32) -> bool {
        let full = self.limit - (self.limit / 10).max(1).min(self.limit);
        self.alternate || self.limit == 0 || self.dropped.map_or(history >= full, |rows| rows > 0)
    }
}

fn split_program(report: &str) -> Result<(&str, ProgramFields), Error> {
    let mut fields = report.rsplitn(6, ',');
    // tmux gives up 100 ms after it began a format, and the choice is then empty.
    let Some(&[held @ b'0'..=b'3']) = fields.next().map(str::as_bytes) else {
        return Err(Error::InvalidKey);
    };
    let named = fields.next().is_some_and(|process| !process.is_empty());
    let alternate = fields.next() == Some("1");
    let dropped = match fields.next() {
        Some("") => None,
        rows => Some(rows.and_then(parse_number).ok_or(Error::InvalidKey)?),
    };
    let limit = match fields.next() {
        // A pane that is gone has no scrollback, and the metadata says it is gone.
        Some("") => 0,
        rows => rows.and_then(parse_number).ok_or(Error::InvalidKey)?,
    };
    let metadata = fields.next().ok_or(Error::InvalidKey)?;
    let program = ProgramFields {
        held,
        named,
        limit,
        dropped,
        alternate,
    };
    Ok((metadata, program))
}

/// A pane generation and viewport extent verified by an ordinary metadata probe.
///
/// Capture checks the same endpoint, generation, version and height in its
/// daemon queue. Exactly the viewport's rows belong to the capture; later
/// hook output cannot become screen content.
///
/// # Examples
///
/// ```
/// use libtmux_core::{CreationNonce, OrdinaryPaneProbe};
/// use std::path::Path;
///
/// let probe = OrdinaryPaneProbe::new("%7".parse()?, CreationNonce::from_bytes([0; 16]));
/// let report = b"unknown command: libtmux-pane:00000000000000000000000000000000:123,456,%7,24,3.4,0,0\n";
/// let observed = probe.decode(Path::new("/tmp/recorded.sock"), Some(1), b"", report, false)?;
/// assert_eq!(observed.key().id().as_ref(), "%7");
/// assert_eq!(observed.key().generation().pid(), 123);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Debug)]
pub struct OrdinaryPaneObservation {
    key: PaneKey,
    height: u32,
    history: u32,
    dead: bool,
    exit: Option<PaneExit>,
    program: Option<ProgramHold>,
    version: String,
    nonce: CreationNonce,
}

impl OrdinaryPaneObservation {
    /// The exact pane ID and generation reported by the probe.
    #[must_use]
    pub const fn key(&self) -> &PaneKey {
        &self.key
    }

    /// Whether the process was dead in the observed pane metadata.
    #[doc(hidden)]
    #[must_use]
    pub const fn pane_dead(&self) -> bool {
        self.dead
    }

    /// The retained process result, once both death and its cause are visible.
    ///
    /// For an owned program the result is enough.
    #[doc(hidden)]
    #[must_use]
    pub fn into_exit(self) -> Option<PaneExit> {
        if self.dead || self.sight().is_some() {
            self.exit
        } else {
            None
        }
    }

    /// What the pane holds, for a probe that asked about an owned program.
    pub(crate) const fn program(&self) -> Option<ProgramHold> {
        self.program
    }

    const fn sight(&self) -> Option<&ProgramSight> {
        match &self.program {
            Some(ProgramHold::Program(sight)) => Some(sight),
            _ => None,
        }
    }

    /// Encode a same-queue generation and height check followed by capture.
    ///
    /// An observation of an owned program checks that the pane still holds it.
    ///
    /// # Errors
    ///
    /// Rejects another endpoint or a key that differs from this observation.
    pub fn capture_arguments(&self, socket: &Path, key: &PaneKey) -> Result<Vec<OsString>, Error> {
        self.capture_arguments_checked(socket, key, false, false)
    }

    /// Encode a capture guard that also checks the observed history extent.
    ///
    /// For an owned program it also checks which screen the pane shows.
    ///
    /// # Errors
    ///
    /// Rejects another endpoint or a key that differs from this observation.
    #[doc(hidden)]
    pub fn capture_range_arguments(
        &self,
        socket: &Path,
        key: &PaneKey,
    ) -> Result<Vec<OsString>, Error> {
        self.capture_arguments_checked(socket, key, true, false)
    }

    /// Encode a capture guard checking the observed process state.
    ///
    /// # Errors
    ///
    /// Rejects another endpoint or a key that differs from this observation.
    #[doc(hidden)]
    pub fn capture_look_arguments(
        &self,
        socket: &Path,
        key: &PaneKey,
    ) -> Result<Vec<OsString>, Error> {
        self.capture_arguments_checked(socket, key, false, true)
    }

    fn capture_arguments_checked(
        &self,
        socket: &Path,
        key: &PaneKey,
        check_history: bool,
        check_dead: bool,
    ) -> Result<Vec<OsString>, Error> {
        if socket != key.server_identity().socket_path() {
            return Err(Error::WrongEndpoint);
        }
        if key != &self.key {
            return Err(Error::StalePane);
        }
        let pane = key.id().to_string();
        let pid = key.generation().pid();
        let started = key.generation().unix_start_time();
        let height = self.height;
        let extent = if check_dead {
            format!("#{{==:#{{pane_dead}},{}}}", u8::from(self.dead))
        } else {
            format!("#{{==:#{{pane_height}},{height}}}")
        };
        let predicate = format!(
            "#{{&&:#{{==:#{{pane_id}},{pane}}},#{{&&:#{{==:#{{pid}},{pid}}},#{{&&:#{{==:#{{start_time}},{started}}},{extent}}}}}}}"
        );
        let predicate = format!("#{{&&:{predicate},#{{==:#{{version}},{}}}}}", self.version);
        let predicate = if self.sight().is_some() {
            let held = ProgramPane::new(&key.id()).condition();
            format!("#{{&&:{predicate},{held}}}")
        } else {
            predicate
        };
        let mut arguments = [
            "-N", "if-shell", "-F", "-t", &pane, &predicate, "", "}", ";",
        ]
        .map(OsString::from)
        .to_vec();
        if check_history {
            let mut extent = format!("#{{==:#{{history_size}},{}}}", self.history);
            if let Some(sight) = self.sight() {
                let alternate = u8::from(sight.alternate);
                extent = format!("#{{&&:{extent},#{{==:#{{alternate_on}},{alternate}}}}}");
            }
            // An identity or capture error must retain its own diagnosis.
            arguments.extend(
                [
                    "if-shell",
                    "-F",
                    "-t",
                    &pane,
                    &extent,
                    "",
                    &self.changed_extent_marker(),
                    ";",
                ]
                .map(OsString::from),
            );
        }
        arguments.extend(["capture-pane", "-p", "-t", &pane].map(OsString::from));
        Ok(arguments)
    }

    fn changed_extent_marker(&self) -> String {
        format!("libtmux-capture-extent-{}", self.nonce.encoded())
    }

    /// Encode the same checked viewport read, optionally retaining ANSI escapes.
    ///
    /// # Errors
    ///
    /// Refuses the endpoint and generation mismatches checked by `capture_arguments`.
    #[doc(hidden)]
    pub fn capture_arguments_with_escapes(
        &self,
        socket: &Path,
        key: &PaneKey,
        escapes: bool,
    ) -> Result<Vec<OsString>, Error> {
        let mut arguments = self.capture_arguments(socket, key)?;
        if escapes {
            arguments.push(OsString::from("-e"));
        }
        Ok(arguments)
    }

    /// Return the viewport bytes only after a successful, timely collection.
    ///
    /// # Errors
    ///
    /// Rejects the stale branch, a failed hook, missing rows, client failure or
    /// deadline. A failed observation never returns a partial screen.
    pub fn decode_capture(
        &self,
        status: Option<i32>,
        stdout: Vec<u8>,
        stderr: &[u8],
        late: bool,
    ) -> Result<Vec<u8>, Error> {
        Self::decode_capture_rows(status, stdout, stderr, late, u64::from(self.height))
    }

    /// Isolate an unjoined capture using the same numeric bounds as tmux.
    ///
    /// The submitted range must match these bounds and its guard must check
    /// the history extent through `capture_range_arguments`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::CaptureRangeChanged`] for a change to scrollback size
    /// before capture. Rejects other failed, late or incomplete observations.
    #[doc(hidden)]
    pub fn decode_capture_range(
        &self,
        status: Option<i32>,
        stdout: Vec<u8>,
        stderr: &[u8],
        late: bool,
        range: (Option<&str>, Option<&str>),
    ) -> Result<Vec<u8>, Error> {
        // The command-error hook may add output after the guard refuses.
        let guard_report = stderr.split_inclusive(|byte| *byte == b'\n').next();
        if !late
            && status == Some(1)
            && guard_report.and_then(|line| probe_report(line, &self.changed_extent_marker()))
                == Some("")
        {
            return Err(Error::CaptureRangeChanged);
        }
        let top = self.capture_bound(range.0, true);
        let bottom = self.capture_bound(range.1, false);
        let rows = top.abs_diff(bottom) + 1;
        Self::decode_capture_rows(status, stdout, stderr, late, rows)
    }

    /// Decode a one-row `capture-pane -pPC` without its hook output.
    ///
    /// # Errors
    ///
    /// Rejects failed, late, truncated or invalid octal output without bytes.
    #[doc(hidden)]
    pub fn decode_pending_capture(
        &self,
        status: Option<i32>,
        stdout: Vec<u8>,
        stderr: &[u8],
        late: bool,
    ) -> Result<Vec<u8>, Error> {
        let wire = Self::decode_capture_rows(status, stdout, stderr, late, 1)?;
        let mut decoded = Vec::with_capacity(wire.len());
        let mut input = wire[..wire.len() - 1].iter().copied();
        while let Some(byte) = input.next() {
            if byte == b'\\' {
                let high = input.next().filter(|byte| (b'0'..=b'3').contains(byte));
                let middle = input.next().filter(|byte| (b'0'..=b'7').contains(byte));
                let low = input.next().filter(|byte| (b'0'..=b'7').contains(byte));
                let (Some(high), Some(middle), Some(low)) = (high, middle, low) else {
                    return Err(Error::FramedRead);
                };
                decoded.push((high - b'0') * 64 + (middle - b'0') * 8 + (low - b'0'));
            } else {
                decoded.push(byte);
            }
        }
        if !decoded.ends_with(b"\n") {
            decoded.push(b'\n');
        }
        Ok(decoded)
    }

    fn capture_bound(&self, bound: Option<&str>, start: bool) -> u64 {
        let history = u64::from(self.history);
        let last = history + u64::from(self.height) - 1;
        if bound == Some("-") {
            return if start { 0 } else { last };
        }
        // tmux accepts positive numeric bounds only through SHRT_MAX.
        let line = bound
            .and_then(|text| text.parse::<i32>().ok())
            .filter(|line| *line <= i32::from(i16::MAX));
        let Some(line) = line else {
            return if start { history } else { last };
        };
        (i64::from(self.history) + i64::from(line))
            .clamp(0, i64::from(self.history) + i64::from(self.height) - 1)
            .unsigned_abs()
    }

    fn decode_capture_rows(
        status: Option<i32>,
        mut stdout: Vec<u8>,
        stderr: &[u8],
        late: bool,
        rows: u64,
    ) -> Result<Vec<u8>, Error> {
        crate::ordinary_capture::check_capture_status(status, &stdout, stderr, late)?;
        let index = usize::try_from(rows - 1).map_err(|_| Error::FramedRead)?;
        let end = stdout
            .iter()
            .enumerate()
            .filter(|(_, byte)| **byte == b'\n')
            .nth(index)
            .map(|(offset, _)| offset + 1)
            .ok_or(Error::FramedRead)?;
        stdout.truncate(end);
        Ok(stdout)
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::NewSession;

    fn probe() -> OrdinaryPaneProbe {
        OrdinaryPaneProbe::new("%7".parse().unwrap(), CreationNonce::from_bytes([0x12; 16]))
    }

    fn exit_report(fields: &[u8], late: bool) -> Result<OrdinaryPaneObservation, Error> {
        let probe = probe().with_exit();
        let mut report =
            format!("unknown command: {}123,456,%7,24,3.8,0,", probe.marker).into_bytes();
        report.extend_from_slice(fields);
        report.push(b'\n');
        probe.decode(Path::new("/socket"), Some(1), b"", &report, late)
    }

    #[test]
    fn pane_exit_waits_for_both_death_and_the_retained_result() {
        let pending = exit_report(b"1,,", false).unwrap();
        assert!(pending.pane_dead());
        assert_eq!(pending.into_exit(), None);
        for (fields, expected) in [
            (b"0,,".as_slice(), None),
            (b"0,37,", None),
            (b"0,,15", None),
            (b"1,0,", Some(PaneExit::Exited(0))),
            (b"1,255,", Some(PaneExit::Exited(255))),
            (b"1,,TERM", Some(PaneExit::Signalled("TERM".into()))),
            (b"1,,\xff", Some(PaneExit::Signalled(vec![0xff].into()))),
        ] {
            assert_eq!(exit_report(fields, false).unwrap().into_exit(), expected);
        }
    }

    #[test]
    fn pane_exit_refuses_ambiguous_malformed_and_late_evidence() {
        for fields in [
            b"1,37,15".as_slice(),
            b"1,256,",
            b"1,-1,",
            b"1,+1,",
            b"1,1",
            b"1,,TERM,extra",
            b"1,,TERM\nextra",
        ] {
            assert!(matches!(exit_report(fields, false), Err(Error::InvalidKey)));
        }
        assert!(matches!(
            exit_report(b"1,37,", true),
            Err(Error::LateObservation { .. })
        ));
    }

    fn program_report(fields: &str) -> Result<OrdinaryPaneObservation, Error> {
        let probe = probe().with_program();
        let report = format!(
            "unknown command: {}123,456,%7,24,3.8,0,{fields}\n",
            probe.marker
        );
        probe.decode(Path::new("/socket"), Some(1), b"", report.as_bytes(), false)
    }

    #[test]
    fn a_program_report_says_whether_the_pane_still_holds_the_program() {
        let sight = |named, stage| {
            ProgramHold::Program(ProgramSight {
                named,
                stage,
                missing_rows: false,
                alternate: false,
            })
        };
        let unrecorded = |hooked| ProgramHold::Unrecorded { hooked };
        for (fields, found) in [
            ("0,2000,,0,4242,1,,", sight(true, ProgramStage::Running)),
            ("0,2000,0,0,,1,,", sight(false, ProgramStage::Running)),
            ("1,2000,0,0,,1,7,", sight(false, ProgramStage::Closed)),
            ("1,2000,,0,4242,0,42,", ProgramHold::Other),
            ("0,2000,,0,4242,2,,", unrecorded(false)),
            ("0,2000,,0,4242,3,,", unrecorded(true)),
        ] {
            let observed = program_report(fields).unwrap();
            assert_eq!(ProgramHold::of(&observed), Some(found), "{fields}");
        }
        // tmux records the exit before it closes a pane with unread output.
        let open = program_report("0,2000,,0,4242,1,7,").unwrap();
        assert_eq!(
            ProgramHold::of(&open),
            Some(sight(true, ProgramStage::Ended))
        );
        assert_eq!(open.into_exit(), Some(PaneExit::Exited(7)));
        // The second and the third are what tmux leaves of a format it gave up on.
        for fields in [
            "0,2000,,0,4242,4,,",
            "0,2000,,0,4242,,,",
            "0,2000,,0,4242,,",
            "0,x,,0,4242,1,,",
            "0,2000,x,0,4242,1,,",
        ] {
            assert!(
                matches!(program_report(fields), Err(Error::InvalidKey)),
                "{fields}"
            );
        }
        // Another probe did not ask.
        let other = exit_report(b"0,,", false).unwrap();
        assert_eq!(ProgramHold::of(&other), None);
    }

    #[test]
    fn a_program_report_of_a_pane_that_is_gone_says_so() {
        // What tmux 3.6 and 3.8 print when no client is attached.
        let probe = probe().with_program();
        let report = format!("unknown command: {}123,456,,,3.8,,,,,,,0,,\n", probe.marker);
        let gone = probe.decode(Path::new("/socket"), Some(1), b"", report.as_bytes(), false);
        assert!(matches!(gone, Err(Error::PaneNotFound(_))), "{gone:?}");
    }

    #[test]
    fn rows_a_full_scrollback_may_have_lost_are_not_called_complete() {
        let observed = |rows: u32, limit: u32, dropped: &str, alternate: u8| {
            let probe = probe().with_program();
            let report = format!(
                "unknown command: {}123,456,%7,24,3.8,{rows},0,{limit},{dropped},{alternate},4242,1,,\n",
                probe.marker
            );
            let observed =
                probe.decode(Path::new("/socket"), Some(1), b"", report.as_bytes(), false);
            let Some(ProgramHold::Program(sight)) = ProgramHold::of(&observed.unwrap()) else {
                panic!("the pane holds the program");
            };
            sight.missing_rows
        };
        for (rows, limit, dropped, alternate, lost) in [
            // tmux 3.8 counts what it dropped.
            (2000, 2000, "0", 0, false),
            (1800, 2000, "200", 0, true),
            // Earlier releases leave 1800 to 2000 rows once they have dropped any.
            (1799, 2000, "", 0, false),
            (1800, 2000, "", 0, true),
            (4, 5, "", 0, true),
            (3, 5, "", 0, false),
            // Without scrollback nothing is counted.
            (0, 0, "0", 0, true),
            (0, 0, "", 0, true),
            // The alternate screen hides the main one.
            (10, 2000, "0", 1, true),
        ] {
            assert_eq!(
                observed(rows, limit, dropped, alternate),
                lost,
                "{rows} of {limit}, dropped {dropped:?}, alternate {alternate}"
            );
        }
    }

    #[test]
    fn a_capture_of_a_program_checks_what_the_pane_holds() {
        let held = ProgramPane::new(&"%7".parse().unwrap()).condition();
        let guard = |observed: &OrdinaryPaneObservation| {
            let arguments = observed.capture_arguments(Path::new("/socket"), observed.key());
            arguments.unwrap()[5].to_str().unwrap().to_owned()
        };
        let program = program_report("0,2000,,0,4242,1,,").unwrap();
        assert!(guard(&program).ends_with(&format!(",{held}}}")));
        assert!(!guard(&exit_report(b"0,,", false).unwrap()).contains(&held));

        // The rows belong to the screen the report names.
        for (fields, alternate) in [
            ("0,2000,,0,4242,1,,", "#{==:#{alternate_on},0}"),
            ("0,2000,,1,4242,1,,", "#{==:#{alternate_on},1}"),
        ] {
            let program = program_report(fields).unwrap();
            let range = program.capture_range_arguments(Path::new("/socket"), program.key());
            let extent = format!("#{{&&:#{{==:#{{history_size}},0}},{alternate}}}");
            assert!(range.unwrap().contains(&extent.into()), "{fields}");
        }
    }

    #[test]
    fn pane_observation_recognises_a_daemon_without_run_shell_command_mode() {
        let result = probe().decode(
            Path::new("/socket"),
            Some(1),
            b"",
            b"usage: run-shell [-b] [-t target-pane] shell-command\n",
            false,
        );
        assert!(
            matches!(result, Err(Error::Version(reason)) if matches!(*reason, crate::VersionError::UnsupportedTmuxVersion { .. }))
        );
    }

    #[test]
    fn a_clean_absent_endpoint_is_not_a_malformed_pane_key() {
        for stderr in [
            b"no server running on /socket\n".as_slice(),
            b"error connecting to /socket (No such file or directory)\n",
            b"error connecting to /socket (Connection refused)\n",
        ] {
            let error = probe()
                .decode(Path::new("/socket"), Some(1), b"", stderr, false)
                .unwrap_err();
            assert!(matches!(error, Error::ServerGone));
            assert_eq!(error.effect(), crate::Effect::Observation);
        }
    }

    #[test]
    fn unrelated_or_incomplete_diagnostics_do_not_establish_server_absence() {
        for (status, stdout, stderr, late) in [
            (
                Some(0),
                b"".as_slice(),
                b"no server running on /socket\n".as_slice(),
                false,
            ),
            (Some(1), b"", b"no server running on /socket\n", true),
            (
                Some(1),
                b"hook bytes",
                b"no server running on /socket\n",
                false,
            ),
            (Some(1), b"", b"no server running on /other\n", false),
            (Some(1), b"", b"no server running on /socket\nmore\n", false),
            (Some(1), b"", b"no server running on /socket\r\n", false),
            (Some(1), b"", b"no server running on /socket", false),
            (
                Some(1),
                b"",
                b"error connecting to /socket (Permission denied)\n",
                false,
            ),
            (Some(1), b"", b"server exited unexpectedly\n", false),
        ] {
            assert!(
                Error::absent_socket(Path::new("/socket"), status, stdout, stderr, late).is_none()
            );
        }
        let malformed = b"unknown command: libtmux-pane:12121212121212121212121212121212:bad,456,%7,24,3.4,0,0\n";
        assert!(matches!(
            probe().decode(Path::new("/socket"), Some(1), b"", malformed, false),
            Err(Error::InvalidKey)
        ));
    }

    fn observation(height: u32) -> OrdinaryPaneObservation {
        let diagnostic = format!(
            "unknown command: libtmux-pane:12121212121212121212121212121212:123,456,%7,{height},3.3a,0,0\n"
        );
        probe()
            .decode(
                Path::new("/example/socket"),
                Some(1),
                b"",
                diagnostic.as_bytes(),
                false,
            )
            .unwrap()
    }

    #[test]
    fn generation_requires_one_complete_nonce_bound_report() {
        let probe = OrdinaryGenerationProbe::new(CreationNonce::from_bytes([0x42; 16]));
        let report = |body: &str| format!("unknown command: {}{body}\n", probe.marker);
        let clean = report("123,456");
        assert_eq!(
            probe.decode(Some(1), b"", clean.as_bytes(), false).unwrap(),
            crate::ServerGeneration::from_raw(123, 456)
        );
        for bad in [
            "0,456",
            "1,+42",
            "9223372036854775807,1",
            "7,1 ",
            "7,1\n2,8",
            "7,1,2",
        ] {
            assert!(
                probe
                    .decode(Some(1), b"", report(bad).as_bytes(), false)
                    .is_err(),
                "{bad:?}"
            );
        }
        for (status, output, diagnostic, late) in [
            (Some(0), &b""[..], clean.as_bytes(), false),
            (Some(1), &b"hook"[..], clean.as_bytes(), false),
            (
                Some(1),
                &b""[..],
                b"unknown command: other:123,456\n",
                false,
            ),
            (Some(1), &b""[..], clean.as_bytes(), true),
        ] {
            assert!(probe.decode(status, output, diagnostic, late).is_err());
        }
    }

    #[test]
    fn only_a_complete_refusal_can_identify_the_replacement() {
        use crate::driver::{CommandResult, Error as DriverError, ProcessStatus, RequestId};
        use crate::{Command, ServerGeneration};

        let probe = OrdinaryGenerationProbe::new(CreationNonce::from_bytes([0x42; 16]));
        let expected = ServerGeneration::from_raw(123, 456);
        let read = |stderr: &str, stdout: &[u8], late| {
            let result = CommandResult::new(
                RequestId::new(1),
                Command::new("list-panes").summary(),
                ProcessStatus::from_block_outcome(false),
                stdout.to_vec(),
                stderr.as_bytes().to_vec(),
            );
            probe.check_read(expected, &result, late)
        };
        let refusal = format!("unknown command: {}789,456\n", probe.marker);
        assert!(matches!(
            read(&refusal, b"", false),
            Err(DriverError::ServerGenerationChanged { expected: old, found })
                if old == expected && found == ServerGeneration::from_raw(789, 456)
        ));
        for unrelated in [
            "syntax error\n",
            "unknown command: libtmux-generation:other:789,456\n",
            &format!("hook: {refusal}"),
        ] {
            read(unrelated, b"", false).unwrap();
        }
        for (stderr, stdout, late) in [
            (refusal.replace("789", "123"), b"".as_slice(), false),
            (refusal.replace("789", "bad"), b"", false),
            (refusal.clone(), b"hook", false),
            (refusal, b"", true),
        ] {
            let error = read(&stderr, stdout, late).unwrap_err();
            assert!(!error.is_object_gone(), "{error:?}");
        }
    }

    #[test]
    fn metadata_is_accepted_only_from_the_exact_hook_free_probe() {
        let expected = "unknown command: libtmux-pane:12121212121212121212121212121212:123,456,%7,3,3.3a,0,0\n";
        let observed = probe()
            .decode(
                Path::new("/example/socket"),
                Some(1),
                b"",
                expected.as_bytes(),
                false,
            )
            .unwrap();
        assert_eq!(observed.key().id().to_string(), "%7");
        assert_eq!(observed.key().generation().pid(), 123);
        for diagnostic in [
            "unknown command: libtmux-pane:99999999999999999999999999999999:123,456,%7,3,3.3a,0,0\n",
            "unknown command: libtmux-pane:12121212121212121212121212121212:123,456,%8,3,3.3a,0,0\n",
            "unknown command: libtmux-pane:12121212121212121212121212121212:123,456,%7,0,3.3a,0,0\n",
            "unknown command: libtmux-pane:12121212121212121212121212121212:123,456,%7,3,3.3a,0,0\nextra\n",
        ] {
            assert!(
                probe()
                    .decode(
                        Path::new("/example/socket"),
                        Some(1),
                        b"",
                        diagnostic.as_bytes(),
                        false
                    )
                    .is_err()
            );
        }
        assert!(
            probe()
                .decode(
                    Path::new("/example/socket"),
                    Some(1),
                    b"unexpected",
                    expected.as_bytes(),
                    false
                )
                .is_err()
        );
        assert!(
            probe()
                .decode(
                    Path::new("/example/socket"),
                    Some(0),
                    b"",
                    expected.as_bytes(),
                    false
                )
                .is_err()
        );
    }

    #[test]
    fn a_valid_probe_for_a_different_pane_reports_stale_identity() {
        let decode = |row: &str| {
            let diagnostic =
                format!("unknown command: libtmux-pane:12121212121212121212121212121212:{row}\n");
            probe().decode(
                Path::new("/example/socket"),
                Some(1),
                b"",
                diagnostic.as_bytes(),
                false,
            )
        };
        assert!(matches!(
            decode("123,456,%8,3,3.8,0,0"),
            Err(Error::StalePane)
        ));
        assert!(matches!(
            decode("123,456,%8,0,3.8,0,0"),
            Err(Error::InvalidKey)
        ));
        assert!(matches!(
            decode("123,456,pane,3,3.8,0,0"),
            Err(Error::InvalidKey)
        ));
    }

    #[test]
    fn unsupported_versions_are_not_qualified_by_valid_metadata() {
        let diagnostic =
            b"unknown command: libtmux-pane:12121212121212121212121212121212:123,456,%7,3,3.3,0,0\n";
        assert!(matches!(
            probe().decode(
                Path::new("/example/socket"),
                Some(1),
                b"",
                diagnostic,
                false
            ),
            Err(Error::Version(error)) if matches!(*error, crate::VersionError::UnsupportedTmuxVersion { .. })
        ));
    }

    #[test]
    fn an_exact_empty_pane_report_preserves_the_absent_target() {
        let report =
            b"unknown command: libtmux-pane:12121212121212121212121212121212:123,456,,,3.3a,,\n";
        assert!(matches!(
            probe().decode(Path::new("/example/socket"), Some(1), b"", report, false),
            Err(Error::PaneNotFound(pane)) if pane.to_string() == "%7"
        ));
    }

    #[test]
    fn capture_keeps_exact_screen_rows_and_excludes_successful_hook_output() {
        let observation = observation(3);
        let screen = b"wrap one\ninvalid-\xff\n\n";
        let mut reply = screen.to_vec();
        reply.extend_from_slice(b"hook output\n%begin 1 2 0\n");
        assert_eq!(
            observation
                .decode_capture(Some(0), reply, b"", false)
                .unwrap(),
            screen
        );
    }

    #[test]
    fn capture_rejects_incomplete_rows_failed_hooks_and_late_data() {
        for (status, stdout, stderr, late) in [
            (Some(0), b"one\ntwo\n".as_slice(), b"".as_slice(), false),
            (
                Some(0),
                b"one\ntwo\nthree".as_slice(),
                b"".as_slice(),
                false,
            ),
            (
                Some(1),
                b"one\ntwo\nthree\n".as_slice(),
                b"failed hook\n".as_slice(),
                false,
            ),
            (
                Some(0),
                b"one\ntwo\nthree\n".as_slice(),
                b"".as_slice(),
                true,
            ),
        ] {
            assert!(
                observation(3)
                    .decode_capture(status, stdout.to_vec(), stderr, late)
                    .is_err()
            );
        }
        let refused = observation(3)
            .decode_capture(Some(1), Vec::new(), b"syntax error\n", false)
            .unwrap_err();
        assert!(matches!(
            refused,
            Error::Command {
                operation: CommandKind::CapturePane,
                status: Some(1),
                ..
            }
        ));
        assert_eq!(refused.effect(), crate::Effect::Observation);
    }

    #[test]
    fn capture_refuses_a_key_from_another_endpoint_or_generation() {
        let observation = observation(3);
        let different_generation = NewSession::new("work")
            .decode(Path::new("/example/socket"), b"124 456 %7 $8 @9\n")
            .unwrap();
        assert!(matches!(
            observation
                .capture_arguments(Path::new("/example/socket"), different_generation.pane()),
            Err(Error::StalePane)
        ));
        assert!(matches!(
            observation.capture_arguments(Path::new("/other/socket"), observation.key()),
            Err(Error::WrongEndpoint)
        ));
    }

    #[test]
    fn ordinary_ranges_follow_native_clamping_and_exclude_hooks() {
        let mut observed = observation(3);
        observed.history = 4;
        for (range, rows) in [
            ((None, None), 3),
            ((Some("-"), None), 7),
            ((Some("-2"), Some("1")), 4),
            ((Some("3"), Some("-3")), 6),
            ((Some("2147483647"), Some("99")), 3),
            ((Some("-2147483648"), Some("0")), 5),
            ((Some("0"), Some("0")), 1),
        ] {
            let expected = b"row\n".repeat(rows);
            let wire = [expected.as_slice(), b"private-hook\n"].concat();
            assert_eq!(
                observed
                    .decode_capture_range(Some(0), wire, b"", false, range)
                    .unwrap(),
                expected,
                "{range:?}"
            );
        }
        let guarded = observed
            .capture_range_arguments(Path::new("/example/socket"), observed.key())
            .unwrap();
        assert!(
            guarded
                .iter()
                .any(|word| word.to_string_lossy().contains("#{history_size},4"))
        );
        let viewport = observed
            .capture_arguments(Path::new("/example/socket"), observed.key())
            .unwrap();
        assert!(!viewport[5].to_str().unwrap().contains("history_size"));
    }

    #[test]
    fn pending_octal_bytes_are_lossless_and_keep_native_final_newlines() {
        for (wire, expected) in [
            (
                b"\\033]part\\000after\\134slash\nprivate-hook\n".as_slice(),
                b"\x1b]part\0after\\slash\n".as_slice(),
            ),
            (b"\\377\\012\nprivate-hook\n", b"\xff\n"),
            (b"\nprivate-hook\n", b"\n"),
        ] {
            assert_eq!(
                observation(3)
                    .decode_pending_capture(Some(0), wire.to_vec(), b"", false)
                    .unwrap(),
                expected
            );
        }
        for wire in [
            b"\\12\n".as_slice(),
            b"\\400\n",
            b"\\0g0\n",
            b"missing newline",
        ] {
            assert!(
                observation(3)
                    .decode_pending_capture(Some(0), wire.to_vec(), b"", false)
                    .is_err()
            );
        }
    }
}
