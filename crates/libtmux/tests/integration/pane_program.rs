//! Exact child argv through the typed creation and restart requests.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

#[cfg(feature = "blocking")]
use libtmux::blocking::test::{install_executable, scaled};
#[cfg(all(not(feature = "blocking"), feature = "tokio"))]
use libtmux::tokio::test::{install_executable, scaled};
use libtmux::{NewSession, NewWindow, PaneProgram, SplitDirection, SplitPane};

type TestResult = Result<(), Box<dyn std::error::Error>>;

const ARGS: &[&str] = &[
    "",
    "two words",
    "#{pane_id}",
    "$HOME",
    "~/literal",
    "-d",
    "tail\\;",
];

struct Probe {
    executable: PathBuf,
    ready: String,
    arguments: Vec<OsString>,
}

impl Probe {
    fn install(socket: &Path, label: &str, arguments: &[&str]) -> io::Result<Self> {
        let executable = socket.with_file_name(format!("{label} #{{pane_id}} '$HOME=;"));
        let probe = Self {
            executable,
            ready: format!("child recorded argv {label}"),
            arguments: arguments.iter().map(OsString::from).collect(),
        };
        install_executable(
            &probe.executable,
            r#"#!/bin/sh
printf '%s\000' "$0" "$@" > "$0.argv" || exit 1
name=${0##*/}
printf 'child recorded argv %s\n' "${name%% *}"
IFS= read -r acknowledgement
"#,
        )?;
        Ok(probe)
    }

    fn program(&self) -> io::Result<PaneProgram> {
        Ok(PaneProgram::new(&self.executable)?.args(&self.arguments))
    }

    fn recording(&self) -> PathBuf {
        let mut record = self.executable.as_os_str().to_owned();
        record.push(".argv");
        record.into()
    }

    #[cfg(feature = "blocking")]
    fn check_blocking(&self, pane: &libtmux::blocking::Pane) -> TestResult {
        let outcome = pane.wait_for_text(&self.ready, timeout())?;
        assert_eq!(outcome, libtmux::blocking::PaneWait::Arrived);
        Ok(self.assert_argv()?)
    }

    #[cfg(feature = "tokio")]
    async fn check_tokio(&self, pane: &libtmux::tokio::Pane) -> TestResult {
        let outcome = pane.wait_for_text(&self.ready, timeout()).await?;
        assert_eq!(outcome, libtmux::tokio::PaneWait::Arrived);
        Ok(self.assert_argv()?)
    }

    fn assert_argv(&self) -> io::Result<()> {
        let mut expected = Vec::new();
        for word in std::iter::once(self.executable.as_os_str())
            .chain(self.arguments.iter().map(OsString::as_os_str))
        {
            expected.extend_from_slice(word.as_encoded_bytes());
            expected.push(0);
        }
        assert_eq!(
            std::fs::read(self.recording())?,
            expected,
            "{}",
            self.executable.display()
        );
        Ok(())
    }
}

impl Drop for Probe {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.executable);
        let _ = std::fs::remove_file(self.recording());
    }
}

macro_rules! exact_session_program {
    ($client:ident, $check:ident $(.$wait:ident)?) => {{
        use std::os::unix::ffi::OsStringExt as _;

        let guard = libtmux::$client::test::TestServer::new()$(.$wait)??;
        let mut probe = Probe::install(guard.socket_path(), "exact", ARGS)?;
        let mut bytes = vec![b'x'; 4096];
        bytes.extend_from_slice(b"line\n$HOME \"\xff;");
        probe.arguments.extend([
            OsString::from("%if"),
            OsString::new(),
            OsString::from_vec(bytes),
        ]);
        let request = NewSession::new("exact").program(probe.program()?);
        let server = guard.server();
        let outcome = server.find_or_create_session(request)$(.$wait)??;
        let libtmux::SessionOutcome::Created(receipt) = outcome else {
            return Err("missing creation receipt".into());
        };
        let pane = server.pane_by_key(receipt.pane())$(.$wait)??.ok_or("missing pane")?;
        probe.$check(&pane)$(.$wait)??;
        drop(probe);
        guard.shutdown()$(.$wait)??;
    }};
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_find_or_create_preserves_child_argv() -> TestResult {
    exact_session_program!(blocking, check_blocking);
    Ok(())
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_find_or_create_preserves_child_argv() -> TestResult {
    exact_session_program!(tokio, check_tokio.await);
    Ok(())
}

/// Prints four variables that a shell would drop or set itself, then waits.
///
/// Not a shell script, because those variables would not reach it.
const READS_NAMES: &str = r#"#!/usr/bin/awk -f
BEGIN {
    print "got " ENVIRON["spring.profiles.active"] ENVIRON["1A"] ENVIRON["a-b"] ENVIRON["PPID"]
    getline
}
"#;

macro_rules! one_word_program_gets_every_variable {
    ($client:ident $(.$wait:ident)?) => {{
        use libtmux::$client::{PaneWait, test::TestServer};

        let guard = TestServer::new()$(.$wait)??;
        let session = guard.session("names")$(.$wait)??;
        for (name, value) in [("spring.profiles.active", "a"), ("1A", "b"), ("a-b", "c"), ("PPID", "d")] {
            let set = libtmux::Command::new("set-environment").arg("-g").arg(name).arg(value);
            assert!(guard.server().cmd(set)$(.$wait)??.success(), "{name}");
        }
        // `env` would take the second for a variable.
        for name in ["reads names", "reads=names"] {
            let executable = guard.socket_path().with_file_name(name);
            let source = executable.with_extension("awk");
            std::fs::write(&source, READS_NAMES)?;
            // Written by another process, so that no test forks while it is open for writing.
            let install = std::process::Command::new("install").args(["-m", "755"]).arg(&source).arg(&executable).status()?;
            assert!(install.success(), "{install}");
            std::fs::remove_file(source)?;
            let request = NewWindow::new("names").program(PaneProgram::new(&executable)?);
            let window = session.new_window(request)$(.$wait)??;
            let pane = window.panes()$(.$wait)??.remove(0);
            let outcome = pane.wait_for_text("got abcd", timeout())$(.$wait)??;
            assert_eq!(outcome, PaneWait::Arrived, "{name}");
            std::fs::remove_file(executable)?;
        }
        guard.shutdown()$(.$wait)??;
    }};
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_a_program_without_arguments_gets_every_variable() -> TestResult {
    one_word_program_gets_every_variable!(blocking);
    Ok(())
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_a_program_without_arguments_gets_every_variable() -> TestResult {
    one_word_program_gets_every_variable!(tokio.await);
    Ok(())
}

fn timeout() -> Duration {
    scaled(Duration::from_secs(5))
}

macro_rules! stop_running_pipe {
    ($client:ident $(.$wait:ident)?) => {{
        let fixture = libtmux::$client::test::TestServer::new()$(.$wait)??;
        let session = fixture.session("pipe")$(.$wait)??;
        let mut pane = session.panes()$(.$wait)??.remove(0);

        pane.pipe(Some(String::from("cat >/dev/null")))$(.$wait)??;
        assert!(pane.refresh()$(.$wait)??.is_piped());
        pane.stop_pipe()$(.$wait)??;
        assert!(!pane.refresh()$(.$wait)??.is_piped());

        pane.pipe(Some("cat >/dev/null"))$(.$wait)??;
        assert!(pane.refresh()$(.$wait)??.is_piped());
        pane.pipe(None::<&str>)$(.$wait)??;
        assert!(!pane.refresh()$(.$wait)??.is_piped());
        fixture.shutdown()$(.$wait)??;
        Ok(())
    }};
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_stops_a_running_pipe() -> TestResult {
    stop_running_pipe!(blocking)
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_stops_a_running_pipe() -> TestResult {
    stop_running_pipe!(tokio.await)
}

macro_rules! check_respawn_diagnostics {
    ($client:ident $(.$wait:ident)?) => {{
        use libtmux::$client::{Respawn, test::TestServer};

        let guard = TestServer::new()$(.$wait)?.unwrap();
        let session = guard.session("respawn-diagnostics")$(.$wait)?.unwrap();
        let mut pane = session.panes()$(.$wait)?.unwrap().remove(0);
        let mut window = session.windows()$(.$wait)?.unwrap().remove(0);
        guard.server().shutdown()$(.$wait)?.unwrap();

        let marker = "caller-supplied-respawn-input";
        for error in [
            pane.respawn(Some(marker), Respawn::OnlyIfDead)$(.$wait)?.unwrap_err(),
            window.respawn(Some(marker), Respawn::OnlyIfDead)$(.$wait)?.unwrap_err(),
            pane.respawn_program(PaneProgram::new(marker)?, Respawn::OnlyIfDead)$(.$wait)?.unwrap_err(),
            window.respawn_program(PaneProgram::new(marker)?, Respawn::OnlyIfDead)$(.$wait)?.unwrap_err(),
        ] {
            let display = error.to_string();
            let debug = format!("{error:?}");
            assert!(display.contains("respawn-"), "{display}");
            assert!(display.contains("<redacted>"), "{display}");
            assert!(!display.contains(marker), "{display}");
            assert!(!debug.contains(marker), "{debug}");
        }
        guard.shutdown()$(.$wait)?.unwrap();
    }}
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_respawn_diagnostics_withhold_commands() -> TestResult {
    check_respawn_diagnostics!(blocking);
    Ok(())
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_respawn_diagnostics_withhold_commands() -> TestResult {
    check_respawn_diagnostics!(tokio.await);
    Ok(())
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_creation_and_respawn_deliver_exact_argv() -> TestResult {
    use libtmux::blocking::{Respawn, test::TestServer};

    let guard = TestServer::new()?;
    for (label, arguments) in [("with-args", ARGS), ("executable-only", &[][..])] {
        let probe =
            |entry| Probe::install(guard.socket_path(), &format!("{label}-{entry}"), arguments);

        let first = probe("session")?;
        let session = guard.session(NewSession::new(label).program(first.program()?))?;
        let pane = session.panes()?.remove(0);
        first.check_blocking(&pane)?;

        let second = probe("window")?;
        let mut window = session.new_window(NewWindow::new("window").program(second.program()?))?;
        let pane = window.panes()?.remove(0);
        second.check_blocking(&pane)?;

        let third = probe("split")?;
        let mut pane =
            window.split(SplitPane::new(SplitDirection::Below).program(third.program()?))?;
        third.check_blocking(&pane)?;

        let restart_pane = probe("respawn-pane")?;
        pane.respawn_program(restart_pane.program()?, Respawn::Replacing)?;
        restart_pane.check_blocking(&pane)?;

        let restart_window = probe("respawn-window")?;
        window.respawn_program(restart_window.program()?, Respawn::Replacing)?;
        let pane = window.panes()?.remove(0);
        restart_window.check_blocking(&pane)?;
    }
    guard.shutdown()?;
    Ok(())
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_creation_and_respawn_deliver_exact_argv() -> TestResult {
    use libtmux::tokio::{Respawn, test::TestServer};

    let guard = TestServer::new().await?;
    for (label, arguments) in [("with-args", ARGS), ("executable-only", &[][..])] {
        let probe =
            |entry| Probe::install(guard.socket_path(), &format!("{label}-{entry}"), arguments);

        let first = probe("session")?;
        let session = guard
            .session(NewSession::new(label).program(first.program()?))
            .await?;
        let pane = session.panes().await?.remove(0);
        first.check_tokio(&pane).await?;

        let second = probe("window")?;
        let mut window = session
            .new_window(NewWindow::new("window").program(second.program()?))
            .await?;
        let pane = window.panes().await?.remove(0);
        second.check_tokio(&pane).await?;

        let third = probe("split")?;
        let mut pane = window
            .split(SplitPane::new(SplitDirection::Below).program(third.program()?))
            .await?;
        third.check_tokio(&pane).await?;

        let restart_pane = probe("respawn-pane")?;
        pane.respawn_program(restart_pane.program()?, Respawn::Replacing)
            .await?;
        restart_pane.check_tokio(&pane).await?;

        let restart_window = probe("respawn-window")?;
        window
            .respawn_program(restart_window.program()?, Respawn::Replacing)
            .await?;
        let pane = window.panes().await?.remove(0);
        restart_window.check_tokio(&pane).await?;
    }
    guard.shutdown().await?;
    Ok(())
}

#[cfg(feature = "plan")]
fn creation_plan(socket: &Path, name: &str) -> io::Result<(libtmux::plan::Plan, [Probe; 3])> {
    use libtmux::plan::{NewWindow, Plan, SplitWindow};

    let first = Probe::install(socket, &format!("{name}-session"), ARGS)?;
    let second = Probe::install(socket, &format!("{name}-window"), &[])?;
    let third = Probe::install(socket, &format!("{name}-split"), ARGS)?;
    let mut plan = Plan::new();
    let session = plan.add(NewSession::new(name).program(first.program()?));
    let window = plan.add(NewWindow::new(session).program(second.program()?));
    plan.add(SplitWindow::new(window).program(third.program()?));
    Ok((plan, [first, second, third]))
}

#[cfg(feature = "plan")]
fn created_pane(report: &libtmux::plan::OperationReport) -> Option<libtmux::PaneId> {
    use libtmux::plan::OperationValue;

    let key = match report.value()? {
        OperationValue::CreatedSession(receipt) => receipt.pane(),
        OperationValue::CreatedWindow(receipt) => receipt.pane(),
        OperationValue::CreatedPane(receipt) => receipt.pane(),
        _ => return None,
    };
    Some(key.id())
}

#[cfg(all(feature = "blocking", feature = "plan"))]
#[test]
fn blocking_plan_delivers_literal_argv() -> TestResult {
    use libtmux::blocking::test::TestServer;
    use libtmux::plan::Planner;

    let guard = TestServer::new()?;
    let server = guard.server();
    let (plan, probes) = creation_plan(guard.socket_path(), "blocking-plan")?;
    let result = server.run_plan(&plan, Planner::Sequential)?;
    assert!(result.is_complete(), "{result:?}");
    assert_eq!(result.operations().len(), probes.len());
    for (report, probe) in result.operations().iter().zip(probes) {
        let id = created_pane(report).ok_or("plan did not return a pane")?;
        let pane = server.pane_by_id(&id)?.ok_or("plan pane disappeared")?;
        probe.check_blocking(&pane)?;
    }
    guard.shutdown()?;
    Ok(())
}

#[cfg(all(feature = "tokio", feature = "plan"))]
#[tokio::test]
async fn tokio_plan_delivers_literal_argv() -> TestResult {
    use libtmux::plan::Planner;
    use libtmux::tokio::test::TestServer;

    let guard = TestServer::new().await?;
    let server = guard.server();
    let (plan, probes) = creation_plan(guard.socket_path(), "tokio-plan")?;
    let result = server.run_plan(&plan, Planner::Sequential).await?;
    assert!(result.is_complete(), "{result:?}");
    assert_eq!(result.operations().len(), probes.len());
    for (report, probe) in result.operations().iter().zip(probes) {
        let id = created_pane(report).ok_or("plan did not return a pane")?;
        let pane = server
            .pane_by_id(&id)
            .await?
            .ok_or("plan pane disappeared")?;
        probe.check_tokio(&pane).await?;
    }

    #[cfg(feature = "control-mode")]
    if server
        .daemon_version()
        .await?
        .managed_control_eligible(true)
    {
        use libtmux::tokio::control::ControlMode;

        let anchor = guard.session("control-anchor").await?;
        let (sender, events) = ControlMode::attach(server, anchor.id()).await?.split();
        let (plan, probes) = creation_plan(guard.socket_path(), "control-plan")?;
        let result = sender.run_plan(&plan).await?;
        assert!(result.is_complete(), "{result:?}");
        assert_eq!(result.operations().len(), probes.len());
        for (report, probe) in result.operations().iter().zip(probes) {
            let id = created_pane(report).ok_or("plan did not return a pane")?;
            let pane = server
                .pane_by_id(&id)
                .await?
                .ok_or("plan pane disappeared")?;
            probe.check_tokio(&pane).await?;
        }
        events.shutdown().await?;
    }
    guard.shutdown().await?;
    Ok(())
}
