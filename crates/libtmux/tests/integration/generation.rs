//! A read may encounter a different daemon at any subprocess boundary.

use std::os::unix::fs::symlink;

use libtmux::{Command, Error, ErrorKind};

pub(super) const CLIENT: &str = r#"#!/bin/sh
set -eu
case "$*" in
  *list-sessions*)
    rows=$0.sessions
    if test -f "$0.reads"; then echo read >> "$0.reads"; fi ;;
  *list-windows*) rows=$0.windows ;;
  *list-panes*) rows=$0.panes ;;
  *) rows= ;;
esac
if test -n "$rows" && test -f "$0.cache"; then
  if ! test -f "$rows"; then
    "${LIBTMUX_TEST_TMUX:-tmux}" "$@" > "$rows"
  fi
  cat "$rows"
  exit 0
fi
case "$*" in
  *"capture-pane -p -t "*)
    if test -L "$0.next"; then
      mv -f "$0.next" "$0.socket"
    fi ;;
  *list-sessions*|*libtmux-pane:*)
    if test -L "$0.next" && test -f "$0.after"; then
      code=0
      "${LIBTMUX_TEST_TMUX:-tmux}" "$@" || code=$?
      mv -f "$0.next" "$0.socket"
      exit "$code"
    fi
    if test -f "$0.missing"; then
      cat "$0.missing" >&2
      exit 1
    fi
    if test -f "$0.refuse"; then
      echo read >> "$0.refuse"
      echo 'syntax error' >&2
      exit 1
    fi ;;
  *libtmux-generation:*)
    if test -f "$0.refuse"; then
      echo probe >> "$0.refuse"
    fi ;;
esac
exec "${LIBTMUX_TEST_TMUX:-tmux}" "$@"
"#;

macro_rules! switched_reads {
    ($client:ident $(.$wait:ident)?) => {{
        use libtmux::$client::{CaptureOptions, Server, test::{TestServer, install_executable}};

        let old = TestServer::new()$(.$wait)??;
        let new = TestServer::new()$(.$wait)??;
        let root = old.socket_path().parent().ok_or("missing fixture directory")?;
        let dir = tempfile::tempdir_in(root)?;
        let client = dir.path().join("client");
        let socket = client.with_extension("socket");
        let next = client.with_extension("next");
        let log = client.with_extension("refuse");
        symlink(old.socket_path(), &socket)?;
        install_executable(&client, CLIENT)?;
        let server = Server::builder().socket_path(&socket).tmux_executable(client).build()?;
        let original = server.new_session_handle("original")$(.$wait)??;
        let other = new.session("replacement")$(.$wait)??;
        let first = original.panes()$(.$wait)??.remove(0);
        let second = other.panes()$(.$wait)??.remove(0);
        assert_eq!(first.id(), second.id());
        let before = first.key().generation();
        let after = second.key().generation();
        assert_ne!(before, after);

        let receipt = original.creation_receipt().ok_or("missing receipt")?;
        assert_eq!(receipt.pane(), first.key());
        let session = server.session_by_id(original.id())$(.$wait)??.ok_or("missing session")?;
        assert_eq!(session, original);
        assert!(session.creation_receipt().is_none());
        let reused = server.find_or_create_session("original")$(.$wait)??;
        assert_eq!(&reused.session_key(), session.key());
        let pane = server.pane_by_id(first.id())$(.$wait)??.ok_or("missing pane")?;
        let window = pane.window()$(.$wait)??.ok_or("missing window")?;

        std::fs::write(&log, "")?;
        let raw = session.cmd(Command::new("list-sessions"))$(.$wait)??;
        let listing = session.refreshed()$(.$wait)?.unwrap_err();
        let metadata = pane.capture()$(.$wait)?.unwrap_err();
        assert_eq!(raw.exit_code(), Some(1));
        assert_eq!(raw.stderr(), b"syntax error\n");
        assert!(matches!(listing, Error::CommandFailed { stderr, .. } if stderr == "syntax error\n"));
        assert_eq!(metadata.kind(), ErrorKind::Decode);
        assert_eq!(std::fs::read_to_string(&log)?, "read\nread\nread\n");
        std::fs::remove_file(&log)?;

        let missing = log.with_extension("missing");
        for reply in ["can't find pane: %999\n", "can't find window: @0\n"] {
            std::fs::write(&missing, reply)?;
            assert_eq!(pane.capture()$(.$wait)?.unwrap_err().kind(), ErrorKind::Decode, "{reply}");
            assert_eq!(pane.wait_for_exit(std::time::Duration::ZERO)$(.$wait)?.unwrap_err().kind(), ErrorKind::Decode, "{reply}");
        }
        std::fs::remove_file(missing)?;

        let hook = Command::new("set-hook").arg("-g").arg("command-error")
            .arg("set-option -g @read-error ran");
        let tracks_failures = new.server().cmd(hook)$(.$wait)??.success();
        let joined = CaptureOptions::history().join_wrapped();
        assert!(!pane.capture_with(joined)$(.$wait)??.is_empty());

        // Switch after the first live observation and before the next poll.
        let after_read = log.with_extension("after");
        std::fs::write(&after_read, "")?;
        symlink(new.socket_path(), &next)?;
        let between = pane.wait_for_exit(std::time::Duration::from_secs(5))$(.$wait)?.unwrap_err();
        assert!(!next.is_symlink());
        std::fs::remove_file(after_read)?;
        std::fs::remove_file(&socket)?;
        symlink(old.socket_path(), &socket)?;

        // The wrapper switches sockets after metadata and before capture.
        symlink(new.socket_path(), &next)?;
        let during = pane.capture()$(.$wait)?.unwrap_err();
        assert!(!next.is_symlink());
        std::fs::remove_file(&socket)?;
        symlink(old.socket_path(), &socket)?;
        symlink(new.socket_path(), &next)?;
        let during_joined = pane.capture_with(joined)$(.$wait)?.unwrap_err();
        assert!(!next.is_symlink());
        let failures = [
            between,
            during,
            during_joined,
            pane.capture()$(.$wait)?.unwrap_err(),
            pane.capture_with(joined)$(.$wait)?.unwrap_err(),
            pane.wait_for_exit(std::time::Duration::ZERO)$(.$wait)?.unwrap_err(),
            pane.refreshed()$(.$wait)?.unwrap_err(),
            window.refreshed()$(.$wait)?.unwrap_err(),
            session.refreshed()$(.$wait)?.unwrap_err(),
            server.session_by_key(&reused.session_key())$(.$wait)?.unwrap_err(),
            server.inspect_session(receipt)$(.$wait)?.unwrap_err(),
        ];
        if tracks_failures {
            let marker = || Command::new("show-options").arg("-gqv").arg("@read-error");
            assert!(new.server().cmd(marker())$(.$wait)??.stdout().is_empty());
            let invalid = Command::new("if-shell").arg("-F").arg("0").arg("").arg("}");
            assert!(!new.server().cmd(invalid)$(.$wait)??.success());
            assert_eq!(new.server().cmd(marker())$(.$wait)??.stdout(), b"ran\n");
            let reset = Command::new("set-option").arg("-gu").arg("@read-error");
            assert!(new.server().cmd(reset)$(.$wait)??.success());
        }
        assert_eq!(original.id(), other.id());
        let stale_receipt = server.kill_created_session(receipt)$(.$wait)?.unwrap_err();
        let stale_kill = original.kill()$(.$wait)?.unwrap_err();
        assert!(stale_receipt.is_object_gone(), "{stale_receipt:?}");
        assert!(!stale_receipt.is_transient(), "{stale_receipt:?}");
        assert_eq!(stale_receipt.operation_effect(), Some(libtmux::Effect::NotSubmitted), "{stale_receipt:?}");
        assert!(matches!(
            stale_receipt,
            Error::OperationFailure { ref source, .. }
                if matches!(source.as_ref(), Error::ServerGenerationChanged { expected, found }
                    if *expected == before && *found == after)
        ), "{stale_receipt:?}");
        assert!(stale_kill.is_object_gone(), "{stale_kill:?}");
        assert!(!stale_kill.is_transient(), "{stale_kill:?}");
        assert!(matches!(stale_kill, Error::ServerGenerationChanged { expected, found }
            if expected == before && found == after), "{stale_kill:?}");
        if tracks_failures {
            let marker = || Command::new("show-options").arg("-gqv").arg("@read-error");
            assert!(new.server().cmd(marker())$(.$wait)??.stdout().is_empty());
        }
        assert_eq!(other.refreshed()$(.$wait)??.key(), other.key());
        server.shutdown()$(.$wait)??;
        dir.close()?;
        old.shutdown()$(.$wait)??;
        new.shutdown()$(.$wait)??;
        for error in failures {
            assert!(error.is_object_gone(), "{error:?}");
            assert!(matches!(error, Error::ServerGenerationChanged { expected, found }
                if expected == before && found == after), "{error:?}");
        }
    }};
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_classifies_the_daemon_that_answered_the_read() -> Result<(), Box<dyn std::error::Error>>
{
    switched_reads!(blocking);
    Ok(())
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_classifies_the_daemon_that_answered_the_read()
-> Result<(), Box<dyn std::error::Error>> {
    switched_reads!(tokio.await);
    Ok(())
}

#[track_caller]
fn assert_mismatch<T: std::fmt::Debug>(result: &Result<T, Error>, command: &str, field: &str) {
    assert!(
        matches!(result, Err(Error::DecodeListing { list_command, detail, .. })
            if *list_command == command && detail.row() == Some(0)
                && detail.field_name() == Some(field)),
        "expected a mismatch on {command} {field}, got {result:?}",
    );
}

macro_rules! mismatched_lookup {
    ($client:ident $(.$wait:ident)?) => {{
        use libtmux::$client::{Server, test::{TestServer, install_executable}};

        let fixture = TestServer::new()$(.$wait)??;
        let source = fixture.session("source")$(.$wait)??;
        let other = fixture.server().new_session("other")$(.$wait)??;
        let root = fixture.socket_path().parent().ok_or("missing fixture directory")?;
        let dir = tempfile::tempdir_in(root)?;
        let client = dir.path().join("client");
        let cache = client.with_extension("cache");
        let pane_rows = client.with_extension("panes");
        install_executable(&client, CLIENT)?;
        let server = Server::builder().socket_path(fixture.socket_path()).tmux_executable(client).build()?;
        let session = server.session_by_id(&other.session())$(.$wait)??.ok_or("missing session")?;
        let pane = session.panes()$(.$wait)??.remove(0);

        // Replay one genuine row per command against a different lookup on the same daemon.
        std::fs::write(cache, "")?;
        let saved = server.session_by_id(source.id())$(.$wait)??.ok_or("missing session")?;
        let first = saved.panes()$(.$wait)??.remove(0);
        let window = server.window_by_id(first.window_id())$(.$wait)??.ok_or("missing window")?;
        let session_by_id = server.session_by_id(session.id())$(.$wait)?;
        let session_by_key = server.session_by_key(session.key())$(.$wait)?;
        let inspected = server.inspect_session(&other)$(.$wait)?;
        let pane_by_id = server.pane_by_id(pane.id())$(.$wait)?;
        let pane_by_key = server.pane_by_key(pane.key())$(.$wait)?;
        let window_by_id = server.window_by_id(pane.window_id())$(.$wait)?;
        let window_at = saved.window_at(window.index() + 1)$(.$wait)?;
        let pane_at = window.pane_at(first.index() + 1)$(.$wait)?;

        // Pane::window projects a window from list-panes.
        std::fs::remove_file(pane_rows)?;
        let actual = first.window()$(.$wait)??.ok_or("missing pane window")?;
        assert_eq!(actual.id(), window.id());
        let containing_window = pane.window()$(.$wait)?;
        dir.close()?;
        fixture.shutdown()$(.$wait)??;

        assert_mismatch(&session_by_id, "list-sessions", "session_id");
        assert_mismatch(&session_by_key, "list-sessions", "session_id");
        assert_mismatch(&inspected, "list-sessions", "session_id");
        assert_mismatch(&pane_by_id, "list-panes", "pane_id");
        assert_mismatch(&pane_by_key, "list-panes", "pane_id");
        assert_mismatch(&window_by_id, "list-windows", "window_id");
        assert_mismatch(&window_at, "list-windows", "window_index");
        assert_mismatch(&pane_at, "list-panes", "pane_index");
        assert_mismatch(&containing_window, "list-panes", "pane_id");
    }};
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_rejects_an_unrelated_lookup_row() -> Result<(), Box<dyn std::error::Error>> {
    mismatched_lookup!(blocking);
    Ok(())
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_rejects_an_unrelated_lookup_row() -> Result<(), Box<dyn std::error::Error>> {
    mismatched_lookup!(tokio.await);
    Ok(())
}

#[track_caller]
fn acknowledged(error: &Error) -> Result<&libtmux::CreatedSession, &'static str> {
    assert_eq!(error.operation_effect(), Some(libtmux::Effect::Created));
    assert_eq!(error.kind(), ErrorKind::PartialEffect);
    assert!(!error.is_transient());
    error.creation_receipt().ok_or("lost acknowledged session")
}

macro_rules! persistent_session {
    ($client:ident $(.$wait:ident, $asynchronous:ident)?) => {{
        use libtmux::$client::{Server, test::{TestServer, install_executable}};

        let fixture = TestServer::new()$(.$wait)??;
        let root = fixture.socket_path().parent().ok_or("missing fixture directory")?;
        let dir = tempfile::tempdir_in(root)?;
        let client = dir.path().join("client");
        let refuse = client.with_extension("refuse");
        install_executable(&client, CLIENT)?;
        let server = Server::builder().socket_path(fixture.socket_path()).tmux_executable(client).build()?;

        server.set_hook("after-new-session", "rename-session -t requested renamed")$(.$wait)??;
        let renamed = server.new_session_handle("requested")$(.$wait)??;
        server.unset_hook("after-new-session")$(.$wait)??;
        assert_eq!(renamed.name().as_bytes(), b"renamed");
        let receipt = renamed.creation_receipt().ok_or("missing receipt")?;
        assert_eq!(&receipt.session_key(), renamed.key());
        let lookup = server.session_by_key(renamed.key())$(.$wait)??.ok_or("missing session")?;
        assert_eq!(lookup, renamed);
        assert!(lookup.creation_receipt().is_none());

        let duplicate = server.new_session_handle("renamed")$(.$wait)?.unwrap_err();
        assert_eq!(duplicate.operation_effect(), Some(libtmux::Effect::Unknown));
        assert!(duplicate.creation_receipt().is_none());
        assert!(!duplicate.is_transient());

        server.set_hook("after-new-session", "select-pane -t %4294967295")$(.$wait)??;
        let hook = server.new_session_handle("hook")$(.$wait)?.unwrap_err();
        server.unset_hook("after-new-session")$(.$wait)??;
        let created = acknowledged(&hook)?;
        assert!(matches!(hook.operation_error(), Some(libtmux_core::Error::CreationFollowup { .. })));
        server.kill_created_session(created)$(.$wait)??;
        let gone = server.inspect_session(created)$(.$wait)?.unwrap_err();
        assert!(gone.is_object_gone());
        assert!(gone.creation_receipt().is_none());

        // The same refused listing is a read failure alone and a partial effect after creation.
        std::fs::write(&refuse, "")?;
        let read = server.inspect_session(receipt)$(.$wait)?.unwrap_err();
        assert!(matches!(read, Error::CommandFailed { .. }));
        assert!(read.creation_receipt().is_none());
        server.set_hook("after-new-session", "rename-session -t persistent recovered")$(.$wait)??;
        let failure = server.new_session_handle("persistent")$(.$wait)?.unwrap_err();
        server.unset_hook("after-new-session")$(.$wait)??;
        let scoped = server.with_session("scoped", $($asynchronous)? |_| Ok(()))$(.$wait)?.unwrap_err();
        std::fs::remove_file(&refuse)?;
        let rolled_back = acknowledged(&scoped)?;
        assert!(server.session_by_key(&rolled_back.session_key())$(.$wait)??.is_none());
        let retained = acknowledged(&failure)?;
        let recovered = fixture.server().inspect_session(retained)$(.$wait)??;
        assert_eq!(recovered.name().as_bytes(), b"recovered");
        assert_eq!(recovered.creation_receipt(), Some(retained));
        let mut copy = recovered.clone();
        assert_eq!(copy.creation_receipt(), Some(retained));
        copy.refresh()$(.$wait)??;
        assert_eq!(copy.creation_receipt(), Some(retained));
        fixture.server().kill_created_session(retained)$(.$wait)??;
        assert!(server.session_by_key(recovered.key())$(.$wait)??.is_none());

        server.set_hook("after-new-session", "kill-session -t vanished")$(.$wait)??;
        let both = server.with_session("vanished", $($asynchronous)? |_| Ok(()))$(.$wait)?.unwrap_err();
        server.unset_hook("after-new-session")$(.$wait)??;
        let Error::OperationAndCleanup { primary, cleanup } = both else {
            return Err(format!("missing rollback failure: {both:?}").into());
        };
        acknowledged(&primary)?;
        assert!(cleanup.is_object_gone(), "{cleanup:?}");
        renamed.kill()$(.$wait)??;
        server.shutdown()$(.$wait)??;
        dir.close()?;
        fixture.shutdown()$(.$wait)??;
    }};
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_persistent_session_retains_creation_evidence() -> Result<(), Box<dyn std::error::Error>>
{
    persistent_session!(blocking);
    Ok(())
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_persistent_session_retains_creation_evidence()
-> Result<(), Box<dyn std::error::Error>> {
    persistent_session!(tokio.await, async);
    Ok(())
}

#[cfg(all(feature = "blocking", feature = "tokio"))]
#[tokio::test]
async fn each_driver_can_inspect_the_other_drivers_session_receipt()
-> Result<(), Box<dyn std::error::Error>> {
    let fixture = libtmux::tokio::test::TestServer::new().await?;
    let asynchronous = fixture.server();
    let blocking = libtmux::blocking::Server::builder()
        .socket_path(fixture.socket_path())
        .tmux_executable(asynchronous.tmux_executable())
        .build()?;
    let first = blocking.new_session("first")?;
    let second = asynchronous.new_session("second").await?;
    let live = asynchronous.inspect_session(&first).await?;
    assert_eq!(live.creation_receipt(), Some(&first));
    assert_eq!(live.key(), &first.session_key());
    let other = blocking.inspect_session(&second)?;
    assert_eq!(other.creation_receipt(), Some(&second));
    assert_eq!(other.key(), &second.session_key());
    blocking.shutdown()?;
    fixture.shutdown().await?;
    Ok(())
}

macro_rules! stale_cleanup_diagnostics {
    ($client:ident $(.$wait:ident)?) => {{
        use libtmux::$client::{Server, SplitDirection, test::TestServer};

        let old = TestServer::new()$(.$wait)??;
        let new = TestServer::new()$(.$wait)??;
        let root = old.socket_path().parent().ok_or("missing fixture directory")?;
        let dir = tempfile::tempdir_in(root)?;
        let socket = dir.path().join("swap.socket");
        let next = dir.path().join("swap.next");
        symlink(old.socket_path(), &socket)?;

        let server = Server::builder().socket_path(&socket).build()?;
        let original = server.new_session_handle("original")$(.$wait)??;
        let window = original.new_window("extra")$(.$wait)??;
        let pane = window.split(SplitDirection::Right)$(.$wait)??;
        let session_receipt = original.creation_receipt().ok_or("missing session receipt")?.clone();
        let window_receipt = window.creation_receipt().ok_or("missing window receipt")?.clone();
        let pane_receipt = pane.creation_receipt().ok_or("missing pane receipt")?.clone();

        // Populate a replacement daemon reusing $0, @0 and %0.
        let repl_session = new.session("replacement")$(.$wait)??;
        let repl_window = repl_session.new_window("repl-extra")$(.$wait)??;
        let repl_pane = repl_window.split(SplitDirection::Right)$(.$wait)??;
        assert_eq!(session_receipt.session(), *repl_session.id());
        assert_eq!(window_receipt.window(), *repl_window.id());
        assert_eq!(&pane_receipt.pane().id(), repl_pane.id());

        let before = session_receipt.generation();
        let after = repl_session.key().generation();
        assert_ne!(before, after);

        let tracks_failures = new
            .server()
            .cmd(
                Command::new("set-hook")
                    .arg("-g")
                    .arg("command-error")
                    .arg("set-option -g @mut-error ran"),
            )$(.$wait)??
            .success();

        // Swap the socket alias to the replacement daemon.
        symlink(new.socket_path(), &next)?;
        std::fs::rename(&next, &socket)?;

        let stale_s_receipt = server.kill_created_session(&session_receipt)$(.$wait)?.unwrap_err();
        let stale_w_receipt = server.kill_created_window(&window_receipt)$(.$wait)?.unwrap_err();
        let stale_p_receipt = server.kill_created_pane(&pane_receipt)$(.$wait)?.unwrap_err();
        let stale_s_handle = original.kill()$(.$wait)?.unwrap_err();
        let stale_w_handle = window.kill()$(.$wait)?.unwrap_err();
        let stale_p_handle = pane.kill()$(.$wait)?.unwrap_err();

        // Stale session receipt wraps ServerGenerationChanged with Effect::NotSubmitted.
        assert!(stale_s_receipt.is_object_gone(), "{stale_s_receipt:?}");
        assert!(!stale_s_receipt.is_transient(), "{stale_s_receipt:?}");
        assert_eq!(
            stale_s_receipt.operation_effect(),
            Some(libtmux::Effect::NotSubmitted),
            "{stale_s_receipt:?}"
        );
        assert!(
            matches!(
                stale_s_receipt,
                Error::OperationFailure { ref source, .. }
                    if matches!(source.as_ref(), Error::ServerGenerationChanged { expected, found }
                        if *expected == before && *found == after)
            ),
            "{stale_s_receipt:?}"
        );

        for error in [
            stale_w_receipt,
            stale_p_receipt,
            stale_s_handle,
            stale_w_handle,
            stale_p_handle,
        ] {
            assert!(error.is_object_gone(), "{error:?}");
            assert!(!error.is_transient(), "{error:?}");
            assert!(
                matches!(
                    error,
                    Error::ServerGenerationChanged { expected, found }
                        if expected == before && found == after
                ),
                "{error:?}"
            );
        }

        // Replacement objects survived and command-error never fired.
        assert_eq!(repl_session.refreshed()$(.$wait)??.name(), "replacement");
        assert_eq!(repl_window.refreshed()$(.$wait)??.id(), &window_receipt.window());
        assert_eq!(repl_pane.refreshed()$(.$wait)??.id(), &pane_receipt.pane().id());
        if tracks_failures {
            let marker = Command::new("show-options").arg("-gqv").arg("@mut-error");
            assert!(new.server().cmd(marker)$(.$wait)??.stdout().is_empty());
        }

        // On the original daemon, a real refusal (failing after-kill-pane hook)
        // must never be misclassified as ServerGenerationChanged.
        let same_client = Server::builder().socket_path(old.socket_path()).build()?;
        let same_session = same_client.new_session_handle("hooked")$(.$wait)??;
        let same_pane = same_session.panes()$(.$wait)??.remove(0);
        let hook_set = same_client
            .cmd(
                Command::new("set-hook")
                    .arg("-g")
                    .arg("after-kill-pane")
                    .arg("select-pane -t %4294967295"),
            )$(.$wait)??;
        assert!(hook_set.success(), "{hook_set:?}");
        let refused = same_pane.kill()$(.$wait)?.unwrap_err();
        assert!(
            matches!(
                refused,
                Error::ObjectGone {
                    kind: libtmux::ObjectKind::Pane,
                    ref id,
                    ..
                } if id == "%4294967295"
            ),
            "expected ObjectGone for missing hook target, got: {refused:?}"
        );
        assert_eq!(refused.kind(), ErrorKind::ObjectGone, "{refused:?}");
        let hook_unset = same_client
            .cmd(Command::new("set-hook").arg("-gu").arg("after-kill-pane"))$(.$wait)??;
        assert!(hook_unset.success(), "{hook_unset:?}");

        same_client.shutdown()$(.$wait)??;
        server.shutdown()$(.$wait)??;
        dir.close()?;
        old.shutdown()$(.$wait)??;
        new.shutdown()$(.$wait)??;
    }};
}

macro_rules! same_daemon_gone_receipts {
    ($client:ident $(.$wait:ident)?) => {{
        use libtmux::$client::test::TestServer;

        let fixture = TestServer::new()$(.$wait)??;
        let server = fixture.server();
        let session = fixture.session("gone-receipts")$(.$wait)??;
        let window = server.new_window(session.key(), "temp")$(.$wait)??;
        let pane = server.split_pane(
            window.pane(),
            libtmux::SplitPane::new(libtmux::SplitDirection::Below),
        )$(.$wait)??;

        server.kill_created_pane(&pane)$(.$wait)??;
        let pane_gone = server.kill_created_pane(&pane)$(.$wait)?.unwrap_err();
        assert!(pane_gone.is_object_gone(), "{pane_gone:?}");
        assert!(
            matches!(
                pane_gone,
                Error::ObjectGone {
                    kind: libtmux::ObjectKind::Pane,
                    ..
                }
            ),
            "{pane_gone:?}"
        );

        server.kill_created_window(&window)$(.$wait)??;
        let window_gone = server.kill_created_window(&window)$(.$wait)?.unwrap_err();
        assert!(window_gone.is_object_gone(), "{window_gone:?}");
        assert!(
            matches!(
                window_gone,
                Error::ObjectGone {
                    kind: libtmux::ObjectKind::Window,
                    ..
                }
            ),
            "{window_gone:?}"
        );

        fixture.shutdown()$(.$wait)??;
    }};
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_kill_created_window_and_pane_report_object_gone()
-> Result<(), Box<dyn std::error::Error>> {
    same_daemon_gone_receipts!(blocking);
    Ok(())
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_kill_created_window_and_pane_report_object_gone()
-> Result<(), Box<dyn std::error::Error>> {
    same_daemon_gone_receipts!(tokio.await);
    Ok(())
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_stale_cleanup_reports_generation_change() -> Result<(), Box<dyn std::error::Error>> {
    stale_cleanup_diagnostics!(blocking);
    Ok(())
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_stale_cleanup_reports_generation_change() -> Result<(), Box<dyn std::error::Error>> {
    stale_cleanup_diagnostics!(tokio.await);
    Ok(())
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn cancelling_persistent_session_inspection_leaves_cleanup_to_the_caller()
-> Result<(), Box<dyn std::error::Error>> {
    use libtmux::tokio::{
        ChannelWait,
        test::{TestServer, scaled},
    };
    use std::time::Duration;

    let fixture = TestServer::new().await?;
    let server = fixture.server();
    server
        .set_hook(
            "after-list-sessions",
            "wait-for -S inspecting ; wait-for resume",
        )
        .await?;
    let creator = server.clone();
    let task = tokio::spawn(async move { creator.new_session_handle("survivor").await });
    let started = server
        .wait_for_channel("inspecting", scaled(Duration::from_secs(3)))
        .await?;
    task.abort();
    let aborted = task.await;
    server.signal_channel("resume").await?;
    server.unset_hook("after-list-sessions").await?;
    assert_eq!(started, ChannelWait::Signalled);
    assert!(aborted.unwrap_err().is_cancelled());
    server
        .session("survivor")
        .await?
        .ok_or("lost persistent session")?
        .kill()
        .await?;
    fixture.shutdown().await?;
    Ok(())
}
