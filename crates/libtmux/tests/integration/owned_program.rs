//! Both native clients run a program they own, and refuse a tmux older than 3.6.

use std::ffi::{OsStr, OsString};
use std::io;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

#[cfg(feature = "blocking")]
use libtmux::blocking::test::install_executable;
#[cfg(all(not(feature = "blocking"), feature = "tokio"))]
use libtmux::tokio::test::install_executable;
use libtmux::{
    Command, PaneExit, PaneProgram, PaneWait, ProgramOutput, ProgramOutputLimits, ProgramStop,
    ReleaseSuffix, ReleaseVersion, Respawn, since,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// What tmux lists for every session, window and pane.
const LISTINGS: [&[&str]; 3] = [
    &["list-sessions", "-F", "#{session_id} #{session_name}"],
    &["list-windows", "-a", "-F", "#{session_id} #{window_id}"],
    &[
        "list-panes",
        "-a",
        "-F",
        "#{window_id} #{pane_id} #{pane_pid}",
    ],
];

/// A space, a dollar sign, an empty argument and a trailing semicolon.
const ARGS: &[&str] = &["two words", "$HOME", "", "tail;"];

/// Prints three thousand lines, which is more than a read keeps, and goes on
/// printing with a pause too short to read the pane in.
const KEEPS_PRINTING: &str = r#"i=0
while [ "$i" -lt 3000 ]; do echo "tick $i"; i=$((i + 1)); done
while :; do
    echo "tick $i"; i=$((i + 1))
    j=0; while [ "$j" -lt 100 ]; do j=$((j + 1)); done
done"#;

/// A line with an accent, a symbol and three wide characters.
const NOT_ASCII: &str = "h\u{e9}llo \u{2713} \u{65e5}\u{672c}\u{8a9e}";

/// Records its process ID, closes its terminal and runs on. It ignores the
/// hangup tmux causes when it then closes its own side.
const CLOSES_ITS_TERMINAL: &str =
    r#"trap '' HUP; echo $$ > "$1"; exec </dev/null >/dev/null 2>&1; exec sleep 120"#;

/// Exits 7 and leaves a process that holds the terminal. The process ignores
/// the hangup, and its ID is recorded.
const LEAVES_A_PROCESS: &str = r#"trap '' HUP; sleep 120 & echo $! > "$1"; exit 7"#;

/// Prints fifty numbered lines, which is more than a pane shows, then waits.
const FIFTY_LINES: &str =
    r#"i=1; while [ "$i" -le 50 ]; do echo "line-$i"; i=$((i + 1)); done; exec sleep 600"#;

/// A script that records the arguments it was started with, then exits 7.
///
/// tmux can miss what a program writes as it exits. The script asks for the
/// cursor position after its line, and tmux answers once it has read the
/// line, so the script stays until its output is on the screen.
struct Recorder {
    executable: PathBuf,
}

impl Recorder {
    fn install(socket: &Path, label: &str) -> io::Result<Self> {
        let executable = socket.with_file_name(format!("{label} recorder"));
        install_executable(
            &executable,
            r#"#!/bin/sh
{
    printf '%s\n' "$#"
    for argument; do printf '%s\000' "$argument"; done
} > "$0.argv" || exit 1
printf 'recorded %s\n' "$#"
stty -icanon -echo
printf '\033[6n'
while [ "$(dd bs=1 count=1 2>/dev/null)" != R ]; do :; done
exit 7
"#,
        )?;
        Ok(Self { executable })
    }

    fn program(&self, arguments: &[impl AsRef<OsStr>]) -> io::Result<PaneProgram> {
        let arguments = arguments
            .iter()
            .map(|argument| argument.as_ref().to_owned());
        Ok(PaneProgram::new(&self.executable)?.args(arguments))
    }

    fn recording(&self) -> PathBuf {
        let mut record = self.executable.as_os_str().to_owned();
        record.push(".argv");
        record.into()
    }

    /// Compare the count and the NUL-ended arguments the script wrote, byte for byte.
    fn assert_recorded(&self, arguments: &[impl AsRef<OsStr>]) -> io::Result<()> {
        let mut expected = format!("{}\n", arguments.len()).into_bytes();
        for argument in arguments {
            expected.extend_from_slice(argument.as_ref().as_bytes());
            expected.push(0);
        }
        let recorded = std::fs::read(self.recording())?;
        assert_eq!(
            recorded,
            expected,
            "{:?} is not {:?}",
            String::from_utf8_lossy(&recorded),
            String::from_utf8_lossy(&expected)
        );
        std::fs::remove_file(self.recording())
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.executable);
        let _ = std::fs::remove_file(self.recording());
    }
}

/// A control-mode client that stays attached to a session until it is dropped.
///
/// `if-shell`, `run-shell` and `display-message` do not fail on a target that
/// is gone. With a client attached, the first two read the client's active
/// pane instead.
struct AttachedClient(Child);

impl AttachedClient {
    fn attach(socket: &Path, session: &str) -> io::Result<Self> {
        let tmux = std::env::var_os("LIBTMUX_TEST_TMUX")
            .filter(|configured| !configured.is_empty())
            .unwrap_or_else(|| "tmux".into());
        std::process::Command::new(tmux)
            .arg("-S")
            .arg(socket)
            .args(["-C", "attach-session", "-t", session])
            .env_remove("TMUX")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map(Self)
    }
}

impl Drop for AttachedClient {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The kept lines as text, so a failed comparison shows what the pane held.
fn lines(output: &ProgramOutput) -> Vec<String> {
    let text = |line: &libtmux::TmuxText| line.to_string_lossy().into_owned();
    output.lines().iter().map(text).collect()
}

fn is_sigterm(signal: &libtmux::TmuxText) -> bool {
    // tmux prints the number on Linux and the name where the platform has one.
    signal == "15" || signal.to_string_lossy().eq_ignore_ascii_case("term")
}

/// Leave a test on a daemon older than the program run needs.
///
/// The refusal tests run there instead.
macro_rules! needs_the_program_run {
    ($fixture:expr $(, .$wait:ident)?) => {
        let version = $fixture.server().daemon_version()$(.$wait)??;
        if !version.has_behavior(&since::PROGRAM_OWNED) {
            $fixture.shutdown()$(.$wait)??;
            return Ok(());
        }
    };
}

mod output;
mod pane;
mod record;
mod start;

/// Read every listing in [`LISTINGS`] as tmux prints it.
macro_rules! listed {
    ($server:expr $(, .$wait:ident)?) => {{
        let mut listed = Vec::new();
        for listing in LISTINGS {
            let command = listing[1..]
                .iter()
                .fold(Command::new(listing[0]), |command, argument| command.arg(*argument));
            let result = $server.cmd(command)$(.$wait)??;
            assert!(result.success(), "{listing:?}: {:?}", result.stderr_lossy());
            listed.push(String::from_utf8_lossy(result.stdout()).into_owned());
        }
        listed
    }};
}

macro_rules! runs_to_a_report {
    ($client:ident $(.$wait:ident)?) => {{
        use libtmux::$client::test::{TestServer, scaled};

        let fixture = TestServer::new()$(.$wait)??;
        needs_the_program_run!(fixture $(, .$wait)?);
        let session = fixture.session("owner")$(.$wait)??;
        let within = scaled(Duration::from_secs(10));
        let recorder = Recorder::install(fixture.socket_path(), stringify!($client))?;

        // Each argument reaches the program as written, and so does none at all.
        for arguments in [ARGS, &[][..]] {
            let report = session.run_program(recorder.program(arguments)?, within)$(.$wait)??;
            assert_eq!(report.exit(), &PaneExit::Exited(7), "{arguments:?}");
            assert_eq!(
                lines(report.output()),
                [format!("recorded {}", arguments.len())],
                "{arguments:?}"
            );
            assert!(!report.output().is_truncated());
            recorder.assert_recorded(arguments)?;
        }

        // A tmux format, a tmux command and bytes that are not UTF-8 arrive as written.
        let expanded = fixture.socket_path().with_file_name(concat!(stringify!($client), "-expanded"));
        let raw = [
            OsString::from("#{pane_id}"),
            OsString::from(format!("#(touch {})", expanded.display())),
            OsString::from_vec(b"caf\xe9 \xff\xfe".to_vec()),
            OsString::from("h\u{e9}llo \u{2713} \u{65e5}\u{672c}"),
        ];
        let report = session.run_program(recorder.program(&raw)?, within)$(.$wait)??;
        assert_eq!(report.exit(), &PaneExit::Exited(7));
        recorder.assert_recorded(&raw)?;
        assert!(!expanded.exists(), "tmux ran the command an argument held");

        // Non-ASCII UTF-8 and tabs arrive intact; tmux trims trailing spaces and strips escapes.
        let formatted = PaneProgram::new("sh")?.args([
            "-c",
            "printf 'caf\\303\\251 \\342\\234\\223 \\346\\227\\245\\346\\234\\254\\n'; \
             printf 'a\\tb   \\n'; \
             printf '\\033[31mred\\033[0m\\n'; \
             sleep 0.2",
        ]);
        let report = session.run_program(formatted, within)$(.$wait)??;
        assert_eq!(report.exit(), &PaneExit::Exited(0));
        let printed = lines(report.output());
        assert_eq!(printed[0], "caf\u{e9} \u{2713} \u{65e5}\u{672c}");
        assert_eq!(printed[1], "a\tb");
        assert_eq!(printed[2], "red");

        // A program that has ended before the first read is still reported.
        for (name, status) in [("true", 0), ("false", 1)] {
            let report = session.run_program(PaneProgram::new(name)?, within)$(.$wait)??;
            assert_eq!(report.exit(), &PaneExit::Exited(status), "{name}");
            assert_eq!(lines(report.output()), [""; 0], "{name}");
        }

        // tmux starts the program, so one that cannot start is an exit and not an error.
        for arguments in [&["argument"][..], &[][..]] {
            let missing = PaneProgram::new(fixture.socket_path().with_file_name("missing"))?;
            let report = session.run_program(missing.args(arguments), within)$(.$wait)??;
            assert!(
                matches!(report.exit(), PaneExit::Exited(status) if *status != 0),
                "{arguments:?}: {report:?}"
            );
        }

        // A program that outlasts the wait is reported as running, then removed.
        let sleeper = PaneProgram::new("sleep")?.arg("600");
        let report = session.run_program(sleeper, Duration::from_millis(300))$(.$wait)??;
        assert_eq!(report.exit(), &PaneExit::TimedOut);
        assert_eq!(session.windows()$(.$wait)??.len(), 1);

        drop(recorder);
        fixture.shutdown()$(.$wait)??;
    }};
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_run_program_reports_status_output_and_literal_argv() -> TestResult {
    runs_to_a_report!(blocking);
    Ok(())
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_run_program_reports_status_output_and_literal_argv() -> TestResult {
    runs_to_a_report!(tokio.await);
    Ok(())
}

macro_rules! terminates_with_a_signal {
    ($client:ident $(.$wait:ident $async:ident)?) => {{
        use libtmux::$client::test::{TestServer, scaled};

        let fixture = TestServer::new()$(.$wait)??;
        needs_the_program_run!(fixture $(, .$wait)?);
        let session = fixture.session("owner")$(.$wait)??;
        let within = scaled(Duration::from_secs(10));

        let sleeper = PaneProgram::new("sleep")?.arg("600");
        let (stop, exit, again) = session
            .with_program(sleeper, $($async)? |program| {
                assert_eq!(program.wait(Duration::ZERO)$(.$wait)??, PaneExit::TimedOut);
                let stop = program.terminate()$(.$wait)??;
                let exit = program.wait(within)$(.$wait)??;
                let again = program.terminate()$(.$wait)??;
                Ok((stop, exit, again))
            })
            $(.$wait)??;
        assert_eq!(stop, ProgramStop::Requested);
        let PaneExit::Signalled(signal) = &exit else {
            return Err(format!("the program was not ended by a signal: {exit:?}").into());
        };
        assert!(is_sigterm(signal), "{}", signal.display_lossy());
        assert_eq!(again, ProgramStop::AlreadyEnded);

        fixture.shutdown()$(.$wait)??;
    }};
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_terminate_ends_the_program_and_the_signal_is_reported() -> TestResult {
    terminates_with_a_signal!(blocking);
    Ok(())
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_terminate_ends_the_program_and_the_signal_is_reported() -> TestResult {
    terminates_with_a_signal!(tokio.await async);
    Ok(())
}

macro_rules! removes_only_its_window {
    ($client:ident $(.$wait:ident $async:ident)?) => {{
        use libtmux::$client::test::TestServer;

        let fixture = TestServer::new()$(.$wait)??;
        needs_the_program_run!(fixture $(, .$wait)?);
        let server = fixture.server();
        let keeper = fixture.session("keeper")$(.$wait)??;
        let session = fixture.session("owner")$(.$wait)??;
        let first = session.windows()$(.$wait)??.remove(0);

        let sleeper = PaneProgram::new("sleep")?.arg("600");
        let (pane, windows, active) = session
            .with_program(sleeper, $($async)? |program| {
                let windows = session.windows()$(.$wait)??.len();
                let active = session.active_window()$(.$wait)??.map(|window| window.id().clone());
                Ok((program.pane().id().clone(), windows, active))
            })
            $(.$wait)??;
        assert_eq!(windows, 2, "the program ran in a window of its own");
        assert_eq!(active.as_ref(), Some(first.id()), "the session's window stayed current");

        assert!(server.pane_by_id(&pane)$(.$wait)??.is_none(), "the program's pane is gone");
        let left = session.windows()$(.$wait)??;
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].id(), first.id());
        let sessions = server.sessions()$(.$wait)??;
        assert_eq!(sessions.len(), 2);
        assert!(sessions.iter().any(|found| found.id() == keeper.id()));
        assert_eq!(keeper.windows()$(.$wait)??.len(), 1);

        fixture.shutdown()$(.$wait)??;
    }};
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_cleanup_removes_the_program_window_and_nothing_else() -> TestResult {
    removes_only_its_window!(blocking);
    Ok(())
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_cleanup_removes_the_program_window_and_nothing_else() -> TestResult {
    removes_only_its_window!(tokio.await async);
    Ok(())
}

macro_rules! bounds_its_output {
    ($client:ident $(.$wait:ident $async:ident)?) => {{
        use libtmux::$client::test::{TestServer, scaled};

        let fixture = TestServer::new()$(.$wait)??;
        needs_the_program_run!(fixture $(, .$wait)?);
        let session = fixture.session("owner")$(.$wait)??;
        let within = scaled(Duration::from_secs(10));
        let limits = ProgramOutputLimits::default();

        let printer = PaneProgram::new("sh")?.args(["-c", FIFTY_LINES]);
        let (all, last, small, after) = session
            .with_program(printer, $($async)? |program| {
                let seen = program.pane().wait_for_text("line-50", within)$(.$wait)??;
                assert_eq!(seen, PaneWait::Arrived);
                // tmux before 3.7 looks for unread output only in a piped pane.
                assert!(program.pane().refreshed()$(.$wait)??.is_piped());
                let all = program.output(limits)$(.$wait)??;
                let last = program.output(limits.max_lines(5))$(.$wait)??;
                // Two rows of seven bytes and a newline each.
                let small = program.output(limits.max_bytes(16))$(.$wait)??;
                assert_eq!(program.terminate()$(.$wait)??, ProgramStop::Requested);
                let exit = program.wait(within)$(.$wait)??;
                assert!(matches!(exit, PaneExit::Signalled(_)), "{exit:?}");
                let after = program.output(limits)$(.$wait)??;
                Ok((all, last, small, after))
            })
            $(.$wait)??;

        let expected: Vec<String> = (1..=50).map(|line| format!("line-{line}")).collect();
        assert_eq!(lines(&all), expected);
        assert!(!all.is_truncated());
        assert_eq!(lines(&last), &expected[45..]);
        assert!(last.is_truncated());
        assert_eq!(lines(&small), &expected[48..]);
        assert!(small.is_truncated());
        assert_eq!(lines(&after), expected, "a kept pane holds what the program printed");
        assert!(!after.is_truncated());

        // tmux drops the oldest rows of a full scrollback, and the read says so.
        let short = Command::new("set-option")
            .arg("-t")
            .arg(session.id().to_string())
            .arg("history-limit")
            .arg("10");
        assert!(fixture.server().cmd(short)$(.$wait)??.success());
        let printer = PaneProgram::new("sh")?.args(["-c", FIFTY_LINES]);
        let rest = session
            .with_program(printer, $($async)? |program| {
                let seen = program.pane().wait_for_text("line-50", within)$(.$wait)??;
                assert_eq!(seen, PaneWait::Arrived);
                program.output(limits)$(.$wait)?
            })
            $(.$wait)??;
        assert!(rest.lines().len() < 50, "{:?}", lines(&rest));
        assert_eq!(lines(&rest), expected[50 - rest.lines().len()..]);
        assert!(rest.is_truncated(), "tmux dropped rows, and the output reads as whole");

        // The alternate screen hides what the main one still showed.
        let covers = r"echo hidden; printf '\033[?1049h'; echo shown; exec sleep 600";
        let printer = PaneProgram::new("sh")?.args(["-c", covers]);
        let covered = session
            .with_program(printer, $($async)? |program| {
                let seen = program.pane().wait_for_text("shown", within)$(.$wait)??;
                assert_eq!(seen, PaneWait::Arrived);
                program.output(limits)$(.$wait)?
            })
            $(.$wait)??;
        assert!(!lines(&covered).contains(&"hidden".to_owned()), "{:?}", lines(&covered));
        assert!(covered.is_truncated(), "a hidden row, and the output reads as whole");

        // Text outside ASCII comes back byte for byte.
        let script = r#"printf '%s\n' "$1"; exec sleep 600"#;
        let printer = PaneProgram::new("sh")?.args(["-c", script, "sh", NOT_ASCII]);
        let shown = session
            .with_program(printer, $($async)? |program| {
                let seen = program.pane().wait_for_text("llo", within)$(.$wait)??;
                assert_eq!(seen, PaneWait::Arrived);
                program.output(limits)$(.$wait)?
            })
            $(.$wait)??;
        assert_eq!(shown.lines(), [NOT_ASCII]);

        fixture.shutdown()$(.$wait)??;
    }};
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_output_keeps_the_newest_lines_within_its_limits() -> TestResult {
    bounds_its_output!(blocking);
    Ok(())
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_output_keeps_the_newest_lines_within_its_limits() -> TestResult {
    bounds_its_output!(tokio.await async);
    Ok(())
}

macro_rules! reports_a_removed_pane_as_gone {
    ($client:ident $(.$wait:ident $async:ident)?) => {{
        use libtmux::$client::test::{TestServer, scaled};

        let fixture = TestServer::new()$(.$wait)??;
        needs_the_program_run!(fixture $(, .$wait)?);
        let server = fixture.server();
        let keeper = fixture.session("keeper")$(.$wait)??;
        let session = fixture.session("owner")$(.$wait)??;
        let within = scaled(Duration::from_secs(10));

        // The attached client's active pane runs something a signal would end.
        let mut bystander = keeper.panes()$(.$wait)??.remove(0);
        let idle = PaneProgram::new("sleep")?.arg("600");
        bystander.respawn_program(idle, Respawn::Replacing)$(.$wait)??;
        let running = bystander.refreshed()$(.$wait)??.pid();
        let _client = AttachedClient::attach(fixture.socket_path(), "keeper")?;
        let attached = Instant::now() + within;
        while server.clients()$(.$wait)??.is_empty() {
            assert!(Instant::now() < attached, "the control client did not attach");
            std::thread::sleep(Duration::from_millis(20));
        }

        let sleeper = PaneProgram::new("sleep")?.arg("600");
        let (exit, stop, output) = session
            .with_program(sleeper, $($async)? |program| {
                let remove = Command::new("kill-pane").arg("-t").arg(program.pane().id().to_string());
                assert!(server.cmd(remove)$(.$wait)??.success());
                let exit = program.wait(within)$(.$wait)??;
                let stop = program.terminate()$(.$wait)?;
                let output = program.output(ProgramOutputLimits::default())$(.$wait)?;
                Ok((exit, stop, output))
            })
            $(.$wait)??;
        assert_eq!(exit, PaneExit::Gone);
        let survivor = server.pane_by_id(bystander.id())$(.$wait)??;
        assert!(
            survivor.is_some_and(|pane| !pane.is_dead() && pane.pid() == running),
            "the attached client's pane still runs its program"
        );
        assert_eq!(server.sessions()$(.$wait)??.len(), 2);
        assert!(stop.as_ref().is_err_and(|error| error.is_object_gone()), "{stop:?}");
        assert!(output.as_ref().is_err_and(|error| error.is_object_gone()), "{output:?}");

        fixture.shutdown()$(.$wait)??;
    }};
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_a_removed_program_pane_is_gone_and_no_other_pane_is_touched() -> TestResult {
    reports_a_removed_pane_as_gone!(blocking);
    Ok(())
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_a_removed_program_pane_is_gone_and_no_other_pane_is_touched() -> TestResult {
    reports_a_removed_pane_as_gone!(tokio.await async);
    Ok(())
}

macro_rules! spares_a_process_it_did_not_start {
    ($client:ident $(.$wait:ident $async:ident)?) => {{
        use libtmux::$client::test::TestServer;

        let fixture = TestServer::new()$(.$wait)??;
        needs_the_program_run!(fixture $(, .$wait)?);
        let server = fixture.server();
        let session = fixture.session("owner")$(.$wait)??;

        let sleeper = PaneProgram::new("sleep")?.arg("600");
        let idle = PaneProgram::new("sleep")?.arg("600");
        let (stop, exit, replacement, after) = session
            .with_program(sleeper, $($async)? |program| {
                // Something else puts a process of its own in the program's pane.
                let found = server.pane_by_id(program.pane().id())$(.$wait)??;
                let mut other = found.expect("the program's pane is listed");
                other.respawn_program(idle, Respawn::Replacing)$(.$wait)??;
                let replacement = other.pid();

                let stop = program.terminate()$(.$wait)??;
                // A signal would end the other process well within this.
                let exit = other.wait_for_exit(Duration::from_millis(500))$(.$wait)??;
                let after = other.refreshed()$(.$wait)??;
                Ok((stop, exit, replacement, (after.is_dead(), after.pid())))
            })
            $(.$wait)??;
        assert_eq!(stop, ProgramStop::Unidentified);
        assert_eq!(exit, PaneExit::TimedOut, "the other process was signalled");
        assert_eq!(after, (false, replacement), "the other process still runs");
        assert_eq!(session.windows()$(.$wait)??.len(), 2, "its pane is not the scope's");

        fixture.shutdown()$(.$wait)??;
    }};
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_terminate_spares_a_process_the_scope_did_not_start() -> TestResult {
    spares_a_process_it_did_not_start!(blocking);
    Ok(())
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_terminate_spares_a_process_the_scope_did_not_start() -> TestResult {
    spares_a_process_it_did_not_start!(tokio.await async);
    Ok(())
}

/// Wait until tmux shows that a pane's process has closed the terminal.
///
/// tmux 3.6 calls the pane dead, and 3.8 reports no process for it. 3.7 shows
/// nothing, so there this returns once the process has recorded its ID.
macro_rules! terminal_closed {
    ($client:ident, $pane:expr, $record:expr, $version:expr, $within:expr $(, .$wait:ident)?) => {{
        let hidden = $version.has_behavior(&ReleaseVersion::new(3, 7, ReleaseSuffix::FINAL))
            && !$version.has_behavior(&ReleaseVersion::new(3, 8, ReleaseSuffix::FINAL));
        let limit = Instant::now() + $within;
        loop {
            let pane = $pane.refreshed()$(.$wait)??;
            assert_eq!(pane.snapshot().pane_dead_status().available(), None);
            assert_eq!(pane.snapshot().pane_dead_signal().available(), None);
            let shown = hidden || pane.is_dead() || pane.pid().is_none();
            let recorded = std::fs::read_to_string($record).unwrap_or_default();
            if let (true, Ok(process)) = (shown, recorded.trim().parse::<i32>()) {
                break rustix::process::Pid::from_raw(process).ok_or("no process recorded")?;
            }
            assert!(Instant::now() < limit, "the terminal stayed open: {recorded:?}");
            pause!($client, Duration::from_millis(20));
        }
    }};
}

macro_rules! pause {
    (blocking, $time:expr) => {
        std::thread::sleep($time)
    };
    (tokio, $time:expr) => {
        tokio::time::sleep($time).await
    };
}

macro_rules! stops_a_program_that_closed_its_terminal {
    ($client:ident $(.$wait:ident $async:ident)?) => {{
        use libtmux::$client::test::{TestServer, scaled};

        // Elsewhere nothing but tmux names the process, and tmux 3.8 does not.
        if !cfg!(target_os = "linux") {
            return Ok(());
        }
        let fixture = TestServer::new()$(.$wait)??;
        needs_the_program_run!(fixture $(, .$wait)?);
        let server = fixture.server();
        let version = server.daemon_version()$(.$wait)??;
        let session = fixture.session("owner")$(.$wait)??;
        let within = scaled(Duration::from_secs(10));
        let record = fixture.socket_path().with_file_name(concat!(stringify!($client), "-pid"));
        let closes = || -> io::Result<PaneProgram> {
            let program = PaneProgram::new("sh")?.args(["-c", CLOSES_ITS_TERMINAL, "sh"]);
            Ok(program.arg(&record))
        };

        let (stop, exit, again) = session
            .try_with_program(closes()?, $($async)? |program| {
                terminal_closed!($client, program.pane(), &record, version, within $(, .$wait)?);
                let stop = program.terminate()$(.$wait)??;
                let exit = program.wait(within)$(.$wait)??;
                Ok::<_, Box<dyn std::error::Error>>((stop, exit, program.terminate()$(.$wait)??))
            })
            $(.$wait)??;
        assert_eq!(stop, ProgramStop::Requested);
        assert!(matches!(&exit, PaneExit::Signalled(signal) if is_sigterm(signal)), "{exit:?}");
        assert_eq!(again, ProgramStop::AlreadyEnded);
        std::fs::remove_file(&record)?;

        // The process something else put in the pane closes its terminal, and is left alone.
        let sleeper = PaneProgram::new("sleep")?.arg("600");
        let theirs = closes()?;
        let (stop, spared) = session
            .try_with_program(sleeper, $($async)? |program| {
                let found = server.pane_by_id(program.pane().id())$(.$wait)??;
                let mut other = found.ok_or("the program's pane is not listed")?;
                other.respawn_program(theirs, Respawn::Replacing)$(.$wait)??;
                let process =
                    terminal_closed!($client, other, &record, version, within $(, .$wait)?);
                let stop = program.terminate()$(.$wait)??;
                pause!($client, Duration::from_millis(200));
                let spared = other.refreshed()$(.$wait)??;
                let spared = spared.snapshot().pane_dead_signal().available().is_none();
                if spared {
                    // Nothing else ends it: it ignores the hangup.
                    rustix::process::kill_process(process, rustix::process::Signal::TERM)?;
                }
                Ok::<_, Box<dyn std::error::Error>>((stop, spared))
            })
            $(.$wait)??;
        assert_eq!(stop, ProgramStop::Unidentified);
        assert!(spared, "terminate signalled a process the scope did not start");
        std::fs::remove_file(&record)?;

        fixture.shutdown()$(.$wait)??;
    }};
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_terminate_reaches_a_program_that_closed_its_terminal() -> TestResult {
    stops_a_program_that_closed_its_terminal!(blocking);
    Ok(())
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_terminate_reaches_a_program_that_closed_its_terminal() -> TestResult {
    stops_a_program_that_closed_its_terminal!(tokio.await async);
    Ok(())
}

macro_rules! reports_an_exit_that_leaves_a_process {
    ($client:ident $(.$wait:ident)?) => {{
        use libtmux::$client::test::{TestServer, scaled};

        let fixture = TestServer::new()$(.$wait)??;
        needs_the_program_run!(fixture $(, .$wait)?);
        let session = fixture.session("owner")$(.$wait)??;
        let record = fixture.socket_path().with_file_name(concat!(stringify!($client), "-left"));

        let program = PaneProgram::new("sh")?.args(["-c", LEAVES_A_PROCESS, "sh"]);
        let within = scaled(Duration::from_secs(10));
        let report = session.run_program(program.arg(&record), within)$(.$wait)??;
        assert_eq!(report.exit(), &PaneExit::Exited(7));

        // The signal is delivered, so the process was running when the exit was reported.
        let left = std::fs::read_to_string(&record)?.trim().parse()?;
        let left = rustix::process::Pid::from_raw(left).ok_or("no process recorded")?;
        rustix::process::kill_process(left, rustix::process::Signal::TERM)?;
        std::fs::remove_file(&record)?;

        fixture.shutdown()$(.$wait)??;
    }};
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_an_exit_is_reported_while_a_process_it_left_runs() -> TestResult {
    reports_an_exit_that_leaves_a_process!(blocking);
    Ok(())
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_an_exit_is_reported_while_a_process_it_left_runs() -> TestResult {
    reports_an_exit_that_leaves_a_process!(tokio.await);
    Ok(())
}

macro_rules! reads_an_ended_pane_as_ended {
    ($client:ident $(.$wait:ident $async:ident)?) => {{
        use libtmux::$client::test::{TestServer, scaled};

        let fixture = TestServer::new()$(.$wait)??;
        needs_the_program_run!(fixture $(, .$wait)?);
        let session = fixture.session("owner")$(.$wait)??;
        let within = scaled(Duration::from_secs(10));

        // tmux 3.8 reports no process for an exited pane, and 3.6 the old one.
        let quick = PaneProgram::new("sh")?.args(["-c", "exit 7"]);
        let (exit, stop) = session
            .with_program(quick, $($async)? |program| {
                let exit = program.wait(within)$(.$wait)??;
                Ok((exit, program.terminate()$(.$wait)??))
            })
            $(.$wait)??;
        assert_eq!(exit, PaneExit::Exited(7));
        assert_eq!(stop, ProgramStop::AlreadyEnded);

        fixture.shutdown()$(.$wait)??;
    }};
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_terminate_reads_an_ended_pane_as_ended() -> TestResult {
    reads_an_ended_pane_as_ended!(blocking);
    Ok(())
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_terminate_reads_an_ended_pane_as_ended() -> TestResult {
    reads_an_ended_pane_as_ended!(tokio.await async);
    Ok(())
}

macro_rules! reports_a_program_that_keeps_printing {
    ($client:ident $(.$wait:ident $async:ident)?) => {{
        use libtmux::$client::Error;
        use libtmux::$client::test::{TestServer, scaled};

        let fixture = TestServer::new()$(.$wait)??;
        needs_the_program_run!(fixture $(, .$wait)?);
        let server = fixture.server();
        let session = fixture.session("owner")$(.$wait)??;
        let within = scaled(Duration::from_secs(10));
        // The scrollback keeps growing for as long as the test reads it.
        let roomy = Command::new("set-option")
            .arg("-t")
            .arg(session.id().to_string())
            .arg("history-limit")
            .arg("500000");
        assert!(server.cmd(roomy)$(.$wait)??.success());

        // The wait ends first, and the report comes back with what the screen showed.
        let printer = PaneProgram::new("sh")?.args(["-c", KEEPS_PRINTING]);
        let report = session.run_program(printer, Duration::from_millis(300))$(.$wait)??;
        assert_eq!(report.exit(), &PaneExit::TimedOut);
        let shown = lines(report.output());
        assert!(shown.iter().any(|line| line.starts_with("tick ")), "{shown:?}");
        assert!(report.output().is_truncated());
        assert_eq!(session.windows()$(.$wait)??.len(), 1);

        // A read of the scrollback is tried three times, with a pause before each retry.
        let printer = PaneProgram::new("sh")?.args(["-c", KEEPS_PRINTING]);
        let refused = session
            .with_program(printer, $($async)? |program| {
                let seen = program.pane().wait_for_text("tick ", within)$(.$wait)??;
                assert_eq!(seen, PaneWait::Arrived);
                // A printer that stalls under load lets a read through, so a few are made.
                let mut refused = None;
                for _ in 0..5 {
                    let started = Instant::now();
                    match program.output(ProgramOutputLimits::default())$(.$wait)? {
                        Err(Error::CaptureRangeChanged) => {
                            refused = Some(started.elapsed());
                            break;
                        }
                        read => read.map(drop)?,
                    }
                }
                Ok(refused)
            })
            $(.$wait)??;
        if let Some(took) = refused {
            assert!(took >= Duration::from_millis(240), "three reads took {took:?}");
        }

        fixture.shutdown()$(.$wait)??;
    }};
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_a_program_that_keeps_printing_is_still_reported() -> TestResult {
    reports_a_program_that_keeps_printing!(blocking);
    Ok(())
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_a_program_that_keeps_printing_is_still_reported() -> TestResult {
    reports_a_program_that_keeps_printing!(tokio.await async);
    Ok(())
}

macro_rules! refuses_an_older_daemon {
    ($client:ident $(.$wait:ident $async:ident)?) => {{
        use libtmux::$client::test::{TestServer, scaled};
        use libtmux::$client::{Error, ScopeError};

        let fixture = TestServer::new()$(.$wait)??;
        let server = fixture.server();
        let version = server.daemon_version()$(.$wait)??;
        if version.has_behavior(&since::PROGRAM_OWNED) {
            // This daemon runs the program, which the other tests cover.
            fixture.shutdown()$(.$wait)??;
            return Ok(());
        }
        let keeper = fixture.session("keeper")$(.$wait)??;
        let session = fixture.session("owner")$(.$wait)??;
        let within = scaled(Duration::from_secs(10));
        let ran = fixture.socket_path().with_file_name(concat!(stringify!($client), " ran"));
        let before = listed!(server $(, .$wait)?);

        let report = session.run_program(PaneProgram::new("touch")?.arg(&ran), within)$(.$wait)?;
        let lent = session
            .with_program(PaneProgram::new("touch")?.arg(&ran), $($async)? |_program| Ok(()))
            $(.$wait)?;
        let tried = session
            .try_with_program(
                PaneProgram::new("touch")?.arg(&ran),
                $($async)? |_program| Ok::<(), String>(()),
            )
            $(.$wait)?;
        let refusals = [
            ("run_program", report.err()),
            ("with_program", lent.err()),
            ("try_with_program", match tried {
                Err(ScopeError::Creation(error)) => Some(error),
                _ => None,
            }),
        ];
        for (entry, refusal) in refusals {
            let refusal = refusal.ok_or_else(|| format!("{entry} ran on tmux {version}"))?;
            assert!(
                matches!(refusal, Error::UnsupportedCapability { .. }),
                "{entry}: {refusal:?}"
            );
            assert_eq!(
                refusal.to_string(),
                format!("program-owned needs tmux 3.6 or newer, and this is {version}"),
                "{entry}"
            );
        }

        assert_eq!(listed!(server $(, .$wait)?), before, "tmux lists what it listed before");
        assert!(!ran.exists(), "the program never started");
        let sessions = server.sessions()$(.$wait)??;
        assert_eq!(sessions.len(), 2);
        assert!(sessions.iter().any(|found| found.id() == keeper.id()));

        fixture.shutdown()$(.$wait)??;
    }};
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_a_daemon_older_than_3_6_is_refused_and_keeps_what_it_had() -> TestResult {
    refuses_an_older_daemon!(blocking);
    Ok(())
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_a_daemon_older_than_3_6_is_refused_and_keeps_what_it_had() -> TestResult {
    refuses_an_older_daemon!(tokio.await async);
    Ok(())
}

#[cfg(feature = "control-mode")]
macro_rules! runs_over_control_mode {
    ($client:ident $(.$wait:ident)?) => {{
        use libtmux::$client::control::ControlMode;
        use libtmux::$client::test::{TestServer, scaled};

        let fixture = TestServer::new()$(.$wait)??;
        needs_the_program_run!(fixture $(, .$wait)?);
        if !fixture.server().daemon_version()$(.$wait)??.managed_control_eligible(true) {
            return Ok(fixture.shutdown()$(.$wait)??);
        }
        let session = fixture.session("owner")$(.$wait)??;
        let control = ControlMode::attach(fixture.server(), session.id())$(.$wait)??;
        let (sender, events) = control.split();
        let routed = fixture.server().over_control_mode(&sender)$(.$wait)??;
        let owner = routed.session_by_id(session.id())$(.$wait)??.ok_or("no session")?;
        let program = PaneProgram::new("sh")?.args(["-c", "echo via-control; sleep 0.2; exit 7"]);
        let report = owner.run_program(program, scaled(Duration::from_secs(10)))$(.$wait)??;
        assert_eq!(report.exit(), &PaneExit::Exited(7));
        assert_eq!(lines(report.output()), ["via-control"]);
        assert_eq!(owner.windows()$(.$wait)??.len(), 1);
        events.shutdown()$(.$wait)??;
        fixture.shutdown()$(.$wait)??;
    }};
}

#[cfg(all(feature = "blocking", feature = "control-mode"))]
#[test]
fn blocking_run_program_over_control_mode() -> TestResult {
    runs_over_control_mode!(blocking);
    Ok(())
}

#[cfg(all(feature = "tokio", feature = "control-mode"))]
#[tokio::test]
async fn tokio_run_program_over_control_mode() -> TestResult {
    runs_over_control_mode!(tokio.await);
    Ok(())
}
