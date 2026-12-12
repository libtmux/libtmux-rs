//! Detached session creation and exact reuse through both native clients.

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt as _;

use libtmux::{Command, Effect, ErrorKind, NewSession, SessionOutcome, TmuxArg};

type TestResult = Result<(), Box<dyn std::error::Error>>;

macro_rules! exact_session {
    ($client:ident $(.$wait:ident)?) => {{
        let fixture = libtmux::$client::test::TestServer::new()$(.$wait)??;
        let server = fixture.server();
        let longer = fixture.session("workbench")$(.$wait)??;
        let hook = Command::new("set-hook").arg("-g").arg("command-error")
            .arg("set-option -g @creation-error ran");
        let tracks_errors = server.cmd(hook)$(.$wait)??.success();
        let work = server.find_or_create_session("work")$(.$wait)??;
        assert_ne!(&work.session_key(), longer.key());
        assert!(matches!(work, SessionOutcome::Created(_)));
        for name in ["$0", "work*", "work#1", "work#[2]", "work##[2]", "#[fg=red]"] {
            let existing = server.find_or_create_session(name)$(.$wait)??;
            assert!(matches!(existing, SessionOutcome::Created(_)));
            let found = server.find_or_create_session(name)$(.$wait)??;
            assert_eq!(found, SessionOutcome::Reused(existing.session_key()));
            let handle = server.session_by_key(&found.session_key())$(.$wait)??.ok_or("missing session")?;
            assert_eq!(handle.name().as_bytes(), name.as_bytes());
        }

        let name = r#"work##{session_id},#(printf abc)}%Y "x";"#;
        let value = OsStr::from_bytes(b"line\n$HOME \xff;");
        // Some releases escape values in show-environment. Compare with an
        // assignment sent directly as argv to the same daemon.
        longer.set_environment("EXAMPLE", value)$(.$wait)??;
        let expected = longer.environment("EXAMPLE")$(.$wait)??.ok_or("missing value")?;
        let request = NewSession::new(name)
            .window_name("only#1")
            .environment("EXAMPLE", value)
            .command("exec cat");
        let first = server.find_or_create_session(request)$(.$wait)??;
        let SessionOutcome::Created(created) = first else {
            return Err("missing creation receipt".into());
        };
        let session = server.inspect_session(&created)$(.$wait)??;
        assert_eq!(session.name().as_bytes(), name.as_bytes());
        assert!(!session.is_attached());
        let pane = session.panes()$(.$wait)??.remove(0);
        assert_eq!(pane.key(), created.pane());

        let reuse = NewSession::new(name)
            .window_name("ignored")
            .environment("EXAMPLE", "changed")
            .command("exit 1");
        let second = server.find_or_create_session(reuse)$(.$wait)??;
        assert_eq!(second, SessionOutcome::Reused(created.session_key()));
        let after = server.session_by_key(&second.session_key())$(.$wait)??.ok_or("missing session")?;
        assert!(!after.is_attached());
        let windows = after.windows()$(.$wait)??;
        assert_eq!(windows.len(), 1);
        assert_eq!(windows[0].name().as_bytes(), b"only#1");
        let panes = after.panes()$(.$wait)??;
        assert_eq!(panes.len(), 1);
        assert_eq!(panes[0].key(), pane.key());
        assert_eq!(panes[0].pid(), pane.pid());
        assert_eq!(after.environment("EXAMPLE")$(.$wait)??, Some(expected));

        server.kill_created_session(&created)$(.$wait)??;
        let replacement = fixture.session(name)$(.$wait)??;
        assert_ne!(replacement.key(), &second.session_key());
        assert!(server.session_by_key(&second.session_key())$(.$wait)??.is_none());
        if tracks_errors {
            let marker = || Command::new("show-options").arg("-gqv").arg("@creation-error");
            assert!(server.cmd(marker())$(.$wait)??.stdout().is_empty());
            let invalid = Command::new("if-shell").arg("-F").arg("0").arg("").arg("}");
            assert!(!server.cmd(invalid)$(.$wait)??.success());
            assert_eq!(server.cmd(marker())$(.$wait)??.stdout(), b"ran\n");
        }

        for request in [
            NewSession::new(TmuxArg::format("work")),
            NewSession::new("a.b"),
            NewSession::new("a:b"),
            NewSession::new("bad\\name"),
            NewSession::new("bad$var"),
            NewSession::new("bad\nname"),
            NewSession::new(OsStr::from_bytes(b"bad\xff")),
            NewSession::new(""),
            NewSession::new("nul").command("not\0valid"),
        ] {
            let error = server.find_or_create_session(request)$(.$wait)?.unwrap_err();
            assert_eq!(error.kind(), ErrorKind::InvalidInput);
            assert_eq!(error.operation_effect(), Some(Effect::NotSubmitted));
        }
        let hook = Command::new("set-hook")
            .arg("-g")
            .arg("after-new-session")
            .arg("select-pane -t %4294967295");
        assert!(server.cmd(hook)$(.$wait)??.success());
        let error = server.find_or_create_session("hooked")$(.$wait)?.unwrap_err();
        assert_eq!(error.operation_effect(), Some(Effect::Created));
        let receipt = error.creation_receipt().ok_or("lost creation evidence")?;
        assert_eq!(server.inspect_session(receipt)$(.$wait)??.name().as_bytes(), b"hooked");
        fixture.shutdown()$(.$wait)??;
    }};
}

const DROP_REPLY: &str = r#"#!/bin/sh
set -eu
case "$*" in
    *libtmux-create:*)
        echo dispatch >> "$0.log"
        "${LIBTMUX_TEST_TMUX:-tmux}" "$@" >/dev/null
        echo 'duplicate session: lost' >&2
        exit 1 ;;
esac
exec "${LIBTMUX_TEST_TMUX:-tmux}" "$@"
"#;

macro_rules! lost_reply {
    ($client:ident $(.$wait:ident)?) => {{
        use libtmux::$client::{Server, test::{TestServer, install_executable}};
        let fixture = TestServer::new()$(.$wait)??;
        let root = fixture.socket_path().parent().ok_or("missing fixture directory")?;
        let dir = tempfile::tempdir_in(root)?;
        let client = dir.path().join("client");
        install_executable(&client, DROP_REPLY)?;
        let server = Server::builder()
            .socket_path(fixture.socket_path())
            .config_file("/dev/null")
            .tmux_executable(&client)
            .build()?;
        let error = server.find_or_create_session("lost")$(.$wait)?.unwrap_err();
        assert_eq!(error.operation_effect(), Some(Effect::Unknown));
        assert!(error.creation_evidence().is_none());
        assert!(!error.is_transient());
        assert!(fixture.server().session("lost")$(.$wait)??.is_some());
        assert_eq!(std::fs::read(client.with_extension("log"))?, b"dispatch\n");
        server.shutdown()$(.$wait)??;
        dir.close()?;
        fixture.shutdown()$(.$wait)??;
    }};
}

macro_rules! independent_client {
    ($client:ident, $fixture:ident) => {
        libtmux::$client::Server::builder()
            .socket_path($fixture.socket_path())
            .tmux_executable(std::env::var_os("LIBTMUX_TEST_TMUX").unwrap_or_else(|| "tmux".into()))
            .config_file("/dev/null")
            .build()?
    };
}

fn check_race(a: SessionOutcome, b: SessionOutcome) {
    assert_eq!(a.session_key(), b.session_key());
    assert!(matches!(
        (a, b),
        (SessionOutcome::Created(_), SessionOutcome::Reused(_))
            | (SessionOutcome::Reused(_), SessionOutcome::Created(_))
    ));
}

#[cfg(feature = "blocking")]
#[test]
fn real_tmux_compat_blocking_exact_session() -> TestResult {
    exact_session!(blocking);
    Ok(())
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn real_tmux_compat_tokio_exact_session() -> TestResult {
    exact_session!(tokio.await);
    Ok(())
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_lost_reply() -> TestResult {
    lost_reply!(blocking);
    Ok(())
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_lost_reply() -> TestResult {
    lost_reply!(tokio.await);
    Ok(())
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_race() -> TestResult {
    let fixture = libtmux::blocking::test::TestServer::new()?;
    let server = fixture.server();
    let peer = independent_client!(blocking, fixture);
    let start = std::sync::Barrier::new(2);
    let request = |server: &libtmux::blocking::Server| {
        start.wait();
        server.find_or_create_session("race")
    };
    let (first, second) = std::thread::scope(|scope| {
        let other = scope.spawn(|| request(&peer));
        (request(server), other.join().unwrap())
    });
    peer.shutdown()?;
    check_race(first?, second?);
    fixture.shutdown()?;
    Ok(())
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_race() -> TestResult {
    let fixture = libtmux::tokio::test::TestServer::new().await?;
    let server = fixture.server();
    let peer = independent_client!(tokio, fixture);
    let (first, second) = tokio::join!(
        server.find_or_create_session("race"),
        peer.find_or_create_session("race"),
    );
    peer.shutdown().await?;
    check_race(first?, second?);
    fixture.shutdown().await?;
    Ok(())
}
