//! A pane or server that ends mid-wait is the same answer, `PaneWait::Dead`.

#![expect(
    clippy::expect_used,
    reason = "integration test helpers assert fixture invariants rather than propagate errors"
)]

use std::os::unix::net::UnixStream;
use std::time::Duration;

use libtmux::tokio::test::{TestServer, retry_until, scaled};
use libtmux::tokio::{Command, Error, NewSession, Pane, PaneWait, Server};

async fn waiting_pane(guard: &TestServer) -> Pane {
    let server = guard.server();
    server
        .new_session(NewSession::new("keeper").command("sleep 600"))
        .await
        .expect("keeper session");
    let session = guard
        .session(NewSession::new("watched").command("sleep 600"))
        .await
        .expect("session");
    session.panes().await.expect("panes").remove(0)
}

#[tokio::test]
async fn a_pane_killed_mid_wait_is_dead() {
    let guard = TestServer::new().await.expect("tmux starts");
    let pane = waiting_pane(&guard).await;
    let id = pane.id().to_string();
    let server = guard.server();
    let (seen, ()) = tokio::join!(
        async {
            pane.wait_for_text("never-printed", Duration::from_secs(20))
                .await
        },
        async {
            tokio::time::sleep(Duration::from_millis(500)).await;
            let killed = server
                .cmd(Command::new("kill-pane").arg("-t").arg(id.clone()))
                .await
                .expect("pane is killed");
            assert!(killed.success(), "{killed:?}");
        }
    );
    assert_eq!(seen.expect("a killed pane is an answer"), PaneWait::Dead);
    guard.shutdown().await.expect("fixture closes");
}

#[tokio::test]
async fn a_server_killed_mid_wait_is_dead() {
    let guard = TestServer::new().await.expect("tmux starts");
    let pane = waiting_pane(&guard).await;
    let server = guard.server();
    let (seen, ()) = tokio::join!(
        async {
            pane.wait_for_text("never-printed", Duration::from_secs(20))
                .await
        },
        async {
            tokio::time::sleep(Duration::from_millis(500)).await;
            let _ = server.cmd(Command::new("kill-server")).await;
        }
    );
    assert_eq!(seen.expect("a killed server is an answer"), PaneWait::Dead);
    let _ = guard.shutdown().await;
}

async fn capture_hook(server: &Server, value: &str) {
    assert!(
        server
            .cmd(
                Command::new("set-hook")
                    .arg("-g")
                    .arg("after-capture-pane")
                    .sensitive_arg(value)
            )
            .await
            .expect("capture hook changes")
            .success()
    );
}

fn incomplete_client(
    guard: &TestServer,
    directory: &std::path::Path,
    confirmation_action: &str,
) -> Server {
    let wrapper = directory.join("incomplete-capture");
    let native = guard
        .server()
        .resolved_tmux_executable()
        .expect("native client resolves");
    let quoted = format!(
        "'{}'",
        native
            .to_str()
            .expect("fixture path is UTF-8")
            .replace('\'', "'\\''")
    );
    // Truncate a genuine control reply while ordinary metadata stays available.
    libtmux::tokio::test::install_executable(
        &wrapper,
        &format!(
            "#!/bin/sh\ntmux={quoted}\nfor argument; do\n  case \"$argument\" in libtmux-pane:*) {confirmation_action} ;; esac\ndone\ncase \" $* \" in\n  *' -N -C if-shell '*) \"$tmux\" \"$@\" | sed '$d' ;;\n  *) exec \"$tmux\" \"$@\" ;;\nesac\n"
        ),
    )
    .expect("native stdout filter is executable");
    Server::builder()
        .socket_path(guard.server().socket_path())
        .tmux_executable(&wrapper)
        .build()
        .expect("filtered native client configured")
}

async fn filtered_pane(guard: &TestServer, client: &Server) -> Pane {
    let pane = waiting_pane(guard).await;
    client
        .pane_by_id(pane.id())
        .await
        .expect("pane lookup")
        .expect("pane exists")
}

#[tokio::test]
async fn an_unexpected_daemon_exit_during_capture_is_dead() {
    let guard = TestServer::new().await.expect("tmux starts");
    let pane = waiting_pane(&guard).await;
    capture_hook(guard.server(), "run-shell 'kill -KILL #{pid}'").await;
    let seen = pane
        .wait_for_text("never-printed", scaled(Duration::from_secs(5)))
        .await;
    assert_eq!(seen.expect("daemon absence is confirmed"), PaneWait::Dead);
    let _ = guard.shutdown().await;
}

#[tokio::test]
async fn an_incomplete_control_eof_after_server_death_is_dead() {
    let guard = TestServer::new().await.expect("tmux starts");
    let directory = crate::fixture::directory().expect("owned filter directory");
    let client = incomplete_client(&guard, directory.path(), ":");
    let pane = filtered_pane(&guard, &client).await;
    capture_hook(guard.server(), "kill-server").await;
    let seen = pane
        .wait_for_text("never-printed", scaled(Duration::from_secs(5)))
        .await;
    assert_eq!(
        seen.expect("daemon absence is confirmed after EOF"),
        PaneWait::Dead
    );
    client.shutdown().await.expect("filtered client stops");
    let _ = guard.shutdown().await;
}

#[tokio::test]
async fn loss_of_a_confirmation_client_during_graceful_shutdown_is_rechecked() {
    let guard = TestServer::new().await.expect("tmux starts");
    let directory = crate::fixture::directory().expect("owned filter directory");
    let armed = directory.path().join("armed");
    let observed = directory.path().join("first-status");
    let first_stdout = directory.path().join("first-stdout");
    let first_stderr = directory.path().join("first-stderr");
    let held =
        UnixStream::connect(guard.server().socket_path()).expect("idle native peer connects");
    let client = incomplete_client(
        &guard,
        directory.path(),
        &format!(
            r#"if [ -f '{armed}' ] && [ ! -f '{observed}' ]; then
    "$tmux" "$@" > '{stdout}' 2> '{stderr}'
    status=$?
    cat '{stdout}'
    cat '{stderr}' >&2
    printf '%s' "$status" > '{observed}'
    exit "$status"
  fi"#,
            armed = armed.display(),
            observed = observed.display(),
            stdout = first_stdout.display(),
            stderr = first_stderr.display(),
        ),
    );
    let pane = filtered_pane(&guard, &client).await;
    capture_hook(guard.server(), "kill-server").await;
    std::fs::write(&armed, []).expect("track the confirmation after capture");
    // The idle connection keeps tmux in its shutdown loop until the ordinary
    // confirmation client has observed it closing new connections.
    let (seen, released) = tokio::join!(
        pane.wait_for_text("never-printed", scaled(Duration::from_secs(5))),
        async {
            let result = retry_until(Duration::from_secs(3), async || observed.is_file()).await;
            drop(held);
            result
        }
    );
    released.expect("the native confirmation returned before releasing the peer");
    assert_eq!(std::fs::read(&observed).expect("exit status"), b"1");
    assert!(
        std::fs::read(&first_stdout)
            .expect("native stdout")
            .is_empty()
    );
    assert_eq!(
        std::fs::read(&first_stderr).expect("native stderr"),
        b"server exited unexpectedly\n"
    );
    assert_eq!(
        seen.expect("selected endpoint absence is confirmed"),
        PaneWait::Dead
    );
    client.shutdown().await.expect("filtered client stops");
    guard.shutdown().await.expect("foreground daemon is reaped");
}

#[tokio::test]
async fn a_pathless_confirmation_reply_does_not_establish_server_death() {
    let guard = TestServer::new().await.expect("tmux starts");
    let directory = crate::fixture::directory().expect("owned filter directory");
    let armed = directory.path().join("armed");
    let first = directory.path().join("first");
    let retried = directory.path().join("retried");
    let client = incomplete_client(
        &guard,
        directory.path(),
        &format!(
            r"if [ -f '{armed}' ]; then
    if [ ! -f '{first}' ]; then
      : > '{first}'
      printf 'server exited unexpectedly\n' >&2
      exit 1
    fi
    : > '{retried}'
  fi",
            armed = armed.display(),
            first = first.display(),
            retried = retried.display(),
        ),
    );
    let pane = filtered_pane(&guard, &client).await;
    std::fs::write(armed, []).expect("intercept the first confirmation after capture");
    let error = pane
        .wait_for_text("never-printed", scaled(Duration::from_secs(5)))
        .await
        .expect_err("the live incomplete capture stays an error");
    assert!(retried.is_file(), "the same live endpoint was rechecked");
    assert!(
        matches!(error, Error::CoreOperation { source } if matches!(source.as_ref(), libtmux_core::Error::FramedRead))
    );
    assert!(guard.server().check_alive().await.is_ok());
    client.shutdown().await.expect("filtered client stops");
    guard.shutdown().await.expect("fixture closes");
}

#[tokio::test]
async fn an_incomplete_control_eof_after_pane_death_is_dead() {
    let guard = TestServer::new().await.expect("tmux starts");
    let directory = crate::fixture::directory().expect("owned filter directory");
    let client = incomplete_client(&guard, directory.path(), ":");
    let pane = filtered_pane(&guard, &client).await;
    capture_hook(guard.server(), &format!("kill-pane -t {}", pane.id())).await;
    let seen = pane
        .wait_for_text("never-printed", scaled(Duration::from_secs(5)))
        .await;
    assert!(guard.server().check_alive().await.is_ok());
    assert_eq!(
        seen.expect("pane absence is confirmed after EOF"),
        PaneWait::Dead
    );
    client.shutdown().await.expect("filtered client stops");
    guard.shutdown().await.expect("fixture closes");
}

async fn failed_looks(pane: &Pane) -> Vec<Error> {
    let within = scaled(Duration::from_secs(5));
    let text = pane.wait_for_text("private-screen", within).await;
    let mut called = false;
    let predicate = pane
        .wait_until(within, |_| {
            called = true;
            true
        })
        .await;
    let quiet = pane.wait_for_quiet(Duration::ZERO, within).await;
    assert!(
        !called,
        "an incomplete observation never reaches the predicate"
    );
    [text, predicate, quiet]
        .into_iter()
        .map(|result| result.expect_err("a live failed look stays an error"))
        .collect()
}

#[tokio::test]
async fn incomplete_capture_frames_from_a_live_server_stay_errors() {
    let guard = TestServer::new().await.expect("tmux starts");
    let directory = crate::fixture::directory().expect("owned filter directory");
    let client = incomplete_client(&guard, directory.path(), ":");
    let pane = filtered_pane(&guard, &client).await;
    for error in failed_looks(&pane).await {
        assert!(
            matches!(error, Error::CoreOperation { source } if matches!(source.as_ref(), libtmux_core::Error::FramedRead))
        );
    }
    assert!(guard.server().check_alive().await.is_ok());
    client.shutdown().await.expect("filtered client stops");
    guard.shutdown().await.expect("fixture closes");
}

#[tokio::test]
async fn malformed_absence_evidence_keeps_the_original_capture_error() {
    let guard = TestServer::new().await.expect("tmux starts");
    let directory = crate::fixture::directory().expect("owned filter directory");
    let marker = directory.path().join("confirmation-started");
    let client = incomplete_client(
        &guard,
        directory.path(),
        &format!(
            ": > '{}'; printf 'private-metadata-hook\\n' >&2",
            marker.display()
        ),
    );
    let pane = filtered_pane(&guard, &client).await;
    for error in failed_looks(&pane).await {
        assert!(!format!("{error} {error:?}").contains("private-metadata-hook"));
        assert!(
            matches!(error, Error::CoreOperation { source } if matches!(source.as_ref(), libtmux_core::Error::FramedRead))
        );
    }
    assert!(marker.is_file(), "the malformed confirmation was read");
    assert!(guard.server().check_alive().await.is_ok());
    client.shutdown().await.expect("filtered client stops");
    guard.shutdown().await.expect("fixture closes");
}

#[tokio::test]
async fn failed_capture_hooks_from_a_live_server_stay_errors() {
    let guard = TestServer::new().await.expect("tmux starts");
    let pane = waiting_pane(&guard).await;
    capture_hook(
        guard.server(),
        "display-message -p private-hook ; select-pane -t %4294967295",
    )
    .await;
    for error in failed_looks(&pane).await {
        assert_eq!(
            error.operation_effect(),
            Some(libtmux_core::Effect::Observation)
        );
        assert!(!format!("{error} {error:?}").contains("private-hook"));
        assert!(
            matches!(error, Error::CoreOperation { source } if matches!(source.as_ref(), libtmux_core::Error::Command {operation: libtmux_core::CommandKind::CapturePane, late:false, ..}))
        );
    }
    assert!(guard.server().check_alive().await.is_ok());
    guard.shutdown().await.expect("fixture closes");
}

#[tokio::test]
async fn an_absence_check_cannot_extend_the_wait_deadline() {
    let guard = TestServer::new().await.expect("tmux starts");
    let directory = crate::fixture::directory().expect("owned filter directory");
    let marker = directory.path().join("confirmation-started");
    let armed = directory.path().join("confirmation-armed");
    let client = incomplete_client(
        &guard,
        directory.path(),
        &format!(
            "if [ -f '{}' ]; then : > '{}'; exec sleep 60; fi",
            armed.display(),
            marker.display()
        ),
    );
    let pane = filtered_pane(&guard, &client).await;
    std::fs::write(&armed, b"").expect("only the confirmation is delayed");
    let started = tokio::time::Instant::now();
    let error = pane
        .wait_for_text("never-printed", scaled(Duration::from_millis(300)))
        .await
        .expect_err("an interrupted confirmation preserves the failed read");
    assert!(marker.is_file(), "the optional confirmation started");
    assert!(started.elapsed() < scaled(Duration::from_secs(2)));
    assert!(
        matches!(error, Error::CoreOperation { source } if matches!(source.as_ref(), libtmux_core::Error::FramedRead))
    );
    assert!(guard.server().check_alive().await.is_ok());
    client.shutdown().await.expect("filtered client stops");
    guard.shutdown().await.expect("fixture closes");
}

#[tokio::test]
async fn a_capture_hook_timeout_from_a_live_server_stays_an_error() {
    let guard = TestServer::new().await.expect("tmux starts");
    let pane = waiting_pane(&guard).await;
    let client = Server::builder()
        .socket_path(guard.server().socket_path())
        .tmux_executable(
            guard
                .server()
                .resolved_tmux_executable()
                .expect("native client resolves"),
        )
        .default_timeout(scaled(Duration::from_millis(300)))
        .build()
        .expect("short client deadline");
    let pane = client
        .pane_by_id(pane.id())
        .await
        .expect("pane lookup")
        .expect("pane exists");
    capture_hook(guard.server(), "wait-for fixture-capture-never-released").await;
    let error = pane
        .wait_for_text("never-printed", scaled(Duration::from_secs(5)))
        .await
        .expect_err("a live capture timeout is not death");
    assert_eq!(error.kind(), libtmux::tokio::ErrorKind::Timeout);
    assert!(guard.server().check_alive().await.is_ok());
    client
        .shutdown()
        .await
        .expect("short-deadline client stops");
    guard.shutdown().await.expect("fixture closes");
}
