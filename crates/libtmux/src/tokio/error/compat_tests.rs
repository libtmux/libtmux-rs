/// Pin the tmux wording that says how an option was refused.
///
/// The three answers need three different fixes, and tmux distinguishes
/// them only in stderr: every one of these exits 1. It also spells a
/// rejected value two ways, "bad value" for a flag and "value is invalid"
/// for a number, which is why the kind exists rather than the text.
#[cfg(feature = "test-support")]
#[tokio::test]
async fn real_tmux_compat_error_option_refusal_wording_is_recognized() {
    use crate::tokio::test::TestServer;
    use crate::tokio::{Error, ErrorKind, OptionErrorKind};

    let guard = TestServer::builder().start().await.expect("tmux starts");
    let server = guard.server();

    for (name, value, expected) in [
        ("no-such-option", "x", OptionErrorKind::Unknown),
        // A prefix of `status-left`, `status-left-length`, and
        // `status-left-style` on every supported release, so tmux will not
        // choose. A release that left only one of them would turn this
        // answer into a different kind, which is the point of pinning it.
        ("status-l", "x", OptionErrorKind::Ambiguous),
        ("mouse", "notabool", OptionErrorKind::BadValue),
        (
            "status-left-length",
            "notanumber",
            OptionErrorKind::BadValue,
        ),
    ] {
        let error = server
            .set_global_option(name, value)
            .await
            .expect_err("tmux refuses it");
        assert!(
            matches!(&error, Error::OptionRejected { kind, .. } if *kind == expected),
            "{name}={value} should be {expected:?}, got {error:?}",
        );
        assert_eq!(error.kind(), ErrorKind::Refused);
        assert!(!error.is_object_gone(), "a refusal is not a missing object");
    }

    guard.shutdown().await.expect("tmux fixture shuts down");
}

/// Pin the tmux wording that separates a missing target from a refusal.
///
/// `Error::refused` reads tmux's stderr because tmux exits 1 for both, so
/// this asserts against the tmux the lane is running rather than against
/// the source this was written from. Every compatibility lane runs it, so
/// a release that rewords these is a failure here rather than a silently
/// wrong `is_object_gone` in the field.
#[cfg(feature = "test-support")]
#[tokio::test]
async fn real_tmux_compat_error_missing_target_wording_is_recognized() {
    use crate::tokio::ErrorKind;
    use crate::tokio::test::TestServer;

    let guard = TestServer::builder().start().await.expect("tmux starts");
    let server = guard.server();
    let receipt = server.new_session("compat-missing").await.expect("session");
    let session = server
        .inspect_session(&receipt)
        .await
        .expect("inspect created session");

    // One live session, so tmux can resolve a current target and reports
    // the specific object it could not find.
    for (label, error) in [
        (
            "window",
            server
                .window_by_id(&"@4242".parse().expect("a window id"))
                .await
                .map(|found| assert!(found.is_none(), "the window does not exist"))
                .err(),
        ),
        (
            "pane",
            server
                .pane_by_id(&"%4242".parse().expect("a pane id"))
                .await
                .map(|found| assert!(found.is_none(), "the pane does not exist"))
                .err(),
        ),
    ] {
        assert!(error.is_none(), "a lookup reports absence, not {label}");
    }

    // A mutation against a target tmux does not have is where the wording
    // matters: it is the only signal separating this from a bad argument.
    let mut window = session.windows().await.expect("windows").remove(0);
    let doomed = session
        .new_window(crate::tokio::NewWindowOptions::new("doomed").command("sleep 300"))
        .await
        .expect("window");
    let mut stale = doomed.clone();
    doomed.kill().await.expect("the window is killed");

    let error = stale.rename("gone").await.expect_err("the window is gone");
    assert_eq!(
        error.kind(),
        ErrorKind::ObjectGone,
        "tmux 'can't find window' is recognized: {error}",
    );

    // And a refusal that is not a missing target stays a refusal, so the
    // classification is not simply calling everything gone.
    let refused = server
        .delete_buffer("never-existed")
        .await
        .expect_err("tmux has no such buffer");
    let expected = match server
        .require(
            "exact named-buffer deletion",
            crate::tokio::since::NAMED_BUFFER_IDENTITY,
        )
        .await
    {
        Ok(()) => ErrorKind::Refused,
        Err(crate::tokio::Error::UnsupportedCapability { .. }) => ErrorKind::UnsupportedVersion,
        Err(error) => panic!("feature probe failed: {error}"),
    };
    assert_eq!(refused.kind(), expected, "{refused}");

    // With no session left, tmux cannot resolve a current target and says
    // so instead, for the same request. Both wordings mean gone.
    window
        .rename("last")
        .await
        .expect("the window still exists");
    session.kill().await.expect("the session is killed");

    let error = stale
        .rename("still gone")
        .await
        .expect_err("the window is gone");
    assert_eq!(
        error.kind(),
        ErrorKind::ObjectGone,
        "tmux 'no current target' is recognized: {error}",
    );

    guard.shutdown().await.expect("tmux fixture shuts down");
}

/// Pin the tmux wording that says the server, not the request, is the
/// problem.
///
/// tmux exits 1 for a command it refused and for a command that found no
/// server, and separates them only in stderr. Reading the second as the
/// first tells a caller to fix arguments that were never the trouble.
#[cfg(feature = "test-support")]
#[tokio::test]
async fn real_tmux_compat_error_absent_server_wording_is_recognized() {
    use std::time::Duration;

    use crate::tokio::test::{TestServer, retry_until};
    use crate::tokio::{Command, ErrorKind, ServerGoneKind};

    let mut guard = TestServer::builder().start().await.expect("tmux starts");
    guard.session("compat-gone").await.expect("session");

    let killed = guard
        .server()
        .cmd(Command::new("kill-server"))
        .await
        .expect("the server is killed");
    assert!(killed.success(), "{killed:?}");

    // tmux stops answering on the socket before the kernel has a status
    // for the process behind it, so this waits for the daemon rather than
    // for a duration.
    retry_until(Duration::from_secs(5), async || {
        !guard.daemon_state().is_running()
    })
    .await
    .expect("the daemon exits");

    for (operation, error) in [
        (
            "generation",
            guard
                .server()
                .generation()
                .await
                .expect_err("there is no daemon"),
        ),
        (
            "sessions",
            guard
                .server()
                .sessions()
                .await
                .expect_err("there are no sessions to list"),
        ),
        (
            "windows",
            guard
                .server()
                .windows()
                .await
                .expect_err("there are no windows to list"),
        ),
        (
            "panes",
            guard
                .server()
                .panes()
                .await
                .expect_err("there are no panes to list"),
        ),
    ] {
        assert_eq!(
            error.kind(),
            ErrorKind::ServerGone,
            "{operation}: tmux 'no server running' is recognized: {error}",
        );
        assert!(
            matches!(&error, crate::tokio::Error::ServerGone { kind, .. } if *kind == ServerGoneKind::NotRunning),
            "{operation}: the absence is named: {error:?}",
        );
        assert!(
            !error.is_object_gone(),
            "{operation}: an absent server is not a missing object: {error}",
        );
    }

    guard.shutdown().await.expect("tmux fixture shuts down");
}
/// Pin the half of tmux's answer that says how much a miss proves.
///
/// tmux echoes back the part of a target it could not resolve, and drops
/// the session from it when that part is a coordinate. `Error::refused`
/// reads the sigil on what comes back to tell a place from an object, so a
/// release that echoed the whole target, or that stripped the sigil, would
/// change what `is_object_gone` answers -- and that is the predicate a
/// caller consults before discarding a handle. Asserted against whichever
/// tmux the lane is running.
#[cfg(feature = "test-support")]
#[tokio::test]
async fn real_tmux_compat_a_coordinate_miss_is_not_an_object_miss() {
    use crate::tokio::test::TestServer;

    let guard = TestServer::builder().start().await.expect("tmux starts");
    let server = guard.server();
    let receipt = server.new_session("compat-echo").await.expect("session");
    let session = server
        .inspect_session(&receipt)
        .await
        .expect("inspect created session");

    for (case, target, gone) in [
        (
            "unoccupied coordinate",
            format!("{}:9", session.id()),
            false,
        ),
        (
            "unissued window ID",
            format!("{}:@4242", session.id()),
            true,
        ),
    ] {
        let result = server
            .cmd(
                crate::tokio::Command::new("unlink-window")
                    .arg("-t")
                    .arg(target.clone()),
            )
            .await
            .expect("the command runs");
        assert!(!result.success(), "{case} must reject unlink-window");

        let error = crate::tokio::Error::refused(
            "unlink-window",
            result.exit_code(),
            result.stderr_lossy().into_owned(),
            Some(std::ffi::OsStr::new(&target)),
        );
        assert_eq!(
            error.is_object_gone(),
            gone,
            "{case} must have the expected object-gone classification",
        );
    }

    guard.shutdown().await.expect("tmux fixture shuts down");
}
