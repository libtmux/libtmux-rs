//! An owned program's terminal, outcome and cleanup on real tmux.

#![cfg(all(feature = "test-support", any(feature = "blocking", feature = "tokio")))]
#![allow(clippy::unwrap_used)]

use std::path::Path;
use std::time::Duration;

use libtmux::{Command, PaneProgram};

#[cfg(feature = "blocking")]
use libtmux::blocking::{ProgramError as BlockingError, test as blocking_test};
#[cfg(feature = "tokio")]
use libtmux::tokio::{ProgramError as TokioError, test as tokio_test};
#[cfg(feature = "tokio")]
use tokio_test::retry_until;

const TIMEOUT: Duration = Duration::from_secs(5);

fn short_run(directory: &Path) -> libtmux::ProgramRequest {
    let program = PaneProgram::new("/bin/sh").unwrap().args([
        "-c",
        r#"test -t 0 && test -t 1 && test -t 2 &&
test "$#" = 3 && test -z "$1" && test "$2" = "two words" && test "$3" = "\$HOME" &&
test "$PWD" = "$PROGRAM_DIRECTORY" && test "$PROGRAM_ENV" = "from tester" &&
test "$(stty size)" = "33 91" || exit 96
printf 'last λ\n'
exit 7"#,
        "program",
        "",
        "two words",
        "$HOME",
    ]);
    libtmux::ProgramRequest::new(program)
        .start_directory(directory.as_os_str())
        .environment("PROGRAM_DIRECTORY", directory.as_os_str())
        .environment("PROGRAM_ENV", "from tester")
        .size(91, 33)
}

fn interactive() -> libtmux::ProgramRequest {
    libtmux::ProgramRequest::new(PaneProgram::new("/bin/sh").unwrap().args([
        "-c",
        r#"IFS= read -r line; printf '<%s> %s\n' "$line" "$(stty size)"; exit 7"#,
        "program",
    ]))
}

fn sleeper() -> libtmux::ProgramRequest {
    libtmux::ProgramRequest::new(PaneProgram::new("/bin/sleep").unwrap().arg("60"))
}

fn signal() -> libtmux::ProgramRequest {
    libtmux::ProgramRequest::new(PaneProgram::new("/bin/sh").unwrap().args([
        "-c",
        "kill -TERM $$",
        "program",
    ]))
}

fn assert_final(completion: &libtmux::ProgramCompletion) {
    assert_eq!(completion.exit, libtmux::ProgramExit::Status(7));
    assert_eq!(
        completion.screen.last().unwrap().as_bytes(),
        "last λ".as_bytes()
    );
}

fn diagnostic_hook(hook: &str) -> Command {
    Command::new("set-hook")
        .arg("-g")
        .arg(hook)
        .arg("display-message -p 'configured read hook ran'")
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_program_keeps_a_fast_exit_and_refuses_old_daemons_before_creation() {
    let guard = blocking_test::TestServer::new().unwrap();
    guard.session("keeper").unwrap();
    let server = guard.server();
    let supported = server
        .daemon_version()
        .unwrap()
        .has_behavior(&libtmux::since::OWNED_PROGRAM);
    if supported {
        for hook in ["after-capture-pane", "after-list-panes"] {
            assert!(server.cmd(diagnostic_hook(hook)).unwrap().success());
        }
    }
    let request = short_run(guard.socket_path().parent().unwrap()).retain(true);
    let result = server.run_program(request, TIMEOUT);
    if supported {
        let run = result.unwrap();
        assert_final(&run.completion);
        let mut owner = run.retained.unwrap();
        assert_eq!(owner.wait(TIMEOUT).unwrap(), run.completion);
        let session = owner.session_id();
        owner.cleanup().unwrap();
        assert!(server.session_by_id(&session).unwrap().is_none());
        owner.cleanup().unwrap();
    } else {
        let error = result.unwrap_err();
        assert!(
            matches!(error.error, BlockingError::Driver(cause) if matches!(*cause, libtmux::Error::UnsupportedCapability { .. }))
        );
    }
    assert_eq!(server.sessions().unwrap().len(), 1);
    assert!(server.session("keeper").unwrap().is_some());
    guard.shutdown().unwrap();
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_program_keeps_a_fast_exit_and_refuses_old_daemons_before_creation() {
    let guard = tokio_test::TestServer::new().await.unwrap();
    guard.session("keeper").await.unwrap();
    let server = guard.server();
    let supported = server
        .daemon_version()
        .await
        .unwrap()
        .has_behavior(&libtmux::since::OWNED_PROGRAM);
    if supported {
        for hook in ["after-capture-pane", "after-list-panes"] {
            assert!(server.cmd(diagnostic_hook(hook)).await.unwrap().success());
        }
    }
    let request = short_run(guard.socket_path().parent().unwrap()).retain(true);
    let result = server.run_program(request, TIMEOUT).await;
    if supported {
        let run = result.unwrap();
        assert_final(&run.completion);
        let mut owner = run.retained.unwrap();
        let (one, two) = tokio::join!(owner.wait(TIMEOUT), owner.wait(TIMEOUT));
        assert_eq!(one.unwrap(), run.completion);
        assert_eq!(two.unwrap(), run.completion);
        let session = owner.session_id();
        owner.cleanup().await.unwrap();
        assert!(server.session_by_id(&session).await.unwrap().is_none());
        owner.cleanup().await.unwrap();

        let signalled = server.run_program(signal(), TIMEOUT).await.unwrap();
        assert!(matches!(
            signalled.completion.exit,
            libtmux::ProgramExit::Signal(signal) if !signal.as_bytes().is_empty()
        ));
    } else {
        let error = result.unwrap_err();
        assert!(
            matches!(error.error, TokioError::Driver(cause) if matches!(*cause, libtmux::Error::UnsupportedCapability { .. }))
        );
    }
    assert_eq!(server.sessions().await.unwrap().len(), 1);
    assert!(server.session("keeper").await.unwrap().is_some());
    guard.shutdown().await.unwrap();
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_program_interacts_and_reports_signal_and_timeout() {
    let guard = blocking_test::TestServer::new().unwrap();
    guard.session("keeper").unwrap();
    let server = guard.server();
    if server
        .daemon_version()
        .unwrap()
        .has_behavior(&libtmux::since::OWNED_PROGRAM)
    {
        let mut owner = server.spawn_program(interactive()).unwrap();
        owner.resize(99, 31).unwrap();
        owner.send_line("text $HOME").unwrap();
        let completed = owner.wait(TIMEOUT).unwrap();
        assert_eq!(completed.exit, libtmux::ProgramExit::Status(7));
        assert_eq!(
            completed.screen.last().unwrap().as_bytes(),
            b"<text $HOME> 31 99"
        );
        owner.cleanup().unwrap();

        let run = server.run_program(signal(), TIMEOUT).unwrap();
        assert!(matches!(
            run.completion.exit,
            libtmux::ProgramExit::Signal(_)
        ));
        let timed = server
            .run_program(sleeper(), Duration::from_millis(100))
            .unwrap_err();
        assert!(matches!(timed.error, BlockingError::TimedOut));
        assert!(timed.cleanup_error.is_none());
        assert_eq!(server.sessions().unwrap().len(), 1);
    }
    guard.shutdown().unwrap();
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_cancelled_observer_can_retry_and_cancelled_owner_stops_the_program() {
    let guard = tokio_test::TestServer::new().await.unwrap();
    guard.session("keeper").await.unwrap();
    let view = guard.server();
    if !view
        .daemon_version()
        .await
        .unwrap()
        .has_behavior(&libtmux::since::OWNED_PROGRAM)
    {
        guard.shutdown().await.unwrap();
        return;
    }
    let mut owner = view.spawn_program(interactive()).await.unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(30), owner.wait(TIMEOUT))
            .await
            .is_err()
    );
    owner.resize(99, 31).await.unwrap();
    owner.send_line("text $HOME").await.unwrap();
    let completed = owner.wait(TIMEOUT).await.unwrap();
    assert_eq!(
        completed.screen.last().unwrap().as_bytes(),
        b"<text $HOME> 31 99"
    );
    owner.cleanup().await.unwrap();

    let caller = libtmux::tokio::Server::builder()
        .socket_path(guard.socket_path())
        .tmux_executable(view.tmux_executable())
        .build()
        .unwrap();
    let task = tokio::spawn({
        let caller = caller.clone();
        let command = PaneProgram::new("/bin/sh").unwrap().args([
            "-c",
            "printf 'waiting for cancellation\\n'; exec /bin/sleep 60",
            "program",
        ]);
        async move {
            caller
                .run_program(libtmux::ProgramRequest::new(command), TIMEOUT)
                .await
        }
    });
    retry_until(TIMEOUT, async || {
        for session in view.sessions().await.unwrap() {
            if session.name().as_bytes().starts_with(b"libtmux-program-") {
                let pane = session.panes().await.unwrap().remove(0);
                return pane
                    .capture()
                    .await
                    .unwrap()
                    .iter()
                    .any(|row| row.as_bytes() == b"waiting for cancellation");
            }
        }
        false
    })
    .await
    .unwrap();
    assert!(!task.is_finished());
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    caller.shutdown().await.unwrap();
    retry_until(TIMEOUT, async || view.sessions().await.unwrap().len() == 1)
        .await
        .unwrap();
    let timed = view
        .run_program(sleeper(), Duration::from_millis(100))
        .await
        .unwrap_err();
    assert!(matches!(timed.error, TokioError::TimedOut));
    assert!(timed.cleanup_error.is_none());
    assert_eq!(view.sessions().await.unwrap().len(), 1);
    assert!(view.session("keeper").await.unwrap().is_some());
    guard.shutdown().await.unwrap();
}

#[cfg(all(feature = "blocking", feature = "tokio"))]
#[tokio::test]
async fn real_tmux_compat_newer_client_refuses_owned_program_on_old_daemon() {
    let Some(minimum) = std::env::var_os("LIBTMUX_TEST_MINIMUM_TMUX") else {
        return;
    };
    let daemon = tokio_test::TestServer::builder()
        .tmux_executable(minimum)
        .start()
        .await
        .unwrap();
    daemon.session("keeper").await.unwrap();
    let view = daemon.server();
    assert!(
        !view
            .daemon_version()
            .await
            .unwrap()
            .has_behavior(&libtmux::since::OWNED_PROGRAM)
    );

    let modern = std::env::var_os("LIBTMUX_TEST_TMUX").unwrap_or_else(|| "tmux".into());
    let client = libtmux::tokio::Server::builder()
        .socket_path(daemon.socket_path())
        .tmux_executable(&modern)
        .build()
        .unwrap();
    if client
        .capabilities()
        .await
        .unwrap()
        .tmux_version()
        .has_behavior(&libtmux::since::OWNED_PROGRAM)
    {
        let hook = Command::new("set-hook")
            .arg("-g")
            .arg("after-new-session")
            .arg("set-option -gq @owned_program_created 1");
        assert!(view.cmd(hook).await.unwrap().success());

        let tokio_result = client.spawn_program(sleeper()).await;
        let blocking = libtmux::blocking::Server::builder()
            .socket_path(daemon.socket_path())
            .tmux_executable(modern)
            .build()
            .unwrap();
        assert!(
            blocking
                .capabilities()
                .unwrap()
                .tmux_version()
                .has_behavior(&libtmux::since::OWNED_PROGRAM)
        );
        let blocking_result = blocking.spawn_program(sleeper());

        let marker = view
            .cmd(
                Command::new("show-options")
                    .arg("-gqv")
                    .arg("@owned_program_created"),
            )
            .await
            .unwrap();
        assert!(marker.stdout().is_empty(), "no program session was created");
        assert_eq!(view.sessions().await.unwrap().len(), 1);
        assert!(
            matches!(tokio_result.unwrap_err().error, TokioError::Driver(error) if matches!(*error, libtmux::Error::UnsupportedCapability { .. }))
        );
        assert!(
            matches!(blocking_result.unwrap_err().error, BlockingError::Driver(error) if matches!(*error, libtmux::Error::UnsupportedCapability { .. }))
        );
    }
    client.shutdown().await.unwrap();
    daemon.shutdown().await.unwrap();
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_program_refuses_an_argumentless_respawn() {
    let guard = tokio_test::TestServer::new().await.unwrap();
    guard.session("keeper").await.unwrap();
    let server = guard.server();
    if server
        .daemon_version()
        .await
        .unwrap()
        .has_behavior(&libtmux::since::OWNED_PROGRAM)
    {
        let mut owner = server.spawn_program(sleeper()).await.unwrap();
        let pane = owner.pane_key().id();
        assert!(
            server
                .cmd(
                    Command::new("respawn-pane")
                        .arg("-k")
                        .arg("-t")
                        .arg(pane.as_ref())
                )
                .await
                .unwrap()
                .success()
        );
        let error = owner.cleanup().await.unwrap_err();
        assert!(matches!(error, TokioError::LostIdentity(id) if id == pane));
        drop(owner);
        assert!(server.pane_by_id(&pane).await.unwrap().is_some());
        assert!(server.session("keeper").await.unwrap().is_some());
    }
    guard.shutdown().await.unwrap();
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_cancelled_setup_reaps_after_a_waiting_creation_hook() {
    let guard = tokio_test::TestServer::new().await.unwrap();
    guard.session("keeper").await.unwrap();
    let server = guard.server();
    if !server
        .daemon_version()
        .await
        .unwrap()
        .has_behavior(&libtmux::since::OWNED_PROGRAM)
    {
        guard.shutdown().await.unwrap();
        return;
    }
    let hook = Command::new("set-hook")
        .arg("-g")
        .arg("after-new-session")
        .arg("wait-for libtmux-test-owned-setup");
    assert!(server.cmd(hook).await.unwrap().success());
    let task = tokio::spawn({
        let caller = server.clone();
        async move { caller.spawn_program(sleeper()).await }
    });

    retry_until(TIMEOUT, async || {
        server.sessions().await.unwrap().len() == 2
    })
    .await
    .unwrap();
    assert!(!task.is_finished());
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    server
        .signal_channel("libtmux-test-owned-setup")
        .await
        .unwrap();
    retry_until(TIMEOUT, async || {
        server.sessions().await.unwrap().len() == 1
    })
    .await
    .unwrap();
    assert!(server.session("keeper").await.unwrap().is_some());
    guard.shutdown().await.unwrap();
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_run_keeps_the_completion_and_owner_when_cleanup_fails() {
    let guard = blocking_test::TestServer::new().unwrap();
    let keeper = guard.session("keeper").unwrap();
    let server = guard.server();
    if server
        .daemon_version()
        .unwrap()
        .has_behavior(&libtmux::since::OWNED_PROGRAM)
    {
        let hook = Command::new("set-hook")
            .arg("-g")
            .arg("after-capture-pane")
            .arg("link-window -t keeper:7");
        assert!(server.cmd(hook).unwrap().success());
        let error = server
            .run_program(short_run(guard.socket_path().parent().unwrap()), TIMEOUT)
            .unwrap_err();
        assert_final(&error.completion.unwrap());
        let mut owner = error.program.unwrap();
        let pane = owner.pane_key().id();
        assert!(matches!(error.error, BlockingError::LostIdentity(id) if id == pane));
        assert!(matches!(owner.cleanup(), Err(BlockingError::LostIdentity(id)) if id == pane));
        assert!(server.pane_by_id(&pane).unwrap().is_some());

        keeper
            .window_at(7)
            .unwrap()
            .unwrap()
            .link()
            .unlink()
            .unwrap();
        owner.cleanup().unwrap();
        assert_eq!(server.sessions().unwrap().len(), 1);
    }
    guard.shutdown().unwrap();
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_owner_refuses_to_remove_same_ids_on_a_different_daemon() {
    use std::os::unix::fs::symlink;

    let first = tokio_test::TestServer::new().await.unwrap();
    let second = tokio_test::TestServer::new().await.unwrap();
    if !first
        .server()
        .daemon_version()
        .await
        .unwrap()
        .has_behavior(&libtmux::since::OWNED_PROGRAM)
    {
        first.shutdown().await.unwrap();
        second.shutdown().await.unwrap();
        return;
    }

    first.session("original").await.unwrap();
    second.session("replacement-base").await.unwrap();
    let replacement = second.session("replacement").await.unwrap();
    let alias = first.socket_path().with_file_name("alias");
    symlink(first.socket_path(), &alias).unwrap();
    let server = libtmux::tokio::Server::builder()
        .socket_path(&alias)
        .tmux_executable(first.server().tmux_executable())
        .build()
        .unwrap();

    let mut owner = server.spawn_program(sleeper()).await.unwrap();
    let pane = owner.pane_key().id();
    assert_eq!(&pane, replacement.panes().await.unwrap()[0].id());
    std::fs::remove_file(&alias).unwrap();
    symlink(second.socket_path(), &alias).unwrap();
    let refusal = owner.cleanup().await;
    assert!(matches!(refusal, Err(TokioError::LostIdentity(id)) if id == pane));
    drop(owner);
    assert!(second.server().pane_by_id(&pane).await.unwrap().is_some());
    std::fs::remove_file(alias).unwrap();
    first.shutdown().await.unwrap();
    second.shutdown().await.unwrap();
}
