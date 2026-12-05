//! External callers can propagate either client's creation errors with the facade type.

#[cfg(all(feature = "blocking", feature = "test-support"))]
#[test]
fn blocking_creation_uses_the_facade_error() -> Result<(), libtmux::Error> {
    let fixture = libtmux::blocking::test::TestServer::new().unwrap();
    let server = fixture.server();
    let receipt = server.new_session("facade-errors")?;
    server.kill_created_session(&receipt)?;
    fixture.shutdown().unwrap();
    Ok(())
}

#[cfg(all(feature = "tokio", feature = "test-support"))]
#[tokio::test]
async fn tokio_creation_uses_the_facade_error() -> Result<(), libtmux::Error> {
    let fixture = libtmux::tokio::test::TestServer::new().await.unwrap();
    let server = fixture.server();
    let receipt = server.new_session("facade-errors").await?;
    server.kill_created_session(&receipt).await?;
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
