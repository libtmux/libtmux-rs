//! Both native clients read a pane's exit evidence within one deadline.

use std::path::Path;
use std::time::{Duration, Instant};

use libtmux::{
    Command, ErrorKind, NewSession, PaneExit, PaneWait, ReleaseSuffix, ReleaseVersion, Respawn,
};
use rustix::process::{Pid, test_kill_process};

type TestResult = Result<(), Box<dyn std::error::Error>>;

macro_rules! wait_exit_nudged {
    ($pane:expr, $server:expr, $within:expr, $prompt:expr $(, .$wait:ident)?) => {{
        let outcome = $pane.wait_for_exit($within)$(.$wait)??;
        if outcome == PaneExit::TimedOut && !$prompt {
            let alive = format!("{}:0", $pane.id());
            let still_running = match $pane.format("#{pane_id}:#{pane_dead}")$(.$wait)? {
                Ok(observed) => observed.as_bytes() == alive.as_bytes(),
                Err(error) if error.is_object_gone() => false,
                Err(error) => return Err(error.into()),
            };
            if !still_running {
                // Older libutempter builds can swallow SIGCHLD until another server child exits.
                let _ = $server.cmd(Command::new("run-shell").arg("true"))$(.$wait)??;
                $pane.wait_for_exit($within)$(.$wait)??
            } else {
                outcome
            }
        } else {
            outcome
        }
    }};
}

macro_rules! exit_evidence {
    ($client:ident $(.$wait:ident)?) => {{
        use libtmux::$client::test::{TestServer, scaled};

        const PROMPT_UTEMPTER_REAP: ReleaseVersion = ReleaseVersion::new(3, 6, ReleaseSuffix::FINAL);

        let fixture = TestServer::new()$(.$wait)??;
        let version = fixture.server().daemon_version()$(.$wait)??;
        let has_prompt_utempter_reap = version.has_behavior(&PROMPT_UTEMPTER_REAP);
        let keeper_session = fixture.session("keeper")$(.$wait)??;
        let request = NewSession::new("report").command("printf 'ready\\n'; read -r line; exit 37");
        let session = fixture.session(request)$(.$wait)??;
        let mut pane = session.panes()$(.$wait)??.remove(0);
        let within = scaled(Duration::from_secs(5));
        pane.set_option("remain-on-exit", "on")$(.$wait)??;
        assert_eq!(pane.wait_for_text("ready", within)$(.$wait)??, PaneWait::Arrived);
        fixture.server().set_hook("after-list-panes", "set-option -g @polled yes")$(.$wait)??;
        assert_eq!(pane.wait_for_exit(Duration::ZERO)$(.$wait)??, PaneExit::TimedOut);
        pane.send_line("finish")$(.$wait)??;
        assert_eq!(
            wait_exit_nudged!(pane, fixture.server(), within, has_prompt_utempter_reap $(, .$wait)?),
            PaneExit::Exited(37)
        );
        assert_eq!(pane.wait_for_exit(Duration::ZERO)$(.$wait)??, PaneExit::Exited(37));
        assert!(!pane.is_dead(), "the wait must leave the held snapshot alone");

        let hook_ran = || libtmux::Command::new("show-options").arg("-gqv").arg("@polled");
        assert!(fixture.server().cmd(hook_ran())$(.$wait)??.stdout().is_empty());
        let previous = pane.refreshed()$(.$wait)??;
        assert!(previous.is_dead());
        assert_eq!(fixture.server().cmd(hook_ran())$(.$wait)??.stdout(), b"yes\n");
        fixture.server().unset_hook("after-list-panes")$(.$wait)??;

        #[cfg(feature = "control-mode")]
        if fixture.server().daemon_version()$(.$wait)??.managed_control_eligible(true) {
            let control = libtmux::$client::control::ControlMode::attach(fixture.server(), session.id())$(.$wait)??;
            let (sender, events) = control.split();
            let routed = fixture.server().over_control_mode(&sender)$(.$wait)??;
            let observed = routed.pane_by_id(pane.id())$(.$wait)??.ok_or("missing retained pane")?;
            assert_eq!(observed.wait_for_exit(within)$(.$wait)??, PaneExit::Exited(37));
            events.shutdown()$(.$wait)??;
        }

        pane.respawn(Some("exec cat"), Respawn::OnlyIfDead)$(.$wait)??;
        assert_eq!(previous.wait_for_exit(Duration::ZERO)$(.$wait)??, PaneExit::TimedOut);
        for (command, code) in [("exit 0", 0), ("sh -c 'kill -TERM $$'; exit $?", 143)] {
            pane.respawn(Some(command), Respawn::Replacing)$(.$wait)??;
            assert_eq!(
                wait_exit_nudged!(previous, fixture.server(), within, has_prompt_utempter_reap $(, .$wait)?),
                PaneExit::Exited(code),
                "{command}"
            );
        }
        for command in ["kill -TERM $$", "kill -KILL $$"] {
            pane.respawn(Some(command), Respawn::Replacing)$(.$wait)??;
            let exit = wait_exit_nudged!(previous, fixture.server(), within, has_prompt_utempter_reap $(, .$wait)?);
            let signal = pane.format("#{pane_dead_signal}")$(.$wait)??;
            assert!(!signal.as_bytes().is_empty(), "{command}");
            assert_eq!(exit, PaneExit::Signalled(signal), "{command}");
            assert!(!pane.capture()$(.$wait)??.is_empty());
        }

        pane.respawn(Some("printf 'running\\n'; read -r line; exit 41"), Respawn::OnlyIfDead)$(.$wait)??;
        pane.set_option("remain-on-exit", "off")$(.$wait)??;
        assert_eq!(pane.wait_for_text("running", within)$(.$wait)??, PaneWait::Arrived);
        pane.send_line("finish")$(.$wait)??;
        assert_eq!(
            wait_exit_nudged!(previous, fixture.server(), within, has_prompt_utempter_reap $(, .$wait)?),
            PaneExit::Gone
        );
        let client = libtmux::$client::Server::builder().socket_path(fixture.socket_path()).build()?;
        let keeper = client.pane_by_id(keeper_session.panes()$(.$wait)??[0].id())$(.$wait)??.ok_or("missing keeper")?;
        fixture.shutdown()$(.$wait)??;
        let error = keeper.wait_for_exit(within)$(.$wait)?.unwrap_err();
        assert_eq!(error.kind(), ErrorKind::ServerGone, "{error:?}");
        client.shutdown()$(.$wait)??;
    }};
}

#[cfg(feature = "blocking")]
#[test]
fn real_tmux_compat_blocking_wait_for_exit_reads_the_current_pane() -> TestResult {
    exit_evidence!(blocking);
    Ok(())
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn real_tmux_compat_tokio_wait_for_exit_reads_the_current_pane() -> TestResult {
    exit_evidence!(tokio.await);
    Ok(())
}

const CLIENT: &str = r#"#!/bin/sh
set -eu
if test -f "$0.armed"; then
    if test -f "$0.live"; then
        rm "$0.live"
        sleep 1
        exec "${LIBTMUX_TEST_TMUX:-tmux}" "$@"
    fi
    printf '%s\n' "$$" > "$0.tmp"
    mv "$0.tmp" "$0.pid"
    exec sleep 60
fi
exec "${LIBTMUX_TEST_TMUX:-tmux}" "$@"
"#;

macro_rules! stalled_client {
    ($timeout:expr, $client:ident $(.$wait:ident)?) => {{
        use libtmux::$client::{Server, test::{TestServer, install_executable}};

        let fixture = TestServer::new()$(.$wait)??;
        let session = fixture.session("retained")$(.$wait)??;
        let id = session.panes()$(.$wait)??.remove(0).id().clone();
        let dir = tempfile::tempdir_in(fixture.socket_path().parent().ok_or("missing root")?)?;
        let client = dir.path().join("client");
        install_executable(&client, CLIENT)?;
        let server = Server::builder().socket_path(fixture.socket_path())
            .tmux_executable(&client).default_timeout($timeout).build()?;
        let pane = server.pane_by_id(&id)$(.$wait)??.ok_or("missing pane")?;
        std::fs::write(client.with_extension("armed"), "")?;
        (fixture, dir, server, client.with_extension("pid"), pane)
    }};
}

fn read_pid(path: &Path) -> Result<Pid, Box<dyn std::error::Error>> {
    let pid = std::fs::read_to_string(path)?;
    Ok(Pid::from_raw(pid.trim().parse()?).ok_or("invalid native client pid")?)
}

macro_rules! stalled_read {
    ($client:ident $(.$wait:ident)?) => {{
        let (fixture, dir, server, path, pane) = stalled_client!(Duration::from_secs(3), $client $(.$wait)?);
        let budget = Duration::from_millis(150);
        let start = Instant::now();
        let result = pane.wait_for_exit(budget)$(.$wait)??;
        let elapsed = start.elapsed();
        assert_eq!(result, PaneExit::TimedOut);
        assert_eq!(test_kill_process(read_pid(&path)?), Err(rustix::io::Errno::SRCH));
        assert!((budget..Duration::from_millis(550)).contains(&elapsed), "wait took {elapsed:?}");

        // Hold the first live observation for a second. The stalled second
        // client gets only the time left on the original deadline.
        std::fs::remove_file(&path)?;
        std::fs::write(path.with_extension("live"), "")?;
        let budget = Duration::from_millis(1700);
        let start = Instant::now();
        assert_eq!(pane.wait_for_exit(budget)$(.$wait)??, PaneExit::TimedOut);
        let elapsed = start.elapsed();
        assert_eq!(test_kill_process(read_pid(&path)?), Err(rustix::io::Errno::SRCH));
        assert!((budget..Duration::from_millis(2400)).contains(&elapsed), "two looks took {elapsed:?}");

        std::fs::remove_file(&path)?;
        let error = pane.wait_for_exit(Duration::from_secs(5))$(.$wait)?.unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Timeout);
        assert_eq!(test_kill_process(read_pid(&path)?), Err(rustix::io::Errno::SRCH));
        server.shutdown()$(.$wait)??;
        dir.close()?;
        fixture.shutdown()$(.$wait)??;
    }};
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_wait_for_exit_bounds_a_stalled_read() -> TestResult {
    stalled_read!(blocking);
    Ok(())
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_wait_for_exit_bounds_a_stalled_read() -> TestResult {
    stalled_read!(tokio.await);
    Ok(())
}

#[cfg(feature = "tokio")]
#[tokio::test(flavor = "current_thread")]
async fn dropping_wait_for_exit_reaps_the_in_flight_read() -> TestResult {
    use libtmux::tokio::test::retry_until;

    let (fixture, dir, server, path, pane) = stalled_client!(Duration::from_secs(30), tokio.await);
    tokio::select! {
        result = pane.wait_for_exit(Duration::from_secs(30)) => {
            return Err(format!("read finished before cancellation: {result:?}").into());
        }
        ready = retry_until(Duration::from_secs(1), async || read_pid(&path).is_ok()) => ready?,
    }
    let pid = read_pid(&path)?;
    retry_until(Duration::from_secs(1), async || {
        test_kill_process(pid) == Err(rustix::io::Errno::SRCH)
    })
    .await?;
    server.shutdown().await?;
    dir.close()?;
    fixture.shutdown().await?;
    Ok(())
}
