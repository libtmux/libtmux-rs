//! A recording tmux executable distinguishes control requests from ordinary clients.

#![expect(
    clippy::expect_used,
    clippy::too_many_lines,
    reason = "integration test helpers assert fixture invariants rather than propagate errors"
)]

use crate::versions;

use std::fs;
use std::path::Path;
use std::time::Duration;

use libtmux::tokio::control::ControlMode;
use libtmux::tokio::test::{TestServer, scaled};
use libtmux::tokio::{Command, CommandChain, Error, PaneExit, PaneProgram, Server, since};

fn recording_tmux(directory: &Path) -> (std::path::PathBuf, std::path::PathBuf) {
    let executable = directory.join("recording-client");
    let log = directory.join("recording-client.log");
    let escaped_log = format!("'{}'", log.to_string_lossy().replace('\'', "'\\''"));
    libtmux::tokio::test::install_executable(
        &executable,
        &format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> {escaped_log}\nexec \"${{LIBTMUX_TEST_TMUX:-tmux}}\" \"$@\"\n"
        ),
    )
    .expect("install the recording client");
    fs::write(&log, "").expect("initialize the process log");
    (executable, log)
}

fn spawned(log: &Path) -> Vec<String> {
    fs::read_to_string(log)
        .expect("the log is readable")
        .lines()
        .map(str::to_owned)
        .collect()
}

#[tokio::test]
async fn routed_attachments_share_the_control_client_limit() {
    use libtmux::tokio::{ControlClientLimits, Error, ScopeError};

    let guard = TestServer::builder()
        .control_client_limits(
            ControlClientLimits::default()
                .max_clients(1)
                .acquire_timeout(Some(Duration::from_millis(100))),
        )
        .start()
        .await
        .unwrap();
    let Some(guard) = versions::control_fixture(guard).await else {
        return;
    };
    let server = guard.server();
    let session = guard.session("routed-capacity").await.unwrap();
    server
        .with_routed_control(session.key(), async |routed| {
            let direct = ControlMode::attach(routed, session.id()).await;
            assert!(matches!(
                direct,
                Err(Error::Overloaded { in_flight: 1, .. })
            ));
            let nested = routed
                .try_with_routed_control(session.key(), async |_| Ok::<_, Error>(()))
                .await;
            assert!(matches!(
                nested,
                Err(ScopeError::Creation(Error::Overloaded { in_flight: 1, .. }))
            ));
            Ok(())
        })
        .await
        .unwrap();

    let replacement = ControlMode::attach(server, session.id()).await.unwrap();
    replacement.shutdown().await.unwrap();
    guard.shutdown().await.unwrap();
}

#[tokio::test]
async fn routed_scope_closes_on_return_and_preserves_callback_errors() {
    let guard = TestServer::new().await.unwrap();
    let Some(guard) = versions::control_fixture(guard).await else {
        return;
    };
    let server = guard.server();
    let anchor = guard.session("scope-anchor").await.unwrap();
    let directory = tempfile::tempdir().unwrap();
    let (executable, log) = recording_tmux(directory.path());
    let probe = Server::builder()
        .socket_path(guard.socket_path())
        .tmux_executable(executable)
        .build()
        .unwrap();
    let cloned = probe
        .with_routed_control(anchor.key(), async |routed| {
            let before = spawned(&log);
            let question = Command::new("display-message")
                .arg("-p")
                .arg("-t")
                .arg(anchor.id().to_string())
                .arg("#{session_id}");
            let answer = routed.cmd(question).await?;
            assert_eq!(answer.stdout(), format!("{}\n", anchor.id()).as_bytes());
            assert_eq!(
                spawned(&log),
                before,
                "the command stayed on the attached connection"
            );
            Ok(routed.clone())
        })
        .await
        .unwrap();
    assert!(
        !server
            .clients()
            .await
            .unwrap()
            .iter()
            .any(libtmux::tokio::Client::is_control_mode)
    );
    assert!(
        cloned
            .cmd(Command::new("list-windows").arg("-F").arg("#{window_id}"))
            .await
            .is_err()
    );
    let refusal = server
        .try_with_routed_control(anchor.key(), async |_| Err::<(), _>("build failed"))
        .await
        .unwrap_err();
    assert_eq!(refusal.into_operation(), Some("build failed"));
    assert!(server.session("scope-anchor").await.unwrap().is_some());
    guard.shutdown().await.unwrap();
}

#[tokio::test]
async fn cancelled_routed_scope_shuts_its_connection_despite_an_escaped_clone() {
    let guard = TestServer::new().await.unwrap();
    let Some(guard) = versions::control_fixture(guard).await else {
        return;
    };
    let server = guard.server();
    let anchor = guard.session("scope-cancel").await.unwrap();
    let (ready, observe) = tokio::sync::oneshot::channel();
    let running = {
        let server = server.clone();
        let key = anchor.key().clone();
        tokio::spawn(async move {
            server
                .with_routed_control(&key, async move |routed| {
                    ready.send(routed.clone()).unwrap();
                    std::future::pending::<Result<(), Error>>().await
                })
                .await
        })
    };
    let escaped = observe.await.unwrap();
    running.abort();
    assert!(running.await.unwrap_err().is_cancelled());
    tokio::time::timeout(Duration::from_secs(5), async {
        while server
            .clients()
            .await
            .unwrap()
            .iter()
            .any(libtmux::tokio::Client::is_control_mode)
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the attached client exits while its escaped clone is still alive");
    assert!(
        escaped
            .cmd(Command::new("list-windows").arg("-F").arg("#{window_id}"))
            .await
            .is_err()
    );
    guard.shutdown().await.unwrap();
}

#[tokio::test]
async fn the_handle_selects_one_route_for_each_command_or_chain() {
    let guard = TestServer::new().await.expect("a private tmux starts");
    let Some(guard) = versions::control_fixture(guard).await else {
        return;
    };
    let real = guard.server().clone();
    let session = guard
        .session("routed")
        .await
        .expect("the fixture holds a session");
    // The connection belongs to the caller. Everything below borrows it.
    let control = ControlMode::attach(&real, session.id())
        .await
        .expect("a control client attaches");
    let (sender, events) = control.split();

    let directory = tempfile::tempdir().expect("a scratch directory");
    let (executable, log) = recording_tmux(directory.path());
    let probe = Server::builder()
        .socket_path(guard.socket_path())
        .tmux_executable(&executable)
        .build()
        .expect("a server pointed at the fixture's socket");

    let routed = probe
        .over_control_mode(&sender)
        .await
        .expect("the connection reaches the same server");

    let connected = spawned(&log);
    let projection = Command::new("display-message")
        .arg("-p")
        .arg("-t")
        .arg(session.id().to_string())
        .arg("#{session_id}");
    let projected = routed
        .cmd(projection)
        .await
        .expect("read the ID over control");
    assert_eq!(projected.stdout(), format!("{}\n", session.id()).as_bytes());
    assert_eq!(spawned(&log), connected);

    for flag in ["-V", "-h"] {
        let expected = real
            .cmd(Command::new(flag))
            .await
            .expect("native diagnostic");
        let actual = routed
            .cmd(Command::new(flag))
            .await
            .expect("routed diagnostic");
        assert_eq!(actual.exit_code(), expected.exit_code());
        assert_eq!(actual.stdout(), expected.stdout());
        assert_eq!(actual.stderr(), expected.stderr());
    }
    assert_eq!(spawned(&log).len(), connected.len() + 2);

    // A listing: the typed call renders a format plan and decodes rows.
    let names: Vec<String> = routed
        .sessions()
        .await
        .expect("the routed handle lists sessions")
        .iter()
        .map(|found| found.name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["routed"], "the rows came from the real daemon");

    // The second member prints arbitrary names. The chain needs one ordinary client.
    let window = session
        .new_window("second")
        .await
        .expect("the fixture can be changed through the connection's server");
    let before_chain = spawned(&log).len();
    let chained = routed
        .chain(
            CommandChain::new(
                Command::new("rename-window")
                    .arg("-t")
                    .arg(window.id().to_string())
                    .arg("renamed"),
            )
            .then(Command::new("list-windows").arg("-F").arg("#{window_name}")),
        )
        .await
        .expect("the chain is submitted");
    let invocations = spawned(&log);
    assert_eq!(invocations.len(), before_chain + 1);
    assert!(invocations[before_chain].contains("rename-window"));
    assert!(invocations[before_chain].contains("list-windows"));
    assert!(
        String::from_utf8_lossy(chained.stdout())
            .lines()
            .any(|name| name == "renamed"),
        "the chain's last command answered: {:?}",
        String::from_utf8_lossy(chained.stdout()),
    );

    // A chain stops at its first failure, and tmux sends no block for the
    // commands it skipped, so the next caller's reply is still its own.
    let stopped = routed
        .chain(
            CommandChain::new(
                Command::new("list-panes")
                    .arg("-t")
                    .arg("%4294967294")
                    .arg("-F")
                    .arg("#{pane_id}"),
            )
            .then(Command::new("display-message").arg("-p").arg("skipped")),
        )
        .await
        .expect("a refused chain still answers");
    assert!(!stopped.success(), "the first command was refused");
    assert!(
        stopped.stdout().is_empty(),
        "the skipped command printed nothing"
    );

    // A refusal is a result, not a transport error, exactly as it is for a
    // process: tmux answers the block with `%error`.
    let refused = routed
        .cmd(
            Command::new("list-panes")
                .arg("-t")
                .arg("%4294967294")
                .arg("-F")
                .arg("#{pane_id}"),
        )
        .await
        .expect("a refused command still answers");
    assert!(!refused.success(), "tmux refused the target");
    assert_eq!(refused.exit_code(), Some(1));
    assert!(
        !refused.stderr().is_empty(),
        "the refusal text lands where a process would have put it",
    );

    assert!(
        routed
            .pane_by_id(&"%4294967294".parse().expect("a well-formed pane id"))
            .await
            .expect("a filtered listing succeeds with no rows")
            .is_none(),
        "the predicate reached tmux intact and matched nothing",
    );

    let doomed = session
        .new_window("doomed")
        .await
        .expect("a window to take away again");
    let doomed_pane = doomed
        .active_pane()
        .await
        .expect("the new window reports its pane")
        .expect("a window has a pane");
    let routed_pane = routed
        .pane_by_id(doomed_pane.id())
        .await
        .expect("the routed handle finds it")
        .expect("it is still there");
    let killed = routed
        .cmd(
            Command::new("kill-window")
                .arg("-t")
                .arg(doomed.id().to_string()),
        )
        .await
        .expect("the window is killed over the connection");
    assert!(killed.success(), "{killed:?}");

    let gone = routed_pane
        .capture()
        .await
        .expect_err("capturing a pane that is gone fails");
    assert!(
        gone.is_object_gone(),
        "the vanished pane is classified on its capture route: {gone:?}",
    );

    let pane = routed
        .panes()
        .await
        .expect("the routed handle lists panes")
        .remove(0);
    pane.send_line("true")
        .await
        .expect("an inherited handle sends over the connection");

    // And the real daemon agrees the work happened.
    let windows = real.windows().await.expect("the fixture lists its windows");
    let window_names: Vec<String> = windows
        .iter()
        .map(|found| found.name().to_string_lossy().into_owned())
        .collect();
    assert!(
        window_names.contains(&"renamed".to_owned()),
        "the rename reached tmux: {window_names:?}",
    );

    events.shutdown().await.expect("the connection closes");
    guard.shutdown().await.expect("the fixture stops");
}

#[tokio::test]
async fn an_attached_client_can_signal_while_its_ordinary_client_waits() {
    let guard = TestServer::new().await.expect("a private tmux starts");
    let Some(guard) = versions::control_fixture(guard).await else {
        return;
    };
    let real = guard.server().clone();
    let session = guard
        .session("routed")
        .await
        .expect("the fixture holds a session");

    let control = ControlMode::attach(&real, session.id())
        .await
        .expect("a control client attaches");
    let (sender, events) = control.split();
    let routed = real
        .over_control_mode(&sender)
        .await
        .expect("the connection reaches the same server");

    assert_eq!(
        routed
            .wait_for_channel("handoff", Duration::from_millis(100))
            .await
            .unwrap(),
        libtmux::tokio::ChannelWait::TimedOut
    );
    routed.signal_channel("handoff").await.unwrap();
    assert_eq!(
        routed
            .wait_for_channel("handoff", Duration::from_secs(3))
            .await
            .unwrap(),
        libtmux::tokio::ChannelWait::Signalled
    );
    routed.lock_channel("handoff-lock").await.unwrap();
    routed.unlock_channel("handoff-lock").await.unwrap();
    assert_eq!(
        routed
            .sessions()
            .await
            .expect("the connection still answers")
            .len(),
        1,
    );

    events.shutdown().await.expect("the connection closes");
    guard.shutdown().await.expect("the fixture stops");
}

#[tokio::test]
async fn routed_views_share_ordinary_admission_and_borrow_the_control_connection() {
    use libtmux::tokio::Error;
    use libtmux::tokio::test::scaled;
    use tokio::time::{sleep, timeout};

    let fixture = TestServer::new().await.unwrap();
    let Some(fixture) = versions::control_fixture(fixture).await else {
        return;
    };
    let session = fixture.session("shared-ordinary").await.unwrap();
    let directory = tempfile::tempdir().unwrap();
    let (executable, log) = recording_tmux(directory.path());
    let source = Server::builder()
        .socket_path(fixture.socket_path())
        .control_client_limits(libtmux::tokio::ControlClientLimits::default().max_clients(2))
        .tmux_executable(executable)
        .build()
        .unwrap();
    let (sender, events) = ControlMode::attach(&source, session.id())
        .await
        .unwrap()
        .split();
    let first = source.over_control_mode(&sender).await.unwrap();
    let sibling = source.over_control_mode(&sender).await.unwrap();
    let (owned, owned_events) = ControlMode::attach(&first, session.id())
        .await
        .unwrap()
        .split();
    let next_attach = ControlMode::attach(&sibling, session.id());
    tokio::pin!(next_attach);
    tokio::select! {
        biased;
        _ = &mut next_attach => panic!("both control client slots are occupied"),
        () = std::future::ready(()) => {}
    }
    let waiter = first.clone();
    let mut pending = tokio::spawn(async move {
        waiter
            .cmd(Command::new("wait-for").arg("routed-close"))
            .await
    });
    timeout(scaled(Duration::from_secs(3)), async {
        while !spawned(&log)
            .iter()
            .any(|line| line.contains("routed-close"))
        {
            sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the ordinary wait started");

    let concurrent = sibling.cmd(Command::new("-V")).await;
    first
        .shutdown()
        .await
        .expect("drain the shared ordinary pool");
    let completion = timeout(scaled(Duration::from_millis(500)), &mut pending).await;
    let ordinary = sibling.cmd(Command::new("-V")).await;
    let parent = source.cmd(Command::new("-V")).await;
    let channel = first
        .wait_for_channel("closed-routed-view", scaled(Duration::from_millis(300)))
        .await;
    let projection = || Command::new("list-windows").arg("-F").arg("#{window_id}");
    let routed = first.cmd(projection()).await;
    let fresh = match source.over_control_mode(&sender).await {
        Ok(view) => view.cmd(projection()).await.map(|_| ()),
        Err(error) => Err(error),
    };
    let attach_refused = match ControlMode::attach(&sibling, session.id()).await {
        Ok(connection) => {
            connection.shutdown().await.unwrap();
            false
        }
        Err(error) => matches!(error, Error::ExecutorShutdown { .. }),
    };
    let waiting = timeout(scaled(Duration::from_secs(1)), next_attach)
        .await
        .expect("shutdown wakes a pending attach");
    assert!(matches!(waiting, Err(Error::ExecutorShutdown { .. })));
    assert!(owned.send(projection()).await.is_err());
    assert!(matches!(
        owned_events.shutdown().await,
        Err(Error::ExecutorShutdown { .. })
    ));
    let borrowed = sender.send(projection()).await.unwrap();
    // Release the fixture even if shutdown left the old ordinary wait parked.
    if completion.is_err() {
        let released = fixture
            .server()
            .cmd(Command::new("wait-for").arg("-S").arg("routed-close"))
            .await
            .unwrap();
        assert!(released.success(), "{released:?}");
        assert!(pending.await.unwrap().unwrap().success());
    }
    events.shutdown().await.unwrap();
    source.shutdown().await.unwrap();
    fixture.shutdown().await.unwrap();

    assert!(
        concurrent
            .expect("the sibling has an independent request ID")
            .success()
    );
    assert!(matches!(
        completion,
        Ok(Ok(Err(Error::ExecutorShutdown { .. })))
    ));
    for outcome in [ordinary, parent, routed] {
        assert!(matches!(outcome, Err(Error::ExecutorShutdown { .. })));
    }
    assert!(
        matches!(channel, Err(Error::ExecutorShutdown { .. })),
        "{channel:?}"
    );
    assert!(matches!(fresh, Err(Error::ExecutorShutdown { .. })));
    assert!(
        attach_refused,
        "a sibling must not start a client after shutdown"
    );
    assert!(borrowed.succeeded());
}

#[tokio::test]
async fn a_sender_for_another_server_is_refused() {
    let first = TestServer::new().await.expect("a private tmux starts");
    let Some(first) = versions::control_fixture(first).await else {
        return;
    };
    let second = TestServer::new()
        .await
        .expect("a second private tmux starts");
    let session = first
        .session("origin")
        .await
        .expect("the first fixture holds a session");

    let control = ControlMode::attach(first.server(), session.id())
        .await
        .expect("a control client attaches");
    let (sender, events) = control.split();

    let error = second
        .server()
        .over_control_mode(&sender)
        .await
        .expect_err("a sender reaching another server is refused");
    assert!(
        matches!(error, Error::ServerMismatch { .. }),
        "the mismatch is reported rather than silently followed: {error:?}",
    );

    events.shutdown().await.expect("the connection closes");
    first.shutdown().await.expect("the first fixture stops");
    second.shutdown().await.expect("the second fixture stops");
}

/// A layout plan uses the daemon version qualified during acquisition.
#[cfg(feature = "plan")]
#[tokio::test]
async fn a_routed_plan_validates_layouts_without_asking_the_connection() {
    use libtmux::tokio::plan::{Plan, Planner, SelectLayout};

    let guard = TestServer::new().await.expect("a private tmux starts");
    let Some(guard) = versions::control_fixture(guard).await else {
        return;
    };
    let real = guard.server().clone();
    let session = guard.session("routed-plan").await.expect("session");
    let window = session.windows().await.expect("windows").remove(0);

    let control = ControlMode::attach(&real, session.id())
        .await
        .expect("a control client attaches");
    let (sender, events) = control.split();
    let directory = tempfile::tempdir().expect("a scratch directory");
    let (executable, log) = recording_tmux(directory.path());
    let probe = Server::builder()
        .socket_path(guard.socket_path())
        .tmux_executable(&executable)
        .build()
        .expect("a server pointed at the fixture's socket");
    let routed = probe
        .over_control_mode(&sender)
        .await
        .expect("the connection reaches the same server");
    let before = spawned(&log);

    let mut plan = Plan::new();
    plan.add(SelectLayout::new(window.id().clone(), "tiled"));
    let result = routed
        .run_plan(&plan, Planner::Sequential)
        .await
        .expect("the routed plan runs");
    assert!(result.is_complete(), "{result:?}");
    for argv in &spawned(&log)[before.len()..] {
        assert_ne!(argv, "-V", "the executable version was already known");
        assert!(
            !argv.contains("libtmux-version-"),
            "unexpected version probe: {argv}"
        );
    }

    events.shutdown().await.expect("events shut down");
    guard.shutdown().await.expect("fixture shuts down");
}

/// A session reached through a routed handle runs a program to its report and
/// removes its pane, as one reached through ordinary clients does.
#[tokio::test]
async fn an_owned_program_runs_on_a_routed_handle() {
    let guard = TestServer::new().await.expect("a private tmux starts");
    let Some(guard) = versions::control_fixture(guard).await else {
        return;
    };
    let real = guard.server().clone();
    let version = real.daemon_version().await.expect("the daemon's version");
    assert!(version.has_behavior(&since::PROGRAM_OWNED), "{version}");
    let session = guard
        .session("routed")
        .await
        .expect("the fixture holds a session");
    let control = ControlMode::attach(&real, session.id())
        .await
        .expect("a control client attaches");
    let (sender, events) = control.split();

    let directory = tempfile::tempdir().expect("a scratch directory");
    let (executable, log) = recording_tmux(directory.path());
    let probe = Server::builder()
        .socket_path(guard.socket_path())
        .tmux_executable(&executable)
        .build()
        .expect("a server pointed at the fixture's socket");
    let routed = probe
        .over_control_mode(&sender)
        .await
        .expect("the connection reaches the same server");
    let owner = routed
        .sessions()
        .await
        .expect("the routed handle lists sessions")
        .into_iter()
        .find(|found| found.id() == session.id())
        .expect("the routed handle lists the fixture's session");
    let before = spawned(&log).len();

    let program = PaneProgram::new("sh")
        .expect("a program")
        .args(["-c", "exit 7"]);
    let report = owner
        .run_program(program, Duration::from_secs(10))
        .await
        .expect("the program runs on the routed handle");
    assert_eq!(report.exit(), &PaneExit::Exited(7));
    let windows = owner.windows().await.expect("the session's windows");
    assert_eq!(windows.len(), 1, "the program's window was removed");

    // Creating the window, reading the pane, and the `if-shell` checks that
    // open its pipe, guard the respawn, and remove it use ordinary clients on
    // any handle. Standalone `set-option` calls still use the connection.
    let ordinary = spawned(&log).split_off(before);
    for own in ["new-window", "pipe-pane", "respawn-pane", "kill-pane"] {
        assert!(ordinary.iter().any(|argv| argv.contains(own)), "{own}");
    }
    for argv in &ordinary {
        if argv.contains(" respawn-pane ") {
            continue;
        }
        assert!(
            !argv.contains(" set-option "),
            "an ordinary client sent {argv}"
        );
    }

    events.shutdown().await.expect("events shut down");
    guard.shutdown().await.expect("fixture shuts down");
}

/// The connection takes no more requests once shutdown has begun. A start that is under way goes
/// on with ordinary clients, so that the scope knows what to remove.
#[tokio::test]
async fn a_start_on_a_routed_handle_is_cleaned_up_by_shutdown() {
    let guard = TestServer::new().await.expect("a private tmux starts");
    let Some(guard) = versions::control_fixture(guard).await else {
        return;
    };
    let real = guard.server().clone();
    let session = guard
        .session("routed")
        .await
        .expect("the fixture holds a session");
    let control = ControlMode::attach(&real, session.id())
        .await
        .expect("a control client attaches");
    let (sender, events) = control.split();

    let directory = tempfile::tempdir().expect("a scratch directory");
    let executable = directory.path().join("slow-client");
    libtmux::tokio::test::install_executable(
        &executable,
        r#"#!/bin/sh
case " $* " in *" new-window "*)
    "${LIBTMUX_TEST_TMUX:-tmux}" "$@"; status=$?
    : > "$0.made"
    sleep 0.3
    exit "$status" ;;
esac
exec "${LIBTMUX_TEST_TMUX:-tmux}" "$@"
"#,
    )
    .expect("install the slow client");
    let routed = Server::builder()
        .socket_path(guard.socket_path())
        .tmux_executable(&executable)
        .build()
        .expect("a server pointed at the fixture's socket")
        .over_control_mode(&sender)
        .await
        .expect("the connection reaches the same server");
    let owner = routed.sessions().await.expect("the sessions").remove(0);

    let made = executable.with_extension("made");
    let program = PaneProgram::new("sleep").expect("a program").arg("611");
    tokio::select! {
        outcome = owner.run_program(program, Duration::from_secs(60)) => {
            panic!("the program ran: {outcome:?}");
        }
        () = async {
            while !made.exists() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        } => {}
    }
    let limit = std::time::Instant::now() + scaled(Duration::from_secs(10));
    while let Err(error) = routed.shutdown().await {
        assert!(matches!(error, Error::ShutdownPending), "{error:?}");
        assert!(std::time::Instant::now() < limit, "shutdown does not end");
    }
    let windows = session.windows().await.expect("the session's windows");
    assert_eq!(windows.len(), 1, "the program's window was removed");

    events.shutdown().await.expect("events shut down");
    guard.shutdown().await.expect("fixture shuts down");
}
