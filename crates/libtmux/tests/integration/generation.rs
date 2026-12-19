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
        let original = old.session("original")$(.$wait)??;
        let other = new.session("replacement")$(.$wait)??;
        let first = original.panes()$(.$wait)??.remove(0);
        let second = other.panes()$(.$wait)??.remove(0);
        assert_eq!(first.id(), second.id());
        let before = first.key().generation();
        let after = second.key().generation();
        assert_ne!(before, after);

        let root = old.socket_path().parent().ok_or("missing fixture directory")?;
        let dir = tempfile::tempdir_in(root)?;
        let client = dir.path().join("client");
        let socket = client.with_extension("socket");
        let next = client.with_extension("next");
        let log = client.with_extension("refuse");
        symlink(old.socket_path(), &socket)?;
        install_executable(&client, CLIENT)?;
        let server = Server::builder().socket_path(&socket).tmux_executable(client).build()?;
        let session = server.session_by_id(original.id())$(.$wait)??.ok_or("missing session")?;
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
        ];
        if tracks_failures {
            let marker = || Command::new("show-options").arg("-gqv").arg("@read-error");
            assert!(new.server().cmd(marker())$(.$wait)??.stdout().is_empty());
            let invalid = Command::new("if-shell").arg("-F").arg("0").arg("").arg("}");
            assert!(!new.server().cmd(invalid)$(.$wait)??.success());
            assert_eq!(new.server().cmd(marker())$(.$wait)??.stdout(), b"ran\n");
        }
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
fn assert_mismatch<T: std::fmt::Debug>(
    result: &Result<Option<T>, Error>,
    command: &str,
    field: &str,
) {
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
        let other = fixture.session("other")$(.$wait)??;
        let root = fixture.socket_path().parent().ok_or("missing fixture directory")?;
        let dir = tempfile::tempdir_in(root)?;
        let client = dir.path().join("client");
        let cache = client.with_extension("cache");
        let pane_rows = client.with_extension("panes");
        install_executable(&client, CLIENT)?;
        let server = Server::builder().socket_path(fixture.socket_path()).tmux_executable(client).build()?;
        let session = server.session_by_id(other.id())$(.$wait)??.ok_or("missing session")?;
        let pane = session.panes()$(.$wait)??.remove(0);

        // Replay one genuine row per command against a different lookup on the same daemon.
        std::fs::write(cache, "")?;
        let saved = server.session_by_id(source.id())$(.$wait)??.ok_or("missing session")?;
        let first = saved.panes()$(.$wait)??.remove(0);
        let window = server.window_by_id(first.window_id())$(.$wait)??.ok_or("missing window")?;
        let session_by_id = server.session_by_id(session.id())$(.$wait)?;
        let session_by_key = server.session_by_key(session.key())$(.$wait)?;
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
