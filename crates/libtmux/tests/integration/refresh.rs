//! One session refresh must fit the reply budget for a single row.

use std::fs;

use libtmux::{Error, OperationError, OutputLimits};

use super::generation::CLIENT;

type TestResult = Result<(), Box<dyn std::error::Error>>;

const LIMIT: usize = 2048;

#[track_caller]
fn assert_stdout_limit(error: &Error) {
    let limited = match error {
        Error::OutputLimitExceeded {
            stream: "stdout",
            limit: LIMIT,
            ..
        } => true,
        Error::CoreOperation { source } => matches!(
            **source,
            OperationError::OutputLimit {
                stream: "stdout",
                limit: LIMIT,
            }
        ),
        _ => false,
    };
    assert!(
        limited,
        "expected the {LIMIT}-byte stdout limit, got {error:?}"
    );
}

macro_rules! refresh_one_session {
    ($client:ident $(.$wait:ident)?) => {{
        use libtmux::$client::{Server, test::{TestServer, install_executable}};

        let fixture = TestServer::new()$(.$wait)??;
        let owner = fixture.server();
        let receipt = owner.new_session("keeper")$(.$wait)??;
        let mut keeper = owner.inspect_session(&receipt)$(.$wait)??;
        let root = fixture.socket_path().parent().ok_or("missing fixture directory")?;
        let directory = tempfile::tempdir_in(root)?;
        let executable = directory.path().join("client");
        install_executable(&executable, CLIENT)?;
        let reader = Server::builder()
            .socket_path(fixture.socket_path())
            .tmux_executable(&executable)
            .output_limits(OutputLimits::default().max_stdout_bytes(LIMIT))
            .build()?;
        let mut session = reader.inspect_session(&receipt)$(.$wait)??;

        let mut others = Vec::new();
        for index in 0..6 {
            let name = format!("unrelated-{index}-{}", "z".repeat(512));
            others.push(owner.new_session(name)$(.$wait)??);
        }
        assert_stdout_limit(&reader.sessions()$(.$wait)?.unwrap_err());
        keeper.rename("renamed")$(.$wait)??;

        let reads = executable.with_extension("reads");
        fs::write(&reads, "")?;
        let updated = session.refreshed()$(.$wait)??;
        assert_eq!(updated.key(), session.key());
        assert_eq!(updated.name().as_bytes(), b"renamed");
        assert_eq!(session.name().as_bytes(), b"keeper");
        session.refresh()$(.$wait)??;
        assert_eq!(session.name().as_bytes(), b"renamed");
        assert_eq!(fs::read_to_string(reads)?, "read\nread\n");

        // Replay another session's genuine row from this daemon.
        let before = session.snapshot().clone();
        let cache = executable.with_extension("cache");
        fs::write(&cache, "")?;
        let other = reader.inspect_session(&others[0])$(.$wait)??;
        assert_ne!(other.id(), session.id());
        let mismatch = session.refresh()$(.$wait)?.unwrap_err();
        assert!(matches!(&mismatch,
            Error::DecodeListing { list_command: "list-sessions", detail, .. }
                if detail.row() == Some(0) && detail.field_name() == Some("session_id")
        ), "{mismatch:?}");
        assert_eq!(session.snapshot(), &before);
        fs::remove_file(cache)?;

        let refuse = executable.with_extension("refuse");
        fs::write(&refuse, "")?;
        let refusal = session.refresh()$(.$wait)?.unwrap_err();
        assert!(matches!(&refusal,
            Error::CommandFailed { stderr, .. } if stderr == "syntax error\n"
        ), "{refusal:?}");
        assert_eq!(session.snapshot(), &before);
        fs::remove_file(refuse)?;

        keeper.kill()$(.$wait)??;
        assert!(session.refresh()$(.$wait)?.unwrap_err().is_object_gone());
        assert_eq!(session.snapshot(), &before);
        reader.shutdown()$(.$wait)??;
        directory.close()?;
        fixture.shutdown()$(.$wait)??;
        Ok(())
    }};
}

#[cfg(feature = "blocking")]
#[test]
fn blocking_refresh_reads_one_session() -> TestResult {
    refresh_one_session!(blocking)
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_refresh_reads_one_session() -> TestResult {
    refresh_one_session!(tokio.await)
}
