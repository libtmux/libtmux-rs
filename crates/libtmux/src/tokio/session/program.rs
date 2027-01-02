//! Programs a session runs in a window of their own and removes afterwards.

use std::ffi::OsStr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use libtmux_core::driver::capabilities::PROGRAM_OWNED;
use libtmux_core::supervision::{ProgramHold, ProgramPane, ProgramSight, ProgramStage};
use libtmux_core::{CreationNonce, Effect, ServerGeneration};
pub use libtmux_core::{ProgramOutput, ProgramOutputLimits, ProgramReport, ProgramStop};
use rustix::fd::OwnedFd;
use rustix::io::Errno;
use rustix::process::{Pid, Signal, kill_process};

use crate::tokio::internal::listing::mutation_failure;
use crate::tokio::internal::time::{Instant, sleep};
use crate::tokio::internal::{operation, scoped};
use crate::tokio::pane::Pane;
use crate::tokio::{
    CaptureOptions, Command, CommandChain, Error, NewWindow, ObjectKind, PaneExit, PaneId, PaneKey,
    PaneProgram,
};

use super::Session;

/// What tmux says once it has ended the placeholder and cannot start the program.
const NO_PROCESS: &[u8] = b"respawn pane failed: fork failed";

/// How long a start waits for the placeholder's mark. Without it, output reads as truncated.
const MARK_WAIT: Duration = Duration::from_secs(5);

/// How long it waits before it looks for the mark again.
const MARK_PAUSE: Duration = Duration::from_millis(10);

/// How many times a read is tried while the program moves its scrollback.
const OUTPUT_ATTEMPTS: u8 = 3;

/// How long a read waits before it is tried again, which is one look of a wait.
const OUTPUT_PAUSE: Duration = Duration::from_millis(120);

/// The process tmux started for the program.
///
/// A Linux pidfd names one process for as long as it is open, so what is held
/// here stays the program when its ID is given to another process.
#[derive(Clone, Debug)]
struct ProgramProcess {
    id: Pid,
    /// The pidfd, or why there is none. Other platforms have none to give.
    held: Result<Arc<OwnedFd>, Errno>,
}

impl ProgramProcess {
    fn hold(id: Pid) -> Self {
        let held = open_process(id).map(Arc::new);
        Self { id, held }
    }

    /// Keep the process only if tmux had not recorded an exit after it was held.
    ///
    /// Otherwise its ID could have been given to another process before that.
    fn checked(self, stage: ProgramStage) -> Option<Self> {
        (stage == ProgramStage::Running).then_some(self)
    }

    /// Send `SIGTERM`, by ID only when there is no pidfd and tmux `named` the ID.
    fn stop(&self, named: bool) -> ProgramStop {
        let sent = match &self.held {
            Ok(held) => signal_process(held),
            // tmux reports a process this client cannot see, so the ID is not shared.
            Err(Errno::SRCH) => return ProgramStop::Unidentified,
            Err(_) if named => kill_process(self.id, Signal::TERM),
            Err(_) => return ProgramStop::Unidentified,
        };
        match sent {
            Ok(()) => ProgramStop::Requested,
            Err(Errno::SRCH) => ProgramStop::AlreadyEnded,
            Err(_) => ProgramStop::Refused,
        }
    }
}

#[cfg(target_os = "linux")]
fn open_process(process: Pid) -> Result<OwnedFd, Errno> {
    rustix::process::pidfd_open(process, rustix::process::PidfdFlags::empty())
}

#[cfg(not(target_os = "linux"))]
const fn open_process(_process: Pid) -> Result<OwnedFd, Errno> {
    Err(Errno::NOSYS)
}

#[cfg(target_os = "linux")]
fn signal_process(held: &OwnedFd) -> Result<(), Errno> {
    rustix::process::pidfd_send_signal(held, Signal::TERM)
}

#[cfg(not(target_os = "linux"))]
const fn signal_process(_held: &OwnedFd) -> Result<(), Errno> {
    Err(Errno::NOSYS)
}

/// Ask for a pane's process, in rows that [`listed_process`] reads.
fn list_process(pane: &PaneId) -> Command {
    Command::new("list-panes")
        .arg("-t")
        .arg(pane.as_ref())
        .arg("-F")
        .arg("#{pane_id} #{pane_pid}")
}

/// Find a pane's process in rows of `#{pane_id} #{pane_pid}`.
fn listed_process(rows: &[u8], pane: &PaneId) -> Option<Pid> {
    let process = rows.split(|&byte| byte == b'\n').find_map(|row| {
        row.strip_prefix(pane.as_ref().as_bytes())?
            .strip_prefix(b" ")
    })?;
    let process: u32 = std::str::from_utf8(process).ok()?.parse().ok()?;
    Pid::from_raw(i32::try_from(process).ok()?)
}

/// A program running in a pane that one scope created and will remove.
///
/// [`Session::with_program`] and [`Session::try_with_program`] lend one to
/// their operation. tmux keeps the pane after the program ends, so its exit
/// and what it left on its terminal can be read at any point before the scope
/// returns.
///
/// The scope reads, signals and removes its program and no other. When
/// something else respawns the pane, [`Self::wait`] and [`Self::output`] return
/// [`Error::ObjectGone`] with [`ObjectKind::Program`], [`Self::terminate`]
/// sends nothing, and the scope leaves the pane as it is. Once a handle has
/// observed that replacement, later calls on any clone of it and the scope's
/// cleanup keep returning that answer, even after a same-command replacement
/// ends on tmux 3.8 or later. The program is known by its process ID. tmux 3.8
/// and later report none once the pane's terminal is closed, and the command
/// the pane was started with is compared instead. On those releases a respawn
/// with the same command, or with none, is therefore taken for the program
/// once its terminal is closed. So is a pane that `respawn-pane -E` emptied,
/// on tmux 3.8 itself and not on later releases, and [`Self::output`] is then
/// what the pane shows.
///
/// The program's input, output and error are the pane's terminal. It runs as
/// the tmux server's user, with the server's access to files and processes.
/// It starts in the command client's working directory, with the session's
/// default window size, and inherits the merged server and session
/// environment (with `PATH` taken from the unattached command client). There
/// is no per-program override for directory, environment or terminal size.
/// tmux's message log (`show-messages`) can retain command arguments after the
/// pane is gone.
///
/// While the program runs, its pane has a pipe open to a process that
/// discards what it reads, and [`Pane::is_piped`] reports it. The pipe makes
/// tmux before 3.7 look for unread output when the program ends, which
/// [`Program::output`] describes. [`Pane::pipe`] replaces the pipe with
/// another, which serves as well, and [`Pane::stop_pipe`] removes it.
///
/// The pane's scrollback starts with one blank row that the scope put there
/// before it started the program. [`Self::output`] looks for it to tell
/// whether tmux has dropped any row, and leaves it out. Other captures of the
/// scrollback show it. Only Linux is exercised by CI; the non-Linux `kill(2)`
/// signalling fallback is compiled and linted only.
///
/// # Examples
///
/// ```no_run
/// use libtmux::tokio::{PaneExit, PaneProgram, ProgramOutputLimits, ProgramStop, Session};
/// use std::time::Duration;
///
/// # async fn example(session: &Session) -> Result<(), Box<dyn std::error::Error>> {
/// let server = PaneProgram::new("python3")?.args(["-m", "http.server", "8000"]);
/// session.with_program(server, async |program| {
///     // Use the server, then ask it to stop and read what it logged.
///     if program.terminate().await? == ProgramStop::Requested {
///         let exit = program.wait(Duration::from_secs(5)).await?;
///         assert!(matches!(exit, PaneExit::Signalled(_) | PaneExit::Exited(_)));
///     }
///     let log = program.output(ProgramOutputLimits::default().max_lines(20)).await?;
///     for line in log.lines() {
///         println!("{}", line.display_lossy());
///     }
///     Ok(())
/// }).await?;
/// # Ok(())
/// # }
/// ```
///
/// versionadded: 0.4.9
#[derive(Clone, Debug)]
pub struct Program {
    pane: Pane,
    /// The height of the pane as the program started.
    height: u32,
    process: Option<ProgramProcess>,
    /// What tells this start's pane from any other.
    start: CreationNonce,
    /// Set once any call observes that the pane was replaced, so clones and cleanup agree.
    replaced: Arc<AtomicBool>,
    generation: ServerGeneration,
    server: crate::tokio::Server,
}

impl Program {
    /// Put the program in the pane of a window this scope created, which has the start's token.
    ///
    /// Retention and the pipe are set while the placeholder runs. Once the
    /// program has started it may end before the next command reaches tmux.
    /// The pane had `height` rows before that.
    async fn start(
        server: crate::tokio::Server,
        key: &PaneKey,
        start: CreationNonce,
        height: u32,
        program: PaneProgram,
    ) -> Result<Self, Error> {
        let mut pane = server
            .pane_by_key(key)
            .await?
            .ok_or_else(|| Error::from_object_gone(ObjectKind::Pane, key.id().to_string()))?;
        let scope = ProgramPane::new(pane.id(), start);
        // Guard each setup command on the placeholder token so a replacement
        // spawned before setup receives neither options nor a drain pipe.
        Self::run_guarded(
            &server,
            scope,
            "set-option",
            Command::new("set-option")
                .arg("-qp")
                .arg("-t")
                .arg(pane.id().as_ref())
                .arg("remain-on-exit")
                .arg("on"),
        )
        .await?;
        // tmux writes a note into a pane it keeps, which the program did not print.
        Self::run_guarded(
            &server,
            scope,
            "set-option",
            Command::new("set-option")
                .arg("-qp")
                .arg("-t")
                .arg(pane.id().as_ref())
                .arg("remain-on-exit-format")
                .arg(""),
        )
        .await?;
        Self::run_guarded(&server, scope, "pipe-pane", scope.drain()).await?;
        let (process, started, replaced) =
            Self::replace_placeholder(&server, &mut pane, start, program).await?;
        Ok(Self {
            pane,
            height: height.max(started),
            process,
            start,
            replaced: Arc::new(AtomicBool::new(replaced)),
            generation: key.generation(),
            server,
        })
    }

    /// Run a setup step only while the pane still holds this start's placeholder.
    async fn run_guarded(
        server: &crate::tokio::Server,
        scope: ProgramPane<'_>,
        name: &'static str,
        step: Command,
    ) -> Result<(), Error> {
        let sequence = CommandChain::new(scope.guard()).then(step);
        let mut looks = crate::tokio::Server::LOOKS;
        let result = loop {
            looks -= 1;
            let result = server.chain(sequence.clone()).await?;
            if result.success() || !ProgramPane::is_kept(result.stderr()) || looks == 0 {
                break result;
            }
            // tmux cut off the condition if the placeholder is still there.
            server.observe_program(scope).await?;
        };
        if result.success() {
            return Ok(());
        }
        Err(mutation_failure(
            name,
            &result,
            Some(OsStr::new(scope.id().as_ref())),
        ))
    }

    /// Make sure that the pane has the placeholder of this start, and wait for its mark.
    ///
    /// Gives the height of the pane.
    async fn placeholder(
        server: &crate::tokio::Server,
        pane: ProgramPane<'_>,
    ) -> Result<u32, Error> {
        let limit = Instant::now() + MARK_WAIT;
        loop {
            let (_, waiting) = server.observe_program(pane).await?;
            if !waiting.unmarked || Instant::now() >= limit {
                return Ok(waiting.height);
            }
            sleep(MARK_PAUSE).await;
        }
    }

    /// Put the program in the pane, and hold the process tmux started for it.
    ///
    /// Returns the held process, the height the pane then has, and whether
    /// another client had already replaced the pane.
    async fn replace_placeholder(
        server: &crate::tokio::Server,
        pane: &mut Pane,
        start: CreationNonce,
        program: PaneProgram,
    ) -> Result<(Option<ProgramProcess>, u32, bool), Error> {
        let target = pane.id().to_string();
        // One queue: tmux runs all of it before it looks at the program again, so what is recorded
        // and reported is the program's even when it ends or closes its terminal at once.
        let respawn = Command::new("respawn-pane")
            .arg("-k")
            .arg("-t")
            .arg(&target)
            .pane_program(program);
        let scope = ProgramPane::new(pane.id(), start);
        // Another client can have put something in the pane since the last look at it.
        let sequence = CommandChain::new(scope.guard())
            .then(respawn)
            .then(scope.record())
            .then(scope.record_spare())
            .then(list_process(pane.id()));
        let mut looks = crate::tokio::Server::LOOKS;
        let result = loop {
            looks -= 1;
            let result = server.chain(sequence.clone()).await?;
            if result.success() || !ProgramPane::is_kept(result.stderr()) || looks == 0 {
                break result;
            }
            // tmux cut off the condition if the placeholder is still there.
            server.observe_program(scope).await?;
        };
        if !result.success() {
            let refused = mutation_failure("respawn-pane", &result, Some(OsStr::new(&target)));
            if !result.stderr().starts_with(NO_PROCESS) {
                return Err(refused);
            }
            // The pane is empty, and is recorded as the program's for the cleanup to remove.
            let recorded = server.cmd(scope.record_empty()).await.map(drop);
            return Error::after_cleanup(Err(refused), recorded);
        }
        let held = Self::hold_process(server, scope, result.stdout())
            .await
            .map_err(|error| error.after_effect("respawn-pane"))?;
        let mut looks = crate::tokio::Server::LOOKS;
        loop {
            looks -= 1;
            match pane.refresh().await {
                // The program runs by now, and must not end for a row that tmux cut off.
                Err(error) if looks > 0 && crate::tokio::Server::is_cut_off(&error) => {}
                refreshed => {
                    return refreshed
                        .map(|_| held)
                        .map_err(|error| error.after_effect("respawn-pane"));
                }
            }
        }
    }

    /// Hold the process tmux `started`, and make sure the pane's record of it is whole.
    ///
    /// Every later step depends on that record, and tmux can cut off the record, its report of
    /// the process, or both.
    async fn hold_process(
        server: &crate::tokio::Server,
        pane: ProgramPane<'_>,
        started: &[u8],
    ) -> Result<(Option<ProgramProcess>, u32, bool), Error> {
        let mut process = listed_process(started, pane.id()).map(ProgramProcess::hold);
        let mut looks = crate::tokio::Server::LOOKS;
        loop {
            looks -= 1;
            // Looked at after the process was held, so that what is held is the program and not a
            // process that was given its ID.
            match server.program_hold(pane).await? {
                // A program that has ended has no process to ask for.
                ProgramHold::Program(ProgramSight {
                    stage: ProgramStage::Running,
                    ..
                }) if process.is_none() && looks > 0 => {}
                ProgramHold::Program(program) => {
                    let process = process.and_then(|held| held.checked(program.stage));
                    return Ok((process, program.height, false));
                }
                // Remember the replacement so later calls and cleanup leave the pane alone.
                ProgramHold::Other => return Ok((None, 0, true)),
                ProgramHold::Unrecorded => return Err(libtmux_core::Error::FramedRead.into()),
            }
            let reported = server.cmd(list_process(pane.id())).await?;
            process = listed_process(reported.stdout(), pane.id()).map(ProgramProcess::hold);
        }
    }

    fn gone_program(&self) -> Error {
        Error::from_object_gone(ObjectKind::Program, self.pane.id().to_string())
    }

    fn is_replaced(&self) -> bool {
        self.replaced.load(Ordering::Acquire)
    }

    fn track_replacement<T>(&self, result: Result<T, Error>) -> Result<T, Error> {
        if matches!(
            &result,
            Err(Error::ObjectGone {
                kind: ObjectKind::Program,
                ..
            })
        ) {
            self.replaced.store(true, Ordering::Release);
        }
        result
    }

    /// Remove the pane, whatever state the program is in.
    async fn remove(self) -> Result<(), Error> {
        if self.is_replaced() {
            return Ok(());
        }
        let pane = ProgramPane::new(self.pane.id(), self.start);
        self.server.remove_program(pane, self.generation).await
    }

    /// The pane the program runs in.
    ///
    /// The handle's snapshot was taken as the program started, and
    /// [`Pane::refreshed`] reads the pane again. The handle reaches everything
    /// a pane offers, such as sending keys to the program or resizing it.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use libtmux::tokio::{PaneProgram, PaneWait, Session};
    /// use std::time::Duration;
    ///
    /// # async fn example(session: &Session) -> Result<(), Box<dyn std::error::Error>> {
    /// let reader = PaneProgram::new("cat")?;
    /// session.with_program(reader, async |program| {
    ///     // `cat` writes back each line it reads.
    ///     let pane = program.pane();
    ///     pane.send_line("ping").await?;
    ///     let echoed = pane.wait_for_text("ping", Duration::from_secs(5)).await?;
    ///     assert_eq!(echoed, PaneWait::Arrived);
    ///     Ok(())
    /// }).await?;
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub const fn pane(&self) -> &Pane {
        &self.pane
    }

    /// Wait for the program to end and report how.
    ///
    /// [`PaneExit::Exited`] holds the exit status. [`PaneExit::Signalled`]
    /// holds the signal as tmux spells it: the number on Linux, such as `15`,
    /// and the name where the platform names signals, such as `TERM`.
    /// [`PaneExit::TimedOut`] means the program had not ended within `within`,
    /// and the program is left running. [`PaneExit::Gone`] means something
    /// else removed the pane.
    ///
    /// tmux records the exit when the program's own process ends, and does
    /// not wait for processes that one started. This reads the pane every
    /// 120 ms, as [`Pane::wait_for_exit`] does. Unlike that, it returns an
    /// exit tmux has recorded for a pane that stays open, because its output
    /// is not all read, after three more reads.
    ///
    /// While the pane has a pipe, such as a log from `pipe-pane`, the wait
    /// goes on until the pipe has taken all of the output. At `within` it
    /// returns the recorded exit. The scope removes the pane when it ends,
    /// and the pipe loses what it has not taken by then.
    ///
    /// # Errors
    ///
    /// Returns [`Error::ObjectGone`] with [`ObjectKind::Program`] when
    /// something else respawned the pane, whether or not the process it
    /// started has ended. Returns another error if the daemon disappears or
    /// changes, or a read fails.
    ///
    /// # Cancel safety
    ///
    /// Dropping the wait stops reading and leaves the program running.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use libtmux::tokio::{PaneExit, PaneProgram, Session};
    /// use std::time::Duration;
    ///
    /// # async fn example(session: &Session) -> Result<(), Box<dyn std::error::Error>> {
    /// let build = PaneProgram::new("make")?.arg("test");
    /// let exit = session.with_program(build, async |program| {
    ///     program.wait(Duration::from_secs(600)).await
    /// }).await?;
    /// match exit {
    ///     PaneExit::Exited(0) => println!("passed"),
    ///     PaneExit::Exited(status) => println!("failed with status {status}"),
    ///     PaneExit::Signalled(signal) => println!("ended by signal {}", signal.display_lossy()),
    ///     _ => println!("still running after ten minutes"),
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub async fn wait(&self, within: Duration) -> Result<PaneExit, Error> {
        if self.is_replaced() {
            return Err(self.gone_program());
        }
        let waited = self.pane.wait_for_program_exit(self.start, within).await;
        self.track_replacement(waited)
    }

    /// Read the newest lines the program has left on its terminal.
    ///
    /// This is the pane's scrollback and screen, read with `capture-pane -p`:
    /// standard output and standard error together, wrapped at the pane's
    /// width with no unwrap option, and no older than the pane's
    /// `history-limit` allows. tmux keeps tabs, trims trailing spaces on each
    /// row, and strips terminal escape sequences. Each row is returned as
    /// [`TmuxText`](libtmux_core::TmuxText), preserving raw bytes;
    /// `display_lossy()` replaces invalid UTF-8. A program that ends on the
    /// alternate screen leaves what it last drew there, and not what the main
    /// screen showed. The read works while the program runs and after it has
    /// ended.
    ///
    /// `limits` bounds what is kept, and [`ProgramOutput::is_truncated`] says
    /// whether output was left out, or may have been. It is also true when the
    /// pane cannot be shown to have every line the program printed, and its
    /// documentation names the two losses it does not notice.
    ///
    /// The end of the output can be missing when the program exits right
    /// after writing it. That was seen on tmux 3.6b, 3.7, 3.7c and 3.8. The
    /// exit status and the signal do not depend on the output: they are what
    /// tmux recorded for the pane.
    ///
    /// # Errors
    ///
    /// Returns an error when the pane is gone or tmux refuses the capture, and
    /// [`Error::ObjectGone`] with [`ObjectKind::Program`] when something else
    /// respawned the pane.
    /// [`Error::CaptureRangeChanged`] means the program moved its scrollback or
    /// changed between its main and its alternate screen during each of three
    /// reads, which are 120 ms apart.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use libtmux::tokio::{PaneProgram, ProgramOutputLimits, Session};
    /// use std::time::Duration;
    ///
    /// # async fn example(session: &Session) -> Result<(), Box<dyn std::error::Error>> {
    /// let listing = PaneProgram::new("ls")?.arg("-la");
    /// let (exit, output) = session.with_program(listing, async |program| {
    ///     let exit = program.wait(Duration::from_secs(10)).await?;
    ///     let output = program.output(ProgramOutputLimits::default().max_lines(100)).await?;
    ///     Ok((exit, output))
    /// }).await?;
    /// println!("{exit:?}");
    /// if output.is_truncated() {
    ///     println!("showing the last {} lines", output.lines().len());
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub async fn output(&self, limits: ProgramOutputLimits) -> Result<ProgramOutput, Error> {
        if self.is_replaced() {
            return Err(self.gone_program());
        }
        let mut attempts = OUTPUT_ATTEMPTS;
        let mut looks = crate::tokio::Server::LOOKS;
        loop {
            looks -= 1;
            let read = self
                .pane
                .capture_program(self.start, limits.capture(), limits, self.height);
            match read.await {
                Err(Error::CaptureRangeChanged) if attempts > 1 => {
                    attempts -= 1;
                    sleep(OUTPUT_PAUSE).await;
                }
                Err(error) if looks > 0 && crate::tokio::Server::is_cut_off(&error) => {}
                read => return self.track_replacement(read),
            }
        }
    }

    /// Read the output for a report, which is returned when the read fails too.
    ///
    /// Only a pane that holds another program is refused.
    async fn output_for_report(&self) -> Result<ProgramOutput, Error> {
        if self.is_replaced() {
            return Err(self.gone_program());
        }
        let limits = ProgramOutputLimits::default();
        let read = match self.output(limits).await {
            // A program still printing moves its scrollback, and its screen can be read anyway.
            Err(Error::CaptureRangeChanged) => self
                .track_replacement(
                    self.pane
                        .capture_program(self.start, CaptureOptions::visible(), limits, self.height)
                        .await,
                )
                .map(ProgramOutput::incomplete),
            read => read,
        };
        match read {
            Err(
                error @ Error::ObjectGone {
                    kind: ObjectKind::Program,
                    ..
                },
            ) => Err(error),
            read => Ok(read.unwrap_or_else(|_| ProgramOutput::default().incomplete())),
        }
    }

    /// Ask the program to stop by sending it `SIGTERM`.
    ///
    /// The signal goes to the process tmux started for the program, and not
    /// to anything that process started. Follow it with [`Self::wait`]: a
    /// program that ends on the signal is reported as
    /// [`PaneExit::Signalled`], and one that handles it and exits is reported
    /// as [`PaneExit::Exited`]. A program that ignores the signal keeps
    /// running, and can outlive the scope if it ignores the hangup of its
    /// terminal too.
    ///
    /// The process is the one tmux reported as it started the program. The
    /// pane is read again before anything is sent. A pane that something else
    /// respawned is [`ProgramStop::Unidentified`], and nothing gets a signal:
    /// not the process it started, and not the program. A program for which
    /// tmux has recorded an exit is [`ProgramStop::AlreadyEnded`].
    ///
    /// On Linux the process is held through a pidfd opened as the program
    /// starts, so the signal cannot reach a process that was given the same
    /// ID later. It does reach a program that has closed its terminal and
    /// keeps running, for which tmux 3.8 reports no process ID.
    ///
    /// On other platforms, and where the kernel gives no pidfd, the signal
    /// goes to the ID: a program that ends between the read and the signal,
    /// and whose ID is given to another process in that time, leaves that
    /// process with the signal. When tmux reports no ID there, nothing is
    /// sent and this is [`ProgramStop::Unidentified`].
    ///
    /// This client and the tmux server must share a host and a process
    /// namespace, which is not checked. Only Linux is exercised by CI; the
    /// non-Linux `kill(2)` fallback is compiled and linted only.
    ///
    /// # Errors
    ///
    /// Returns an error when the pane cannot be read, including
    /// [`Error::ObjectGone`] for a pane something else removed. A signal the
    /// operating system refuses is [`ProgramStop::Refused`], not an error.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use libtmux::tokio::{PaneExit, PaneProgram, ProgramStop, Session};
    /// use std::time::Duration;
    ///
    /// # async fn example(session: &Session) -> Result<(), Box<dyn std::error::Error>> {
    /// let watcher = PaneProgram::new("tail")?.args(["-f", "build log"]);
    /// session.with_program(watcher, async |program| {
    ///     assert_eq!(program.terminate().await?, ProgramStop::Requested);
    ///     let exit = program.wait(Duration::from_secs(5)).await?;
    ///     assert!(matches!(exit, PaneExit::Signalled(_)));
    ///     Ok(())
    /// }).await?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn terminate(&self) -> Result<ProgramStop, Error> {
        if self.is_replaced() {
            return Ok(ProgramStop::Unidentified);
        }
        let pane = ProgramPane::new(self.pane.id(), self.start);
        let (_, program) = match self.server.observe_program(pane).await {
            Err(Error::ObjectGone {
                kind: ObjectKind::Program,
                ..
            }) => {
                self.replaced.store(true, Ordering::Release);
                return Ok(ProgramStop::Unidentified);
            }
            look => look?,
        };
        if program.stage != ProgramStage::Running {
            return Ok(ProgramStop::AlreadyEnded);
        }
        Ok(match &self.process {
            Some(process) => process.stop(program.named),
            None => ProgramStop::Unidentified,
        })
    }
}

impl Session {
    /// Run a program to its end and return its exit and its output.
    ///
    /// The program starts in a new window of this session, which is not made
    /// the current window. Its pane is removed before this returns, as
    /// [`Self::with_program`] describes. The report holds how the program
    /// ended and the newest lines it left on its terminal, within the default
    /// [`ProgramOutputLimits`]. The end of the output can be missing when the
    /// program exits right after writing it, as [`Program::output`] describes.
    ///
    /// A program still running after `within` is reported as
    /// [`PaneExit::TimedOut`] with the output it had produced, and removing
    /// the pane then closes its terminal. Use [`Self::with_program`] to stop a
    /// program first, to choose other limits, or to send it input.
    ///
    /// The report is returned even when the output cannot be read. A program
    /// that is still printing moves its scrollback, and the report then holds
    /// what its screen showed. When that cannot be read either, it holds no
    /// lines. [`ProgramOutput::is_truncated`] is true in both cases.
    ///
    /// This needs tmux 3.6 or newer, as [`Self::with_program`] describes.
    /// Cleanup still attempts to remove the program's pane if a panic unwinds
    /// out of the call. Only Linux is exercised by CI; the non-Linux
    /// `kill(2)` fallback is compiled and linted only.
    ///
    /// # Errors
    ///
    /// Returns [`Error::UnsupportedCapability`] on a tmux older than 3.6, or
    /// [`Error::UnsupportedTmuxVersion`] on one older than this crate
    /// supports; nothing is created on either. Returns
    /// [`Error::ObjectGone`] with [`ObjectKind::Program`] when something else
    /// respawned the pane before the report was complete. Returns another
    /// [`Error`] when the window cannot be created, the program cannot be
    /// started or observed, or its pane cannot be removed.
    ///
    /// # Cancel safety
    ///
    /// While the runtime is alive, a supervisor attempts to remove the
    /// program's pane even when the caller drops the future or panics, and
    /// [`Server::shutdown`](crate::tokio::Server::shutdown) waits for it. When
    /// the runtime ends first, the pane and the program stay. The `tracing`
    /// feature records cleanup failures when the caller is gone.
    ///
    /// # Examples
    ///
    /// ```
    /// # let result: Result<(), Box<dyn std::error::Error>> = (|| {
    /// # let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    /// # runtime.block_on(async {
    /// # let name = format!("doc-session-run-program-{}", std::process::id());
    /// # let server = &libtmux::tokio::Server::builder().socket_name(name.as_str()).build()?;
    /// # server.try_with_session(libtmux::tokio::NewSession::new(name).size(120, 40), async |session| {
    /// # let needed = libtmux::tokio::since::PROGRAM_OWNED;
    /// # if !server.daemon_version().await?.has_behavior(&needed) {
    /// #     return Ok(());
    /// # }
    /// use libtmux::tokio::{PaneExit, PaneProgram};
    /// use std::time::Duration;
    ///
    /// // Each argument reaches `sh` as written: no other shell reads the quotes.
    /// let check = PaneProgram::new("sh")?.args(["-c", "test 'two words' = \"$1\"", "sh", "two words"]);
    /// let report = session.run_program(check, Duration::from_secs(30)).await?;
    ///
    /// match report.exit() {
    ///     PaneExit::Exited(0) => {
    ///         for line in report.output().lines() {
    ///             println!("{}", line.display_lossy());
    ///         }
    ///     }
    ///     other => return Err(format!("the check did not pass: {other:?}").into()),
    /// }
    /// assert_eq!(session.windows().await?.len(), 1);
    /// #     let done: Result<(), Box<dyn std::error::Error>> = Ok(());
    /// #     done
    /// # }).await?;
    /// # server.shutdown().await?;
    /// # Ok(())
    /// # })
    /// # })();
    /// # assert!(result.is_ok(), "{result:?}");
    /// ```
    ///
    /// versionadded: 0.4.9
    pub async fn run_program(
        &self,
        program: PaneProgram,
        within: Duration,
    ) -> Result<ProgramReport, Error> {
        self.with_program(program, async move |program| {
            let exit = program.wait(within).await?;
            let output = if exit == PaneExit::Gone {
                ProgramOutput::default()
            } else {
                program.output_for_report().await?
            };
            Ok(ProgramReport::new(exit, output))
        })
        .await
    }

    /// Start a program, run an operation with it, then remove its pane.
    ///
    /// The program starts in a new window of this session, which is not made
    /// the current window. The executable and each argument reach the program
    /// as written, with no shell reading them. The operation borrows the
    /// [`Program`] to wait for it, read its output or ask it to stop.
    ///
    /// tmux starts the program inside the pane. An executable that cannot be
    /// started is therefore an exit with a status other than zero, and not an
    /// error from this call.
    ///
    /// When the operation returns, the program's pane is removed, wherever it
    /// was moved. Removing it closes the program's terminal, which ends a
    /// program that has not already ended. A program that ignores the hangup,
    /// or has left the terminal's session, can outlive it.
    ///
    /// No other pane is removed. tmux ends a window with its last pane and a
    /// session with its last window, so the window goes unless another client
    /// put a pane in it, and the session goes when nothing else is left in it.
    /// A pane that something else respawned stays, with the `remain-on-exit`
    /// options and the pipe that were set for the program.
    ///
    /// This needs tmux 3.6 or newer, which is
    /// [`since::PROGRAM_OWNED`](crate::tokio::since::PROGRAM_OWNED).
    /// An older daemon is refused, and nothing is created on it. Cleanup
    /// still attempts to remove the program's pane if the operation panics.
    ///
    /// # Errors
    ///
    /// Returns [`Error::UnsupportedCapability`] on a tmux older than 3.6, or
    /// [`Error::UnsupportedTmuxVersion`] on one older than this crate
    /// supports; nothing is created on either. Returns another [`Error`] when
    /// the window cannot be created, the program cannot be started, the
    /// operation fails, or the pane cannot be removed. Cleanup errors carry
    /// [`Error::AfterEffect`] because creation succeeded. Use
    /// [`Self::try_with_program`] when returning a custom error type `E` or
    /// recovering `T` after a cleanup failure.
    ///
    /// # Cancel safety
    ///
    /// While the runtime is alive, a supervisor attempts to remove the
    /// program's pane even when the caller drops the future or panics, and
    /// [`Server::shutdown`](crate::tokio::Server::shutdown) waits for it. When
    /// the runtime ends first, the pane and the program stay. The `tracing`
    /// feature records cleanup failures when the caller is gone.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use libtmux::tokio::{PaneProgram, PaneWait, Session};
    /// use std::time::Duration;
    ///
    /// # async fn example(session: &Session) -> Result<(), Box<dyn std::error::Error>> {
    /// let server = PaneProgram::new("python3")?.args(["-m", "http.server", "8000"]);
    /// session.with_program(server, async |program| {
    ///     let pane = program.pane();
    ///     let ready = pane.wait_for_text("Serving HTTP", Duration::from_secs(10)).await?;
    ///     assert_eq!(ready, PaneWait::Arrived);
    ///     // Use the server here. Its pane is removed when this returns.
    ///     Ok(())
    /// }).await?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// versionadded: 0.4.9
    pub async fn with_program<T>(
        &self,
        program: PaneProgram,
        operation: impl AsyncFnOnce(&Program) -> Result<T, Error>,
    ) -> Result<T, Error> {
        self.try_with_program(program, operation)
            .await
            .map_err(crate::tokio::ScopeError::into_error)
    }

    /// Start a program, run a custom-error operation, then remove its pane.
    ///
    /// [`crate::tokio::ScopeError`] retains creation, operation and cleanup
    /// failures separately. If operation and cleanup both fail, both original
    /// errors are returned. Cleanup errors carry [`Error::AfterEffect`]
    /// because creation succeeded. Cleanup still attempts to remove the
    /// program's pane if the operation panics. See [`Self::with_program`] for
    /// what is created and removed.
    ///
    /// # Errors
    ///
    /// Returns [`crate::tokio::ScopeError`] when creation, the operation, or
    /// cleanup fails. The operation's error needs no conversion into
    /// [`Error`]. Below tmux 3.6 nothing is created, and
    /// `ScopeError::Creation` holds [`Error::UnsupportedCapability`], or
    /// [`Error::UnsupportedTmuxVersion`] when the daemon is older than this
    /// crate supports.
    ///
    /// When the program cannot be started in a window that was created, the
    /// pane is removed by the same rule. If that also fails,
    /// `ScopeError::Creation` holds
    /// [`Error::OperationAndCleanup`] with both original errors. An
    /// interrupted creation without a receipt may have an unknown effect and
    /// leave an unidentified window; no cleanup by ID is attempted.
    ///
    /// # Cancel safety
    ///
    /// While the runtime is alive, a supervisor attempts to remove the
    /// program's pane even when the caller drops the future or panics, and
    /// [`Server::shutdown`](crate::tokio::Server::shutdown) waits for it. When
    /// the runtime ends first, the pane and the program stay. The `tracing`
    /// feature records cleanup failures when the caller is gone.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use libtmux::tokio::{PaneExit, PaneProgram, ScopeError, Session};
    /// use std::time::Duration;
    ///
    /// # async fn example(session: &Session) -> Result<(), Box<dyn std::error::Error>> {
    /// let check = PaneProgram::new("cargo")?.arg("check");
    /// let checked = session.try_with_program(check, async |program| {
    ///     match program.wait(Duration::from_secs(300)).await {
    ///         Ok(PaneExit::Exited(0)) => Ok(()),
    ///         Ok(_) => Err("cargo check did not pass"),
    ///         Err(_) => Err("tmux could not be read"),
    ///     }
    /// }).await;
    /// if let Err(ScopeError::Operation(reason)) = checked {
    ///     println!("{reason}");
    /// }
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// versionadded: 0.4.9
    pub async fn try_with_program<T, E>(
        &self,
        program: PaneProgram,
        operation: impl AsyncFnOnce(&Program) -> Result<T, E>,
    ) -> Result<T, crate::tokio::ScopeError<T, E>> {
        let session = self.clone();
        scoped::run_in(
            &self.core,
            "with-program",
            async move { session.start_program(program).await },
            Program::remove,
            operation,
        )
        .await
    }

    /// Create the window and start the program in it, or leave nothing behind.
    async fn start_program(&self, program: PaneProgram) -> Result<Program, Error> {
        let server = crate::tokio::Server::from_core(Arc::clone(&self.core));
        // Refused before the window is asked for, so an older daemon keeps nothing. The daemon is
        // asked each time, because an older one can have taken over the socket of this session's.
        server
            .daemon_version()
            .await?
            .require(PROGRAM_OWNED.id(), PROGRAM_OWNED.since())?;
        let start = operation::nonce()?;
        let [shell, arguments @ ..] = ProgramPane::placeholder(start);
        let placeholder = PaneProgram::new(shell)
            .map_err(|_| Error::from(libtmux_core::Error::InvalidSessionOperand))?
            .args(arguments);
        let generation = self.key().generation();
        let created = server
            .new_window(self.key(), NewWindow::unnamed().program(placeholder))
            .await;
        // A user's hook can print what tmux prints for a new window, and name another pane.
        // Nothing is done to a pane, and no error names one, before it was seen with the token.
        let (window, height) = match created {
            Ok(window) => {
                let pane = window.pane().id();
                match Program::placeholder(&server, ProgramPane::new(&pane, start)).await {
                    Ok(height) => (window, height),
                    Err(error) => {
                        let cleanup = server.remove_placeholder(start, generation).await;
                        let error = match error {
                            Error::ObjectGone {
                                kind: ObjectKind::Program,
                                ..
                            } => libtmux_core::Error::UnconfirmedCreation {
                                status: Some(0),
                                late: false,
                            }
                            .into(),
                            error => error,
                        };
                        return Error::after_cleanup(Err(error), cleanup.map(drop));
                    }
                }
            }
            Err(error) if error.operation_effect() == Some(Effect::NotSubmitted) => {
                return Err(error);
            }
            Err(error) => {
                let (own, cleanup) = match server.remove_placeholder(start, generation).await {
                    Ok(removed) => (removed, Ok(())),
                    Err(cleanup) => (Vec::new(), Err(cleanup)),
                };
                let named = error.created_window().map(|window| window.pane().id());
                let error = match named {
                    Some(named) if !own.contains(&named) => without_receipt(&error),
                    _ => error,
                };
                return Error::after_cleanup(Err(error), cleanup);
            }
        };
        let key = window.pane();
        let started = Program::start(server.clone(), key, start, height, program).await;
        let Err(primary) = started else {
            return started;
        };
        let pane = key.id();
        let pane = ProgramPane::new(&pane, start);
        let cleanup = server.remove_program(pane, generation).await;
        Error::after_cleanup(Err(primary), cleanup)
    }
}

/// The same failure of a creation, without the window it names.
fn without_receipt(error: &Error) -> Error {
    use libtmux_core::Error::{CreationFollowup, LateCreation, UnconfirmedCreation};

    match error.operation_error() {
        Some(CreationFollowup { status, late, .. }) => UnconfirmedCreation {
            status: *status,
            late: *late,
        },
        _ => LateCreation { receipt: None },
    }
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_process_that_cannot_be_the_program_gets_no_signal() {
        let mut child = std::process::Command::new("sleep")
            .arg("60")
            .spawn()
            .unwrap();
        let id = Pid::from_child(&child);

        // tmux names an ID that this client finds no process for.
        let unseen = ProgramProcess {
            id,
            held: Err(Errno::SRCH),
        };
        assert_eq!(unseen.stop(true), ProgramStop::Unidentified);
        // There is no pidfd, and tmux does not name the ID.
        let unnamed = ProgramProcess {
            id,
            held: Err(Errno::NOSYS),
        };
        assert_eq!(unnamed.stop(false), ProgramStop::Unidentified);
        // tmux had recorded the exit by the time the process was held.
        for ended in [ProgramStage::Ended { piped: true }, ProgramStage::Closed] {
            assert!(ProgramProcess::hold(id).checked(ended).is_none());
        }
        assert!(
            child.try_wait().unwrap().is_none(),
            "the process got a signal"
        );

        let held = ProgramProcess::hold(id).checked(ProgramStage::Running);
        assert_eq!(held.unwrap().stop(true), ProgramStop::Requested);
        let status = child.wait().unwrap();
        assert!(!status.success(), "{status:?}");
    }
}
