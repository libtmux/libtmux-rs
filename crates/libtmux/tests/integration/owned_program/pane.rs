//! A scope reads, signals and removes its program's pane, and nothing another client made of it.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command as Process;
use std::time::{Duration, Instant};

use libtmux::{
    ObjectKind, PaneExit, PaneProgram, ProgramOutputLimits, ProgramStop, ReleaseSuffix,
    ReleaseVersion, since,
};

use super::{TestResult, install_executable, is_sigterm};

pub(super) type Failure = Box<dyn std::error::Error>;

/// Runs `ACTION` when the request that starts the program is about to be sent.
///
/// `$pane` is the pane that waits for the program.
pub(super) const AT_THE_RESPAWN: &str = r#"case " $* " in *" respawn-pane "*)
    pane=$(tmux list-panes -a -F '#{pane_id} #{pane_start_command}' | sed -n 's/ .*exec sleep 2147483647.*//p')
    ACTION
;; esac"#;

fn real_tmux() -> OsString {
    std::env::var_os("LIBTMUX_TEST_TMUX")
        .filter(|configured| !configured.is_empty())
        .unwrap_or_else(|| "tmux".into())
}

/// Another client of the test's server.
pub(super) struct Other<'a>(pub(super) &'a Path);

impl Other<'_> {
    pub(super) fn run(&self, arguments: &[&str]) -> Result<String, Failure> {
        let output = Process::new(real_tmux())
            .arg("-S")
            .arg(self.0)
            .args(arguments)
            .env_remove("TMUX")
            .output()?;
        if !output.status.success() {
            let reason = String::from_utf8_lossy(&output.stderr);
            return Err(format!("{arguments:?}: {reason}").into());
        }
        Ok(String::from_utf8(output.stdout)?.trim_end().to_owned())
    }

    /// Start something that does not end, with a command that makes a pane for it.
    pub(super) fn make(&self, arguments: &[&str]) -> Result<String, Failure> {
        let print = ["-d", "-P", "-F", "#{pane_id}"];
        self.run(&[&arguments[..1], &print, &arguments[1..], &["sleep", "622"]].concat())
    }

    /// The process, the exit and the session of a pane, once for each session that shows it.
    fn pane(&self, id: &str) -> Result<Vec<String>, Failure> {
        let format = "#{pane_id} #{pane_pid} exit=#{pane_dead_status} #{session_name}";
        let rows = self.run(&["list-panes", "-a", "-F", format])?;
        let found = rows.lines().filter(|row| row.split(' ').next() == Some(id));
        Ok(found.map(str::to_owned).collect())
    }
}

/// Whether a process ends within a limit. tmux collects it, so it does not stay as a zombie.
fn ends(process: u32, within: Duration) -> Result<bool, Failure> {
    let process = rustix::process::Pid::from_raw(process.try_into()?).ok_or("no process")?;
    let limit = Instant::now() + within;
    while rustix::process::test_kill_process(process).is_ok() {
        if Instant::now() >= limit {
            return Ok(false);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(true)
}

/// A stand-in for tmux that runs a piece of shell before it passes a request on.
///
/// In that shell `tmux` is another client of the same server.
pub(super) struct Wrapper(PathBuf);

impl Wrapper {
    pub(super) fn install(socket: &Path, label: &str, before: &str) -> Result<Self, Failure> {
        let executable = socket.with_file_name(label);
        let tmux = real_tmux();
        let tmux = tmux.to_str().ok_or("the path of tmux is not text")?;
        let socket = socket.to_str().ok_or("the socket's path is not text")?;
        install_executable(
            &executable,
            &format!(
                "#!/bin/sh\ntmux() {{ command '{tmux}' -S '{socket}' \"$@\"; }}\n{before}\nexec '{tmux}' \"$@\"\n"
            ),
        )?;
        Ok(Self(executable))
    }

    pub(super) fn path(&self) -> &Path {
        &self.0
    }

    /// A file the shell can leave next to its script as `$0.note`.
    pub(super) fn note(&self) -> PathBuf {
        let mut note = self.0.as_os_str().to_owned();
        note.push(".note");
        note.into()
    }
}

impl Drop for Wrapper {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
        let _ = std::fs::remove_file(self.note());
    }
}

macro_rules! refuses_a_respawned_pane {
    ($client:ident $(.$wait:ident $async:ident)?) => {{
        use libtmux::$client::Error;
        use libtmux::$client::test::{TestServer, scaled};

        let fixture = TestServer::new()$(.$wait)??;
        needs_the_program_run!(fixture $(, .$wait)?);
        let other = Other(fixture.socket_path());
        let session = fixture.session("owner")$(.$wait)??;
        let within = scaled(Duration::from_secs(10));

        // One replacement has ended when it is looked at, and the other keeps running.
        for (command, status) in [(&["sh", "-c", "exit 42"][..], Some(42)), (&["sleep", "622"], None)] {
            let sleeper = PaneProgram::new("sleep")?.arg("611");
            let (pane, before, waited, read, stop) = session
                .try_with_program(sleeper, $($async)? |program| {
                    let pane = program.pane().id().to_string();
                    other.run(&[&["respawn-pane", "-k", "-t", &pane], command].concat())?;
                    if let Some(status) = status {
                        let theirs = program.pane().wait_for_exit(within)$(.$wait)??;
                        assert_eq!(theirs, PaneExit::Exited(status), "a pane keeps the exit it has");
                    }
                    let before = other.pane(&pane)?;
                    let waited = program.wait(within)$(.$wait)?;
                    let read = program.output(ProgramOutputLimits::default())$(.$wait)?;
                    let stop = program.terminate()$(.$wait)??;
                    Ok::<_, Failure>((pane, before, waited, read, stop))
                })
                $(.$wait)??;
            let refused = |error: &Error| {
                error.is_object_gone()
                    && matches!(error, Error::ObjectGone { kind: ObjectKind::Program, id, .. } if *id == pane)
            };
            assert!(waited.as_ref().is_err_and(&refused), "{command:?}: {waited:?}");
            assert!(read.as_ref().is_err_and(&refused), "{command:?}: {read:?}");
            assert_eq!(stop, ProgramStop::Unidentified, "{command:?}");
            assert_eq!(before.len(), 1, "{command:?}: {before:?}");
            assert_eq!(other.pane(&pane)?, before, "{command:?}: the pane is not the scope's");
            assert_eq!(session.windows()$(.$wait)??.len(), 2, "{command:?}");
            other.run(&["kill-pane", "-t", &pane])?;
        }

        // The program has the pane respawned while its exit is waited for.
        let respawn = r#""$0" -S "$1" respawn-pane -k -t "$TMUX_PANE" sh -c 'exit 42'; exec sleep 611"#;
        let handover = PaneProgram::new("sh")?
            .args(["-c", respawn])
            .arg(real_tmux())
            .arg(fixture.socket_path());
        let report = session.run_program(handover, within)$(.$wait)?;
        assert!(matches!(report, Err(Error::ObjectGone { kind: ObjectKind::Program, .. })), "{report:?}");
        assert_eq!(session.windows()$(.$wait)??.len(), 2, "the pane is not the scope's");

        fixture.shutdown()$(.$wait)??;
    }};
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_a_respawned_pane_is_not_the_scope_s() -> TestResult {
    refuses_a_respawned_pane!(blocking);
    Ok(())
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_a_respawned_pane_is_not_the_scope_s() -> TestResult {
    refuses_a_respawned_pane!(tokio.await async);
    Ok(())
}

macro_rules! refuses_a_respawn_between_the_look_and_the_read {
    ($client:ident $(.$wait:ident $async:ident)?) => {{
        use libtmux::$client::test::{TestServer, scaled};
        use libtmux::$client::{Error, Server};

        let fixture = TestServer::new()$(.$wait)??;
        needs_the_program_run!(fixture $(, .$wait)?);
        let session = fixture.session("owner")$(.$wait)??;
        let within = scaled(Duration::from_secs(10));
        let late = r#"case " $* " in *" capture-pane "*)
    pane=$(tmux list-panes -a -F '#{pane_id} #{pane_start_command}' | sed -n 's/ sh -c "echo mine.*//p')
    [ -z "$pane" ] || tmux respawn-pane -k -t "$pane" sh -c 'echo theirs; exec sleep 622'
;; esac"#;
        let wrapper = Wrapper::install(
            fixture.socket_path(),
            concat!(stringify!($client), " late respawn"),
            late,
        )?;
        let server = Server::builder()
            .socket_path(fixture.socket_path())
            .tmux_executable(wrapper.path())
            .build()?;
        let owner = server.session_by_id(session.id())$(.$wait)??.ok_or("no session")?;

        for script in ["echo mine; exec sleep 611", "echo mine; exit 7"] {
            let program = PaneProgram::new("sh")?.args(["-c", script]);
            let read = owner
                .with_program(program, $($async)? |program| {
                    program.output(ProgramOutputLimits::default())$(.$wait)?
                })
                $(.$wait)?;
            assert!(matches!(read, Err(Error::ObjectGone { kind: ObjectKind::Program, .. })), "{script}: {read:?}");
        }
        // The program's own exit was read, and a report would pair it with another's output.
        let program = PaneProgram::new("sh")?.args(["-c", "echo mine; exit 7"]);
        let report = owner.run_program(program, within)$(.$wait)?;
        assert!(matches!(report, Err(Error::ObjectGone { kind: ObjectKind::Program, .. })), "{report:?}");

        drop(wrapper);
        fixture.shutdown()$(.$wait)??;
    }};
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_a_pane_respawned_before_the_read_is_refused() -> TestResult {
    refuses_a_respawn_between_the_look_and_the_read!(blocking);
    Ok(())
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_a_pane_respawned_before_the_read_is_refused() -> TestResult {
    refuses_a_respawn_between_the_look_and_the_read!(tokio.await async);
    Ok(())
}

/// Waits for a line, prints more than a pipe and its socket hold, then exits 7.
///
/// It prints to one row, so the scrollback loses none.
const PRINTS_AND_EXITS: &str = r"read -r go; yes unread | head -n 200000 | tr '\n' '\r'; exit 7";

/// Exits 7 and leaves a process that writes to the terminal without a pause.
const LEAVES_A_WRITER: &str = "timeout -s KILL 8 yes bg & sleep 0.3; exit 7";

/// A reader of the pane's pipe that reads nothing, and ends on its own.
const DOES_NOT_READ: &str = "exec sleep 30";

/// How long the wait for a program lasts whose pane has such a pipe. Three looks take less.
const WHILE_PIPED: Duration = Duration::from_secs(3);

macro_rules! refuses_a_respawn_during_the_start {
    ($client:ident $(.$wait:ident)?) => {{
        use libtmux::$client::Error;
        use libtmux::$client::test::{TestServer, scaled};

        let fixture = TestServer::new()$(.$wait)??;
        needs_the_program_run!(fixture $(, .$wait)?);
        let other = Other(fixture.socket_path());
        let session = fixture.session("owner")$(.$wait)??;
        let within = scaled(Duration::from_secs(10));

        // A user's hook holds the start after its first command on the program's
        // pane. By the time it ends, the pane holds a program that has ended.
        let started = "#{==:#{pane_start_command},sleep 611}";
        let replace = "respawn-pane -k 'exit 42' ; run-shell 'sleep 0.5'";
        let hook = format!("if-shell -F '{started}' \"{replace}\"");
        other.run(&["set-hook", "-g", "after-set-option", &hook])?;
        let before = other.run(&["list-panes", "-a", "-F", "#{pane_id}"])?;

        let sleeper = PaneProgram::new("sleep")?.arg("611");
        let report = session.run_program(sleeper, within)$(.$wait)?;
        assert!(
            matches!(report, Err(Error::ObjectGone { kind: ObjectKind::Program, .. })),
            "{report:?}"
        );
        let after = other.run(&["list-panes", "-a", "-F", "#{pane_id} #{pane_dead_status}"])?;
        let kept: Vec<_> = after.lines().filter(|row| row.ends_with(" 42")).collect();
        assert_eq!(kept.len(), 1, "the pane is not the scope's: {before:?}, {after:?}");

        fixture.shutdown()$(.$wait)??;
    }};
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_a_pane_respawned_during_the_start_is_refused() -> TestResult {
    refuses_a_respawn_during_the_start!(blocking);
    Ok(())
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_a_pane_respawned_during_the_start_is_refused() -> TestResult {
    refuses_a_respawn_during_the_start!(tokio.await);
    Ok(())
}

macro_rules! reports_an_exit_while_the_pane_is_open {
    ($client:ident $(.$wait:ident $async:ident)?) => {{
        use libtmux::$client::test::TestServer;

        let fixture = TestServer::new()$(.$wait)??;
        needs_the_program_run!(fixture $(, .$wait)?);
        let other = Other(fixture.socket_path());
        let session = fixture.session("owner")$(.$wait)??;

        let program = PaneProgram::new("sh")?.args(["-c", PRINTS_AND_EXITS]);
        let (exit, took, state, stop, output) = session
            .try_with_program(program, $($async)? |program| {
                let pane = program.pane().id().to_string();
                // tmux keeps a pane open while its pipe has not taken all of the output.
                other.run(&["pipe-pane", "-t", &pane, DOES_NOT_READ])?;
                other.run(&["send-keys", "-t", &pane, "Enter"])?;
                // The wait leaves the pipe its time and then has the exit. On a busy machine it can
                // end before the first look.
                let mut exit = PaneExit::TimedOut;
                let mut took = Duration::ZERO;
                for _ in 0..10 {
                    if exit == PaneExit::TimedOut {
                        let started = Instant::now();
                        exit = program.wait(WHILE_PIPED)$(.$wait)??;
                        took = started.elapsed();
                    }
                }
                let state = "#{pane_dead},#{pane_dead_status}";
                let state = other.run(&["display-message", "-p", "-t", &pane, state])?;
                let output = program.output(ProgramOutputLimits::default())$(.$wait)??;
                let stop = program.terminate()$(.$wait)??;
                Ok::<_, Failure>((exit, took, state, stop, output))
            })
            $(.$wait)??;
        assert_eq!(state, "0,7", "the pane is open and has an exit");
        assert_eq!(exit, PaneExit::Exited(7));
        assert!(took >= WHILE_PIPED, "the wait left the pipe early: {took:?}");
        assert_eq!(stop, ProgramStop::AlreadyEnded);
        assert!(output.is_truncated(), "the pane is open, and the output reads as whole");

        fixture.shutdown()$(.$wait)??;
    }};
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_an_exit_is_reported_while_the_pane_is_open() -> TestResult {
    reports_an_exit_while_the_pane_is_open!(blocking);
    Ok(())
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_an_exit_is_reported_while_the_pane_is_open() -> TestResult {
    reports_an_exit_while_the_pane_is_open!(tokio.await async);
    Ok(())
}

macro_rules! reports_an_exit_past_a_writer {
    ($client:ident $(.$wait:ident $async:ident)?) => {{
        use libtmux::$client::{Error, test::TestServer};

        let fixture = TestServer::new()$(.$wait)??;
        needs_the_program_run!(fixture $(, .$wait)?);
        let session = fixture.session("owner")$(.$wait)??;
        // The scrollback is full as soon as the writer has begun.
        let limit = libtmux::Command::new("set-option").arg("-t").arg(session.id().to_string());
        let limit = limit.arg("history-limit").arg("10");
        assert!(fixture.server().cmd(limit)$(.$wait)??.success());
        // The writer goes on for longer than that.
        let within = Duration::from_secs(5);

        let writer = |before: &str| {
            let script = format!("{before}{LEAVES_A_WRITER}");
            Ok::<_, std::io::Error>(PaneProgram::new("sh")?.args(["-c".to_owned(), script]))
        };
        let started = Instant::now();
        let report = session.run_program(writer("")?, within)$(.$wait)??;
        let took = started.elapsed();
        assert_eq!(report.exit(), &PaneExit::Exited(7));
        assert!(took < within, "the wait ran to its end: {took:?}");
        assert!(report.output().is_truncated(), "{:?}", report.output().lines().last());

        // Without a pipe, tmux 3.7 and newer keep the pane open until the writer has ended.
        let (exit, took, read) = session
            .try_with_program(writer("read -r go; ")?, $($async)? |program| {
                program.pane().stop_pipe()$(.$wait)??;
                program.pane().send_line("")$(.$wait)??;
                let started = Instant::now();
                let exit = program.wait(within)$(.$wait)??;
                let took = started.elapsed();
                let read = program.output(ProgramOutputLimits::default())$(.$wait)?;
                Ok::<_, Failure>((exit, took, read))
            })
            $(.$wait)??;
        assert_eq!(exit, PaneExit::Exited(7));
        assert!(took < within, "the wait ran to its end: {took:?}");
        match read {
            Ok(output) => assert!(output.is_truncated(), "{:?}", output.lines().last()),
            // The writer moves the scrollback during each try.
            Err(Error::CaptureRangeChanged) => {}
            Err(error) => return Err(error.into()),
        }

        fixture.shutdown()$(.$wait)??;
    }};
}

/// Exits 7 and leaves enough writers that tmux has unread output nearly all the time.
const LEAVES_WRITERS: &str = "read -r go; for i in 1 2 3 4 5 6; do timeout -s KILL 8 yes bg & done; \
                              sleep 0.3; exit 7";

/// The first tmux that keeps a pane without a pipe open for unread output.
const STAYS_OPEN: ReleaseVersion = ReleaseVersion::new(3, 7, ReleaseSuffix::FINAL);

macro_rules! looks_again_at_an_open_pane {
    ($client:ident $(.$wait:ident $async:ident)?) => {{
        use libtmux::$client::test::{TestServer, scaled};

        let fixture = TestServer::new()$(.$wait)??;
        needs_the_program_run!(fixture $(, .$wait)?);
        if !fixture.server().daemon_version()$(.$wait)??.has_behavior(&STAYS_OPEN) {
            return Ok(fixture.shutdown()$(.$wait)??);
        }
        let other = Other(fixture.socket_path());
        let session = fixture.session("owner")$(.$wait)??;
        let within = scaled(Duration::from_secs(10));

        // tmux closes the pane when it finds nothing unread, which can happen at any look.
        for attempt in 1..=10 {
            let program = PaneProgram::new("sh")?.args(["-c", LEAVES_WRITERS]);
            let (exit, looked, state) = session
                .try_with_program(program, $($async)? |program| {
                    program.pane().stop_pipe()$(.$wait)??;
                    program.pane().send_line("")$(.$wait)??;
                    let exit = program.wait(within)$(.$wait)??;
                    let started = Instant::now();
                    assert_eq!(program.wait(within)$(.$wait)??, exit);
                    let looked = started.elapsed();
                    let pane = program.pane().id().to_string();
                    let state = "#{pane_dead},#{pane_dead_status}";
                    let state = other.run(&["display-message", "-p", "-t", &pane, state])?;
                    Ok::<_, Failure>((exit, looked, state))
                })
                $(.$wait)??;
            assert_eq!(exit, PaneExit::Exited(7));
            if state == "0,7" {
                // Three more looks follow the first that finds the exit.
                assert!(looked >= Duration::from_millis(360), "{looked:?}");
                break;
            }
            assert!(attempt < 10, "tmux closed the pane each time: {state}");
        }

        fixture.shutdown()$(.$wait)??;
    }};
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_an_open_pane_is_looked_at_again() -> TestResult {
    looks_again_at_an_open_pane!(blocking);
    Ok(())
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_an_open_pane_is_looked_at_again() -> TestResult {
    looks_again_at_an_open_pane!(tokio.await async);
    Ok(())
}

/// Takes nothing for a while, and then all the pane prints.
const LATE_LOG: &str = "sleep 3; exec cat >> ";

/// More than tmux and the system keep between the pane and a pipe's reader.
const FORTY_THOUSAND_ROWS: &str =
    r#"read -r go; awk 'BEGIN { for (i = 1; i <= 40000; i++) print "row " i }'; exit 7"#;

macro_rules! leaves_a_log_its_time {
    ($client:ident $(.$wait:ident $async:ident)?) => {{
        use libtmux::$client::test::{TestServer, scaled};

        let fixture = TestServer::new()$(.$wait)??;
        needs_the_program_run!(fixture $(, .$wait)?);
        let other = Other(fixture.socket_path());
        let session = fixture.session("owner")$(.$wait)??;
        let within = scaled(Duration::from_secs(20));

        // A user's hook logs each new window, or another client logs the program's pane.
        for hooked in [true, false] {
            let log = fixture.socket_path().with_file_name(format!("log-{hooked}"));
            let pipe = format!("{LATE_LOG}'{}'", log.display());
            let hook = format!("pipe-pane \"{pipe}\"");
            if hooked {
                other.run(&["set-hook", "-g", "after-new-window", &hook])?;
            } else {
                other.run(&["set-hook", "-gu", "after-new-window"])?;
            }
            let printer = PaneProgram::new("sh")?.args(["-c", FORTY_THOUSAND_ROWS]);
            let exit = session
                .try_with_program(printer, $($async)? |program| {
                    if !hooked {
                        let pane = program.pane().id().to_string();
                        other.run(&["pipe-pane", "-t", &pane, &pipe])?;
                    }
                    program.pane().send_line("")$(.$wait)??;
                    Ok::<_, Failure>(program.wait(within)$(.$wait)??)
                })
                $(.$wait)??;
            assert_eq!(exit, PaneExit::Exited(7));

            // The pane is gone, and the log's process ends with what it still had to read.
            let limit = Instant::now() + within;
            let rows = loop {
                let logged = std::fs::read_to_string(&log)?;
                let rows = logged.lines().filter(|line| line.starts_with("row ")).count();
                if rows == 40_000 || Instant::now() >= limit {
                    break rows;
                }
                std::thread::sleep(Duration::from_millis(20));
            };
            assert_eq!(rows, 40_000, "hooked: {hooked}");
            std::fs::remove_file(&log)?;
        }

        fixture.shutdown()$(.$wait)??;
    }};
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_a_wait_leaves_another_client_s_log_its_time() -> TestResult {
    leaves_a_log_its_time!(blocking);
    Ok(())
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_a_wait_leaves_another_client_s_log_its_time() -> TestResult {
    leaves_a_log_its_time!(tokio.await async);
    Ok(())
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_an_exit_is_reported_while_a_process_keeps_writing() -> TestResult {
    reports_an_exit_past_a_writer!(blocking);
    Ok(())
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_an_exit_is_reported_while_a_process_keeps_writing() -> TestResult {
    reports_an_exit_past_a_writer!(tokio.await async);
    Ok(())
}

macro_rules! looks_at_an_emptied_pane {
    ($client:ident $(.$wait:ident $async:ident)?) => {{
        use libtmux::$client::Error;
        use libtmux::$client::test::{TestServer, scaled};

        let fixture = TestServer::new()$(.$wait)??;
        needs_the_program_run!(fixture $(, .$wait)?);
        let other = Other(fixture.socket_path());
        let session = fixture.session("owner")$(.$wait)??;
        let within = scaled(Duration::from_secs(10));

        let sleeper = PaneProgram::new("sleep")?.arg("611");
        let (pane, emptied, terminal, waited, read, stop) = session
            .try_with_program(sleeper, $($async)? |program| {
                let pane = program.pane().id().to_string();
                let emptied = other.run(&["respawn-pane", "-k", "-E", "-t", &pane]).is_ok();
                let terminal = other.run(&["display-message", "-p", "-t", &pane, "#{pane_tty}"])?;
                let within = if emptied { within } else { Duration::from_millis(200) };
                let waited = program.wait(within)$(.$wait)?;
                let read = program.output(ProgramOutputLimits::default())$(.$wait)?;
                let stop = program.terminate()$(.$wait)??;
                Ok::<_, Failure>((pane, emptied, terminal, waited, read, stop))
            })
            $(.$wait)??;
        let stays = !other.pane(&pane)?.is_empty();
        if !emptied {
            // No tmux before 3.8 can empty a pane, so the program still ran.
            assert!(matches!(waited, Ok(PaneExit::TimedOut)), "{waited:?}");
            assert_eq!((stop, stays), (ProgramStop::Requested, false));
        } else if terminal.is_empty() {
            // tmux 3.8a and later report no end, and take the terminal's name away.
            let gone = |error: &Error| {
                matches!(error, Error::ObjectGone { kind: ObjectKind::Program, .. })
            };
            assert!(waited.as_ref().is_err_and(&gone), "{waited:?}");
            assert!(read.as_ref().is_err_and(&gone), "{read:?}");
            assert_eq!((stop, stays), (ProgramStop::Unidentified, true));
        } else {
            // tmux 3.8 shows such a pane as one whose program was ended by the hangup.
            assert!(matches!(waited, Ok(PaneExit::Signalled(_))), "{waited:?}");
            assert!(read.is_ok(), "{read:?}");
            assert_eq!((stop, stays), (ProgramStop::AlreadyEnded, false));
        }

        fixture.shutdown()$(.$wait)??;
    }};
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_an_emptied_pane_holds_no_program() -> TestResult {
    looks_at_an_emptied_pane!(blocking);
    Ok(())
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_an_emptied_pane_holds_no_program() -> TestResult {
    looks_at_an_emptied_pane!(tokio.await async);
    Ok(())
}

/// What another client does around the program's pane, and the pane it wants to keep.
type Rearrange = fn(&Other<'_>, &str) -> Result<String, Failure>;

const REARRANGED: [(&str, Rearrange); 4] = [
    ("split", |other, program| {
        other.make(&["split-window", "-t", program])
    }),
    ("linked", |other, program| {
        other.make(&["new-session", "-s", "linked"])?;
        other.run(&["link-window", "-d", "-s", program, "-t", "linked:"])?;
        other.make(&["split-window", "-t", program])
    }),
    ("joined", |other, program| {
        let theirs = other.make(&["new-session", "-s", "joined"])?;
        other.run(&["join-pane", "-d", "-s", program, "-t", &theirs])?;
        Ok(theirs)
    }),
    ("swapped", |other, program| {
        let theirs = other.make(&["new-session", "-s", "swapped"])?;
        other.run(&["swap-pane", "-d", "-s", program, "-t", &theirs])?;
        Ok(theirs)
    }),
];

macro_rules! removes_only_the_pane {
    ($client:ident $(.$wait:ident $async:ident)?) => {{
        use libtmux::$client::test::{TestServer, scaled};

        let fixture = TestServer::new()$(.$wait)??;
        needs_the_program_run!(fixture $(, .$wait)?);
        let other = Other(fixture.socket_path());
        let session = fixture.session("owner")$(.$wait)??;
        let within = scaled(Duration::from_secs(10));

        for (name, rearrange) in REARRANGED {
            let sleeper = PaneProgram::new("sleep")?.arg("611");
            let (pane, process, kept, before) = session
                .try_with_program(sleeper, $($async)? |program| {
                    let pane = program.pane().id().to_string();
                    let process = program.pane().pid().ok_or("no process")?;
                    let kept = rearrange(&other, &pane)?;
                    // The program is found by its pane's ID, wherever the pane was moved.
                    assert_eq!(program.wait(Duration::ZERO)$(.$wait)??, PaneExit::TimedOut, "{name}");
                    let before = other.pane(&kept)?;
                    Ok::<_, Failure>((pane, process, kept, before))
                })
                $(.$wait)??;
            assert_eq!(other.pane(&pane)?, [""; 0], "{name}: the program's pane stayed");
            assert!(ends(process, within)?, "{name}: the program still runs");
            assert!(!before.is_empty(), "{name}");
            assert_eq!(other.pane(&kept)?, before, "{name}: another client's pane");
        }

        // The signal finds a moved program too.
        let sleeper = PaneProgram::new("sleep")?.arg("611");
        let theirs = other.make(&["new-session", "-s", "signalled"])?;
        let (stop, exit) = session
            .try_with_program(sleeper, $($async)? |program| {
                let pane = program.pane().id().to_string();
                other.run(&["join-pane", "-d", "-s", &pane, "-t", &theirs])?;
                let stop = program.terminate()$(.$wait)??;
                Ok::<_, Failure>((stop, program.wait(within)$(.$wait)??))
            })
            $(.$wait)??;
        assert_eq!(stop, ProgramStop::Requested);
        assert!(matches!(&exit, PaneExit::Signalled(signal) if is_sigterm(signal)), "{exit:?}");

        // tmux ends a session with its last pane, and that is the program's here.
        let last = fixture.session("last")$(.$wait)??;
        let first = last.windows()$(.$wait)??.remove(0).id().to_string();
        let sleeper = PaneProgram::new("sleep")?.arg("611");
        last.try_with_program(sleeper, $($async)? |_program| other.run(&["kill-window", "-t", &first]))
            $(.$wait)??;
        let sessions = other.run(&["list-sessions", "-F", "#{session_name}"])?;
        assert!(!sessions.lines().any(|name| name == "last"), "{sessions}");
        assert!(sessions.lines().any(|name| name == "owner"), "{sessions}");

        fixture.shutdown()$(.$wait)??;
    }};
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_cleanup_keeps_what_another_client_put_beside_the_program() -> TestResult {
    removes_only_the_pane!(blocking);
    Ok(())
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_cleanup_keeps_what_another_client_put_beside_the_program() -> TestResult {
    removes_only_the_pane!(tokio.await async);
    Ok(())
}

/// The caller of the scope panics, which the blocking client cleans up after.
#[cfg(feature = "blocking")]
#[test]
fn blocking_a_scope_that_panics_keeps_another_client_s_split() -> TestResult {
    use libtmux::blocking::test::TestServer;

    let fixture = TestServer::new()?;
    needs_the_program_run!(fixture);
    let other = Other(fixture.socket_path());
    let session = fixture.session("owner")?;
    let mut panes = None;
    let sleeper = PaneProgram::new("sleep")?.arg("611");
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        session.try_with_program(sleeper, |program| -> Result<(), Failure> {
            let pane = program.pane().id().to_string();
            let kept = other.make(&["split-window", "-t", &pane])?;
            let before = other.pane(&kept)?;
            panes = Some((pane, kept, before));
            panic!("the operation panicked");
        })
    }));
    assert!(outcome.is_err());
    let (pane, kept, before) = panes.ok_or("the operation did not run")?;
    assert_eq!(other.pane(&pane)?, [""; 0]);
    assert_eq!(other.pane(&kept)?, before);
    Ok(fixture.shutdown()?)
}

/// The caller of the scope goes away, which the supervisor cleans up after.
#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_a_dropped_scope_keeps_another_client_s_split() -> TestResult {
    use libtmux::tokio::test::{TestServer, scaled};

    let fixture = TestServer::new().await?;
    needs_the_program_run!(fixture, .await);
    let other = Other(fixture.socket_path());
    let session = fixture.session("owner").await?;
    let within = scaled(Duration::from_secs(10));
    let (sender, split) = tokio::sync::oneshot::channel();
    let sleeper = PaneProgram::new("sleep")?.arg("611");
    let scope = session.try_with_program(sleeper, async |program| {
        let pane = program.pane().id().to_string();
        let kept = other.make(&["split-window", "-t", &pane])?;
        drop(sender.send((pane, kept)));
        std::future::pending::<Result<(), Failure>>().await
    });
    let (pane, kept) = tokio::select! {
        outcome = scope => return Err(format!("the scope ended: {outcome:?}").into()),
        split = split => split?,
    };
    let before = other.pane(&kept)?;
    wait_for_removal(&other, &pane, within).await?;
    assert_eq!(before.len(), 1);
    assert_eq!(other.pane(&kept)?, before);
    Ok(fixture.shutdown().await?)
}

macro_rules! fails_to_start {
    ($client:ident $(.$wait:ident)?) => {{
        use libtmux::$client::test::{TestServer, scaled};
        use libtmux::$client::Server;

        let fixture = TestServer::new()$(.$wait)??;
        needs_the_program_run!(fixture $(, .$wait)?);
        let other = Other(fixture.socket_path());
        let session = fixture.session("owner")$(.$wait)??;
        let within = scaled(Duration::from_secs(10));

        // Another client splits the window, or respawns the pane, and the start then fails.
        for (name, action) in [
            ("split", r#"kept=$(tmux split-window -d -P -F '#{pane_id}' -t "$pane" sleep 622)"#),
            ("respawned", r#"tmux respawn-pane -k -t "$pane" sleep 622; kept=$pane"#),
        ] {
            let action = format!("{action}\n    echo \"$kept\" > \"$0.note\"; echo refused >&2; exit 1");
            let wrapper = Wrapper::install(
                fixture.socket_path(),
                concat!(stringify!($client), " failed start"),
                &AT_THE_RESPAWN.replace("ACTION", &action),
            )?;
            let server = Server::builder()
                .socket_path(fixture.socket_path())
                .tmux_executable(wrapper.path())
                .build()?;
            let owner = server.session_by_id(session.id())$(.$wait)??.ok_or("no session")?;
            let sleeper = PaneProgram::new("sleep")?.arg("611");
            let failed = owner.run_program(sleeper, within)$(.$wait)?;
            assert!(failed.is_err(), "{name}: {failed:?}");
            let kept = std::fs::read_to_string(wrapper.note())?;
            assert_eq!(other.pane(kept.trim())?.len(), 1, "{name}: another client's pane");
            let window = other.run(&["list-panes", "-t", kept.trim(), "-F", "#{pane_id}"])?;
            assert_eq!(window, kept.trim(), "{name}: the scope's own pane stayed");
            other.run(&["kill-pane", "-t", kept.trim()])?;
        }

        // tmux ends the placeholder and then has no process for the program.
        if cfg!(target_os = "linux") && !rustix::process::geteuid().is_root() {
            let limit = r#"prlimit --pid "$(tmux display-message -p '#{pid}')" --nproc=1:"#;
            let wrapper = Wrapper::install(
                fixture.socket_path(),
                concat!(stringify!($client), " no process"),
                &AT_THE_RESPAWN.replace("ACTION", limit),
            )?;
            let server = Server::builder()
                .socket_path(fixture.socket_path())
                .tmux_executable(wrapper.path())
                .build()?;
            let owner = server.session_by_id(session.id())$(.$wait)??.ok_or("no session")?;
            let sleeper = PaneProgram::new("sleep")?.arg("611");
            let failed = owner.run_program(sleeper, within)$(.$wait)?;
            assert!(failed.is_err(), "the program ran: {failed:?}");
            assert_eq!(session.windows()$(.$wait)??.len(), 1, "an empty pane stayed");
        }

        fixture.shutdown()$(.$wait)??;
    }};
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_a_failed_start_removes_only_its_own_pane() -> TestResult {
    fails_to_start!(blocking);
    Ok(())
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_a_failed_start_removes_only_its_own_pane() -> TestResult {
    fails_to_start!(tokio.await);
    Ok(())
}

macro_rules! asks_again_when_refused {
    ($client:ident $(.$wait:ident $async:ident)?) => {{
        use libtmux::$client::test::TestServer;
        use libtmux::$client::{ScopeError, Server};

        let fixture = TestServer::new()$(.$wait)??;
        needs_the_program_run!(fixture $(, .$wait)?);
        let other = Other(fixture.socket_path());
        let session = fixture.session("owner")$(.$wait)??;

        // A tmux that is held up reads the scope's condition as false, or the guard around it.
        for (refusals, removed) in [(9, true), (10, false)] {
            let refuses = format!(
                r#"case "$*" in *kill-pane*)
    echo refused >> "$0.note"
    refused=$(grep -c . "$0.note")
    if [ "$refused" -le {refusals} ]; then
        if [ $((refused % 2)) = 1 ]; then
            echo 'unknown command: libtmux-program-kept' >&2; exit 1
        fi
        for argument; do
            shift
            case "$argument" in '#{{'*) argument= ;; esac
            set -- "$@" "$argument"
        done
    fi
;; esac"#
            );
            let wrapper = Wrapper::install(
                fixture.socket_path(),
                concat!(stringify!($client), " refuses"),
                &refuses,
            )?;
            let server = Server::builder()
                .socket_path(fixture.socket_path())
                .tmux_executable(wrapper.path())
                .build()?;
            let owner = server.session_by_id(session.id())$(.$wait)??.ok_or("no session")?;
            let sleeper = PaneProgram::new("sleep")?.arg("611");
            let outcome = owner
                .try_with_program(sleeper, $($async)? |program| {
                    Ok::<_, Failure>(program.pane().id().to_string())
                })
                $(.$wait)?;
            let pane = match outcome {
                Ok(pane) if removed => pane,
                Err(ScopeError::Cleanup { value: pane, .. }) if !removed => pane,
                outcome => return Err(format!("{refusals} refusals: {outcome:?}").into()),
            };
            assert_eq!(std::fs::read_to_string(wrapper.note())?.lines().count(), 10);
            assert_eq!(other.pane(&pane)?.is_empty(), removed, "{refusals} refusals");
        }

        fixture.shutdown()$(.$wait)??;
    }};
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_cleanup_does_not_call_a_pane_removed_that_holds_the_program() -> TestResult {
    asks_again_when_refused!(blocking);
    Ok(())
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_cleanup_does_not_call_a_pane_removed_that_holds_the_program() -> TestResult {
    asks_again_when_refused!(tokio.await async);
    Ok(())
}

macro_rules! looks_again_after_a_cut_off_reply {
    ($client:ident $(.$wait:ident $async:ident)?) => {{
        use libtmux::$client::test::TestServer;
        use libtmux::$client::{ScopeError, Server};

        let fixture = TestServer::new()$(.$wait)??;
        needs_the_program_run!(fixture $(, .$wait)?);
        let session = fixture.session("owner")$(.$wait)??;

        // tmux 3.7 and newer send what they have of a format after 100 ms, which can be nothing.
        for (cuts, starts) in [(9, true), (10, false)] {
            let cut = format!(
                r#"case "$*" in *" respawn-pane "*) : > "$0.note" ;; *libtmux-pane:program:*)
    if [ -e "$0.note" ]; then
        echo look >> "$0.note"
        looks=$(grep -c . "$0.note")
        if [ "$looks" -le {cuts} ]; then
            [ $((looks % 2)) = 1 ] || exit 0
            tmux "$@" 2>&1 | sed 's/,1$/,/' >&2; exit 1
        fi
    fi
;; esac"#
            );
            let label = concat!(stringify!($client), " cuts");
            let wrapper = Wrapper::install(fixture.socket_path(), label, &cut)?;
            let server = Server::builder()
                .socket_path(fixture.socket_path())
                .tmux_executable(wrapper.path())
                .build()?;
            let owner = server.session_by_id(session.id())$(.$wait)??.ok_or("no session")?;
            let sleeper = PaneProgram::new("sleep")?.arg("611");
            let outcome = owner
                .try_with_program(sleeper, $($async)? |_| Ok::<_, Failure>(()))
                $(.$wait)?;
            match &outcome {
                Ok(()) if starts => {}
                Err(ScopeError::Creation(error)) if !starts && !error.is_object_gone() => {}
                outcome => return Err(format!("{cuts} replies cut off: {outcome:?}").into()),
            }
            assert_eq!(std::fs::read_to_string(wrapper.note())?.lines().count(), 10);
            assert_eq!(session.windows()$(.$wait)??.len(), 1, "{cuts} replies cut off");
        }

        fixture.shutdown()$(.$wait)??;
    }};
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_a_cut_off_reply_is_asked_for_again() -> TestResult {
    looks_again_after_a_cut_off_reply!(blocking);
    Ok(())
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_a_cut_off_reply_is_asked_for_again() -> TestResult {
    looks_again_after_a_cut_off_reply!(tokio.await async);
    Ok(())
}

macro_rules! finds_the_pane_gone {
    ($client:ident $(.$wait:ident $async:ident)?) => {{
        use libtmux::$client::test::{TestServer, scaled};

        // No client is attached, so tmux has no other pane to answer for.
        let fixture = TestServer::new()$(.$wait)??;
        needs_the_program_run!(fixture $(, .$wait)?);
        let other = Other(fixture.socket_path());
        let session = fixture.session("owner")$(.$wait)??;
        let within = scaled(Duration::from_secs(10));

        let sleeper = PaneProgram::new("sleep")?.arg("611");
        let (exit, read) = session
            .try_with_program(sleeper, $($async)? |program| {
                other.run(&["kill-pane", "-t", program.pane().id().as_ref()])?;
                let exit = program.wait(within)$(.$wait)??;
                let read = program.output(ProgramOutputLimits::default())$(.$wait)?;
                Ok::<_, Failure>((exit, read))
            })
            $(.$wait)??;
        assert_eq!(exit, PaneExit::Gone);
        assert!(read.as_ref().is_err_and(|error| error.is_object_gone()), "{read:?}");

        // A hook that fails makes tmux refuse a removal that it has done.
        other.run(&["set-hook", "-g", "after-kill-pane", "run-shell 'exit 1'"])?;
        let ends = PaneProgram::new("sh")?.args(["-c", "exit 7"]);
        let report = session.run_program(ends, within)$(.$wait)??;
        assert_eq!(report.exit(), &PaneExit::Exited(7));
        assert_eq!(session.windows()$(.$wait)??.len(), 1);

        fixture.shutdown()$(.$wait)??;
    }};
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_a_pane_that_is_already_gone_ends_the_scope() -> TestResult {
    finds_the_pane_gone!(blocking);
    Ok(())
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_a_pane_that_is_already_gone_ends_the_scope() -> TestResult {
    finds_the_pane_gone!(tokio.await async);
    Ok(())
}

/// The caller goes away while the program is being started.
#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_a_dropped_start_keeps_another_client_s_split() -> TestResult {
    use libtmux::tokio::test::{TestServer, scaled};

    let fixture = TestServer::new().await?;
    needs_the_program_run!(fixture, .await);
    let other = Other(fixture.socket_path());
    let session = fixture.session("owner").await?;
    let within = scaled(Duration::from_secs(10));
    let slow = AT_THE_RESPAWN.replace(
        "ACTION",
        r#"kept=$(tmux split-window -d -P -F '#{pane_id}' -t "$pane" sleep 622)
    echo "$pane $kept" > "$0.part" && mv "$0.part" "$0.note"
    sleep 1"#,
    );
    let wrapper = Wrapper::install(fixture.socket_path(), "slow start", &slow)?;
    let server = libtmux::tokio::Server::builder()
        .socket_path(fixture.socket_path())
        .tmux_executable(wrapper.path())
        .build()?;
    let owner = server.sessions().await?.remove(0);
    assert_eq!(owner.id(), session.id());

    let sleeper = PaneProgram::new("sleep")?.arg("611");
    let noted = async {
        loop {
            if let Ok(note) = std::fs::read_to_string(wrapper.note()) {
                break note;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    let note = tokio::select! {
        outcome = owner.run_program(sleeper, within) => {
            return Err(format!("the program ran: {outcome:?}").into());
        }
        note = noted => note,
    };
    let (pane, kept) = note.trim().split_once(' ').ok_or("no panes noted")?;
    let before = other.pane(kept)?;
    assert_eq!(before.len(), 1);
    wait_for_removal(&other, pane, within).await?;
    assert_eq!(other.pane(kept)?, before);
    drop(wrapper);
    Ok(fixture.shutdown().await?)
}

/// The caller goes away and shuts the server down, and the runtime may end right after that.
#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_shutdown_waits_for_the_pane_of_a_dropped_program() -> TestResult {
    use libtmux::tokio::Error;
    use libtmux::tokio::test::{TestServer, scaled};

    let fixture = TestServer::new().await?;
    needs_the_program_run!(fixture, .await);
    let other = Other(fixture.socket_path());
    fixture.session("owner").await?;
    let within = scaled(Duration::from_secs(10));
    let list = ["list-panes", "-a", "-F", "#{pane_id} #{pane_pid}"];
    let before = other.run(&list)?;

    // The window is made, the program is made, or the operation runs, and nobody has said so yet.
    for request in ["new-window", "respawn-pane", "set-buffer"] {
        let hold = format!(
            r#"case " $* " in *" {request} "*)
    tmux "$@"; status=$?
    : > "$0.note"
    sleep 0.3
    exit "$status" ;;
esac"#
        );
        let wrapper = Wrapper::install(fixture.socket_path(), request, &hold)?;
        let server = libtmux::tokio::Server::builder()
            .socket_path(fixture.socket_path())
            .tmux_executable(wrapper.path())
            .build()?;
        let owner = server.sessions().await?.remove(0);
        let reached = async {
            while !wrapper.note().exists() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        let sleeper = PaneProgram::new("sleep")?.arg("611");
        tokio::select! {
            outcome = owner.with_program(sleeper, async |_| {
                let entered = libtmux::Command::new("set-buffer").arg("entered");
                assert!(server.cmd(entered).await?.success());
                std::future::pending::<Result<(), Error>>().await
            }) => return Err(format!("the scope ended: {outcome:?}").into()),
            () = reached => {}
        }
        let limit = Instant::now() + within;
        while let Err(error) = server.shutdown().await {
            let pending = matches!(error, Error::ShutdownPending);
            assert!(pending && Instant::now() < limit, "{request}: {error:?}");
        }
        assert_eq!(
            other.run(&list)?,
            before,
            "{request}: a pane is left after shutdown"
        );
    }

    Ok(fixture.shutdown().await?)
}

macro_rules! reads_again_after_a_cut_off_answer {
    ($client:ident $(.$wait:ident)?) => {{
        use libtmux::$client::Server;
        use libtmux::$client::test::{TestServer, scaled};

        let fixture = TestServer::new()$(.$wait)??;
        needs_the_program_run!(fixture $(, .$wait)?);
        let session = fixture.session("owner")$(.$wait)??;

        // The first row of the started pane ends early, and the guard of the first read is empty.
        let cut = r#"case " $* " in
*" respawn-pane "*) : > "$0.note" ;;
*pane_synchronized*)
    if [ -e "$0.note" ] && ! grep -q row "$0.note"; then
        echo row >> "$0.note"
        tmux "$@" | head -c 60; exit 0
    fi ;;
*capture-pane*)
    if ! grep -q read "$0.note"; then
        echo read >> "$0.note"
        for argument; do
            shift
            case "$argument" in '#{'*) argument= ;; esac
            set -- "$@" "$argument"
        done
    fi ;;
esac"#;
        let label = concat!(stringify!($client), " cuts an answer");
        let wrapper = Wrapper::install(fixture.socket_path(), label, cut)?;
        let server = Server::builder()
            .socket_path(fixture.socket_path())
            .tmux_executable(wrapper.path())
            .build()?;
        let owner = server.session_by_id(session.id())$(.$wait)??.ok_or("no session")?;
        let program = PaneProgram::new("sh")?.args(["-c", "echo line; sleep 0.5; exit 7"]);
        let within = scaled(Duration::from_secs(10));
        let report = owner.run_program(program, within)$(.$wait)??;
        assert_eq!(std::fs::read_to_string(wrapper.note())?, "row\nread\n");
        assert_eq!(*report.exit(), PaneExit::Exited(7));
        assert_eq!(report.output().lines(), ["line"]);
        assert!(!report.output().is_truncated());

        drop(wrapper);
        fixture.shutdown()$(.$wait)??;
    }};
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_a_cut_off_answer_is_asked_for_again() -> TestResult {
    reads_again_after_a_cut_off_answer!(blocking);
    Ok(())
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_a_cut_off_answer_is_asked_for_again() -> TestResult {
    reads_again_after_a_cut_off_answer!(tokio.await);
    Ok(())
}

/// Let the supervisor run while a pane is still listed.
#[cfg(feature = "tokio")]
async fn wait_for_removal(other: &Other<'_>, pane: &str, within: Duration) -> TestResult {
    let limit = Instant::now() + within;
    while !other.pane(pane)?.is_empty() {
        if Instant::now() >= limit {
            return Err(format!("pane {pane} was not removed").into());
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    Ok(())
}

/// tmux 3.5 to 3.7c exit when a `run-shell` job prints, or fails, after its client was ended.
///
/// A deadline ends the client of the request it falls in, and so does a dropped future. No request
/// of a program may have such a job by then.
macro_rules! survives_calls_cut_short {
    ($client:ident $(.$wait:ident $async:ident $scaled:ident)?) => {{
        use libtmux::$client::test::{TestServer$(, $scaled)?};

        let fixture = TestServer::new()$(.$wait)??;
        needs_the_program_run!(fixture $(, .$wait)?);
        let session = fixture.session("owner")$(.$wait)??;
        fixture.session("other")$(.$wait)??;
        let sleeper = PaneProgram::new("sleep")?.arg("60");
        let deadlines = || (0..160).step_by(4).map(Duration::from_millis);

        session
            .try_with_program(sleeper.clone(), $($async)? |program| {
                for within in deadlines() {
                    assert_eq!(program.wait(within)$(.$wait)??, PaneExit::TimedOut);
                }
                Ok::<_, Failure>(())
            })
            $(.$wait)??;
        $(for within in deadlines() {
            let call = session.run_program(sleeper.clone(), Duration::from_secs(60));
            assert!(tokio::time::timeout(within, call).$wait.is_err());
        }
        // The scopes go on with their cleanup, which takes a slow machine a while.
        let limit = Instant::now() + scaled(Duration::from_secs(30));
        while let Err(error) = fixture.server().shutdown().$wait {
            let pending = matches!(error, libtmux::$client::Error::ShutdownPending);
            assert!(pending && Instant::now() < limit, "{error:?}");
        }
        )?

        let kept = Other(fixture.socket_path()).run(&["list-panes", "-a", "-F", "#{session_name}"])?;
        assert_eq!(kept, "other\nowner");
        fixture.shutdown()$(.$wait)??;
    }};
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_calls_cut_short_leave_the_server_running() -> TestResult {
    survives_calls_cut_short!(blocking);
    Ok(())
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_calls_cut_short_leave_the_server_running() -> TestResult {
    survives_calls_cut_short!(tokio.await async scaled);
    Ok(())
}

/// Once a handle observes that another client replaced its pane with the same
/// command, later calls and cleanup keep refusing that pane even after the
/// replacement ends and tmux 3.8+ clears `pane_pid`.
macro_rules! replaced_program_stays_replaced {
    ($client:ident $(.$wait:ident $async:ident)?) => {{
        use libtmux::$client::Error;
        use libtmux::$client::test::{TestServer, retry_until, scaled};

        let fixture = TestServer::new()$(.$wait)??;
        needs_the_program_run!(fixture $(, .$wait)?);
        let other = Other(fixture.socket_path());
        let session = fixture.session("owner")$(.$wait)??;
        let within = scaled(Duration::from_secs(10));
        let flag = fixture
            .socket_path()
            .with_file_name(concat!(stringify!($client), "-replacement-ran"));
        let script = format!(
            "if [ -e '{0}' ]; then echo replacement; sleep 0.6; exit 42; \
             else : > '{0}'; exec sleep 611; fi",
            flag.display()
        );
        let same = PaneProgram::new("sh")?.args(["-c", &script]);
        let pane_id = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        let pane_id_seen = std::sync::Arc::clone(&pane_id);

        let result = session
            .try_with_program(same.clone(), $($async)? |program| {
                let pane = program.pane().id().to_string();
                *pane_id_seen.lock().expect("lock") = pane.clone();
                retry_until(within, $($async)? || flag.exists())$(.$wait)??;

                other.run(&[
                    "respawn-pane",
                    "-k",
                    "-t",
                    &pane,
                    "sh",
                    "-c",
                    &script,
                ])?;
                let first = program.wait(within)$(.$wait)?;
                assert!(
                    matches!(first, Err(Error::ObjectGone { kind: ObjectKind::Program, .. })),
                    "first wait: {first:?}"
                );

                // Wait for the same-command replacement to end so 3.8+ clears pane_pid.
                retry_until(within, $($async)? || {
                    other
                        .run(&["display-message", "-p", "-t", &pane, "#{pane_dead_status}"])
                        .is_ok_and(|s| s == "42")
                })$(.$wait)??;

                let second_wait = program.wait(within)$(.$wait)?;
                let second_out = program.output(ProgramOutputLimits::default())$(.$wait)?;
                let second_stop = program.terminate()$(.$wait)??;
                assert!(
                    matches!(second_wait, Err(Error::ObjectGone { kind: ObjectKind::Program, .. })),
                    "second wait: {second_wait:?}"
                );
                assert!(
                    matches!(second_out, Err(Error::ObjectGone { kind: ObjectKind::Program, .. })),
                    "second output: {second_out:?}"
                );
                assert_eq!(second_stop, ProgramStop::Unidentified);
                Ok::<_, Failure>(())
            })
            $(.$wait)?;
        assert!(result.is_ok(), "cleanup must leave the replacement pane alone: {result:?}");
        let pane = pane_id.lock().expect("lock").clone();
        let kept = other.run(&["display-message", "-p", "-t", &pane, "#{pane_dead_status}"])?;
        assert_eq!(kept, "42", "the replacement pane was removed");
        let _ = std::fs::remove_file(&flag);
        fixture.shutdown()$(.$wait)??;
    }};
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_a_replaced_program_stays_replaced() -> TestResult {
    replaced_program_stays_replaced!(blocking);
    Ok(())
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_a_replaced_program_stays_replaced() -> TestResult {
    replaced_program_stays_replaced!(tokio.await async);
    Ok(())
}

/// A wait whose deadline arrives while a slow user pipe keeps the pane open
/// returns the exit tmux already recorded instead of `TimedOut`.
macro_rules! returns_recorded_exit_at_deadline {
    ($client:ident $(.$wait:ident $async:ident)?) => {{
        use libtmux::$client::test::{TestServer, scaled};

        let fixture = TestServer::new()$(.$wait)??;
        needs_the_program_run!(fixture $(, .$wait)?);
        let other = Other(fixture.socket_path());
        let session = fixture.session("owner")$(.$wait)??;
        let exit = session
            .try_with_program(
                PaneProgram::new("sh")?.args(["-c", PRINTS_AND_EXITS]),
                $($async)? |program| {
                    let pane = program.pane().id().to_string();
                    other.run(&["pipe-pane", "-t", &pane, DOES_NOT_READ])?;
                    program.pane().send_line("")$(.$wait)??;
                    // Short enough to expire while the unread pipe keeps the pane open.
                    Ok::<_, Failure>(program.wait(scaled(Duration::from_millis(700)))$(.$wait)??)
                },
            )
            $(.$wait)??;
        assert_eq!(exit, PaneExit::Exited(7));
        fixture.shutdown()$(.$wait)??;
    }};
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_a_wait_returns_a_recorded_exit_at_its_deadline() -> TestResult {
    returns_recorded_exit_at_deadline!(blocking);
    Ok(())
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_a_wait_returns_a_recorded_exit_at_its_deadline() -> TestResult {
    returns_recorded_exit_at_deadline!(tokio.await async);
    Ok(())
}

/// On tmux 3.5 through 3.7c, stopping a client while a user hook's `run-shell`
/// prints kills the server. With generous caller limits, no internal timeout of
/// the program run stops a client prematurely.
macro_rules! slow_printing_hooks_survive {
    ($client:ident $(.$wait:ident)?) => {{
        use libtmux::$client::test::{TestServer, scaled};

        let fixture = TestServer::new()$(.$wait)??;
        needs_the_program_run!(fixture $(, .$wait)?);
        let other = Other(fixture.socket_path());
        let session = fixture.session("owner")$(.$wait)??;
        fixture.session("keep")$(.$wait)??;
        let within = scaled(Duration::from_secs(20));

        for hook in [
            "after-new-window",
            "after-set-option",
            "after-pipe-pane",
            "after-list-panes",
            "after-capture-pane",
            "after-display-message",
            "after-kill-pane",
        ] {
            for job in ["run-shell 'sleep 2; echo saved'", "run-shell 'sleep 2; exit 1'"] {
                other.run(&["set-hook", "-g", hook, job])?;
                let started = Instant::now();
                let report = session
                    .run_program(PaneProgram::new("sh")?.args(["-c", "exit 7"]), within)
                    $(.$wait)?;
                // Give a detached/aborted hook time to finish printing on 3.5-3.7c.
                if started.elapsed() < Duration::from_secs(2) {
                    std::thread::sleep(Duration::from_millis(2500));
                }
                other.run(&["set-hook", "-gu", hook])?;
                // A printing hook on `list-panes` appends text to the listing, and a failing
                // hook makes tmux exit 1; either way the server must stay up.
                if job.contains("echo saved")
                    && matches!(hook, "after-display-message" | "after-kill-pane")
                {
                    assert_eq!(report?.exit(), &PaneExit::Exited(7), "{hook} ({job})");
                }
                let sessions = other.run(&["list-sessions", "-F", "#{session_name}"])?;
                assert!(
                    sessions.lines().any(|line| line == "keep"),
                    "{hook} ({job}): server lost: {sessions:?}"
                );
            }
        }

        fixture.shutdown()$(.$wait)??;
    }};
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_slow_printing_hooks_leave_the_server_running() -> TestResult {
    slow_printing_hooks_survive!(blocking);
    Ok(())
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_slow_printing_hooks_leave_the_server_running() -> TestResult {
    slow_printing_hooks_survive!(tokio.await);
    Ok(())
}
