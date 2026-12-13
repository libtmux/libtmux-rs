//! External callers can classify failures from either native client.

#[cfg(all(feature = "test-support", any(feature = "blocking", feature = "tokio")))]
macro_rules! daemon_endpoints {
    ($client:ident $(.$wait:ident)?) => {{
        use std::os::unix::net::UnixListener;

        use libtmux::{$client::Server, ErrorKind};

        let directory = crate::fixture::directory()?;
        let socket = directory.path().join("s");
        let server = Server::builder().socket_path(&socket).build()?;
        let executable = server.capabilities()$(.$wait)??;
        assert!(!executable.tmux_version().raw().is_empty());
        let absent = server.daemon_version()$(.$wait)?.unwrap_err();
        assert_eq!(absent.kind(), ErrorKind::ServerGone);
        assert!(!socket.exists());

        drop(UnixListener::bind(&socket)?);
        let stale = server.daemon_version()$(.$wait)?.unwrap_err();
        assert_eq!(stale.kind(), ErrorKind::ServerGone);
        assert!(server.daemon_capabilities()$(.$wait)??.is_none());
        server.shutdown()$(.$wait)??;

        let file = directory.path().join("file");
        std::fs::write(&file, [])?;
        let blocked = Server::builder().socket_path(file.join("s")).build()?;
        let error = blocked.daemon_version()$(.$wait)?.unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Transport);
        assert!(blocked.daemon_capabilities()$(.$wait)?.is_err());
        blocked.shutdown()$(.$wait)??;
    }};
}

#[cfg(all(feature = "blocking", feature = "test-support"))]
#[test]
fn blocking_distinguishes_an_absent_daemon_from_a_failed_query()
-> Result<(), Box<dyn std::error::Error>> {
    daemon_endpoints!(blocking);
    Ok(())
}

#[cfg(all(feature = "blocking", feature = "test-support"))]
#[test]
fn blocking_buffer_distinguishes_an_absent_daemon_from_an_unknown_name() {
    let guard = libtmux::blocking::test::TestServer::new().unwrap();
    let other =
        libtmux::blocking::Server::at(guard.socket_path().with_file_name("absent")).unwrap();
    let name = b"absent\n\xff";
    assert_eq!(guard.server().buffer(name).unwrap(), None);
    let error = other.buffer(name).unwrap_err();
    assert_eq!(error.kind(), libtmux::ErrorKind::ServerGone);
    other.shutdown().unwrap();
    guard.shutdown().unwrap();
}

#[cfg(all(feature = "tokio", feature = "test-support"))]
#[tokio::test]
async fn tokio_distinguishes_an_absent_daemon_from_a_failed_query()
-> Result<(), Box<dyn std::error::Error>> {
    daemon_endpoints!(tokio.await);
    Ok(())
}

#[cfg(all(feature = "tokio", feature = "test-support"))]
#[tokio::test]
async fn tokio_buffer_distinguishes_an_absent_daemon_from_an_unknown_name() {
    let guard = libtmux::tokio::test::TestServer::new().await.unwrap();
    let other = libtmux::tokio::Server::at(guard.socket_path().with_file_name("absent")).unwrap();
    let name = b"absent\n\xff";
    assert_eq!(guard.server().buffer(name).await.unwrap(), None);
    let error = other.buffer(name).await.unwrap_err();
    assert_eq!(error.kind(), libtmux::ErrorKind::ServerGone);
    other.shutdown().await.unwrap();
    guard.shutdown().await.unwrap();
}

#[cfg(all(feature = "blocking", feature = "test-support"))]
#[test]
fn blocking_creation_uses_the_facade_error() -> Result<(), libtmux::Error> {
    let fixture = libtmux::blocking::test::TestServer::new().unwrap();
    let server = fixture.server();
    fixture.session("keeper")?;
    let receipt = server.new_session("facade-errors")?;
    server.kill_created_session(&receipt)?;
    let replacement = server.new_session("facade-errors")?;
    let error = server.kill_created_session(&receipt).unwrap_err();
    assert_eq!(error.kind(), libtmux::blocking::ErrorKind::ObjectGone);
    assert_eq!(error.operation_effect(), Some(libtmux::Effect::Unknown));
    let other = libtmux::blocking::Server::builder()
        .socket_path(fixture.socket_path().with_file_name("other"))
        .build()?;
    let mismatch = other.kill_created_session(&receipt).unwrap_err();
    assert_eq!(mismatch.kind(), libtmux::blocking::ErrorKind::InvalidInput);
    assert_eq!(
        mismatch.operation_effect(),
        Some(libtmux::Effect::NotSubmitted)
    );
    assert_eq!(
        server.inspect_session(&replacement)?.id(),
        &replacement.session()
    );
    fixture.shutdown().unwrap();
    Ok(())
}

#[cfg(all(feature = "tokio", feature = "test-support"))]
#[tokio::test]
async fn tokio_creation_uses_the_facade_error() -> Result<(), libtmux::Error> {
    let fixture = libtmux::tokio::test::TestServer::new().await.unwrap();
    let server = fixture.server();
    fixture.session("keeper").await?;
    let receipt = server.new_session("facade-errors").await?;
    server.kill_created_session(&receipt).await?;
    let replacement = server.new_session("facade-errors").await?;
    let error = server.kill_created_session(&receipt).await.unwrap_err();
    assert_eq!(error.kind(), libtmux::tokio::ErrorKind::ObjectGone);
    assert_eq!(error.operation_effect(), Some(libtmux::Effect::Unknown));
    let other = libtmux::tokio::Server::builder()
        .socket_path(fixture.socket_path().with_file_name("other"))
        .build()?;
    let mismatch = other.kill_created_session(&receipt).await.unwrap_err();
    assert_eq!(mismatch.kind(), libtmux::tokio::ErrorKind::InvalidInput);
    assert_eq!(
        mismatch.operation_effect(),
        Some(libtmux::Effect::NotSubmitted)
    );
    assert_eq!(
        server.inspect_session(&replacement).await?.id(),
        &replacement.session()
    );
    fixture.shutdown().await.unwrap();
    Ok(())
}

#[cfg(all(feature = "blocking", feature = "tokio", feature = "test-support"))]
#[tokio::test]
async fn both_clients_evaluate_the_daemon_they_observe() -> Result<(), Box<dyn std::error::Error>> {
    use libtmux::{CapabilityDefinition, blocking, tokio as asynchronous};

    let fixture = asynchronous::test::TestServer::new().await?;
    let server = fixture.server();
    fixture.session("capability-reader").await?;
    let observed = server.daemon_version().await?;
    let discovered = server.daemon_capabilities().await?.ok_or("live daemon")?;
    assert_eq!(discovered.tmux_version(), &observed);
    let socket = server.socket_path().to_owned();
    let expected = discovered.clone();
    tokio::task::spawn_blocking(
        move || -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
            let client = blocking::Server::builder().socket_path(&socket).build()?;
            let report = client.daemon_capabilities()?.ok_or("live daemon")?;
            assert_eq!(report, expected);
            let feature =
                CapabilityDefinition::find("layout-json").ok_or("unknown layout feature")?;
            assert_eq!(
                report
                    .feature(feature.id())
                    .ok_or("missing layout status")?
                    .support(),
                feature.support(report.tmux_version())
            );
            client.shutdown()?;
            Ok(())
        },
    )
    .await?
    .map_err(|error| error.to_string())?;
    fixture.shutdown().await?;
    Ok(())
}

#[cfg(all(feature = "test-support", any(feature = "blocking", feature = "tokio")))]
macro_rules! delayed_channel_probe {
    ($client:ident $(.$wait:ident)?) => {{
        use libtmux::$client::{
            ChannelWait, Server,
            test::{TestServer, install_executable, scaled},
        };
        use std::time::Duration;

        let fixture = TestServer::new()$(.$wait)??;
        fixture.session("keeper")$(.$wait)??;
        let root = fixture.socket_path().parent().ok_or("missing fixture root")?;
        let dir = tempfile::tempdir_in(root)?;
        let client = dir.path().join("client");
        install_executable(&client, r#"#!/bin/sh
set -eu
case "$*" in
    *libtmux-generation:*)
        if ! test -f "$0.probed"; then
            : > "$0.probed"
            exec /bin/sleep 60
        fi ;;
esac
exec "${LIBTMUX_TEST_TMUX:-tmux}" "$@"
"#)?;
        let server = Server::builder()
            .socket_path(fixture.socket_path())
            .tmux_executable(&client)
            .build()?;
        let within = scaled(Duration::from_millis(300));
        let outcome = server.wait_for_channel("ready", within)$(.$wait)?;
        assert!(client.with_extension("probed").is_file());
        assert_eq!(outcome?, ChannelWait::TimedOut);
        fixture.server().signal_channel("ready")$(.$wait)??;
        assert_eq!(
            server.wait_for_channel("ready", Duration::from_secs(5))$(.$wait)??,
            ChannelWait::Signalled,
        );
        server.shutdown()$(.$wait)??;
        dir.close()?;
        fixture.shutdown()$(.$wait)??;
    }};
}

#[cfg(all(feature = "blocking", feature = "test-support"))]
#[test]
fn blocking_channel_wait_includes_daemon_observation() -> Result<(), Box<dyn std::error::Error>> {
    delayed_channel_probe!(blocking);
    Ok(())
}

#[cfg(all(feature = "tokio", feature = "test-support"))]
#[tokio::test]
async fn tokio_channel_wait_includes_daemon_observation() -> Result<(), Box<dyn std::error::Error>>
{
    delayed_channel_probe!(tokio.await);
    Ok(())
}
