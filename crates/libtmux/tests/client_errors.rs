//! External callers can propagate setup and creation errors with the facade type.

#[cfg(feature = "blocking")]
#[test]
fn blocking_explicit_socket_uses_the_facade_error() -> Result<(), libtmux::Error> {
    let socket = std::path::Path::new("/tmp/libtmux-rs-test/facade-blocking");
    let server = libtmux::blocking::Server::at(socket)?;
    assert_eq!(server.socket_path(), socket);
    assert_eq!(server.default_timeout(), std::time::Duration::from_secs(5));
    assert!(matches!(
        libtmux::blocking::Server::at("relative"),
        Err(libtmux::Error::InvalidServerConfiguration {
            kind: libtmux::blocking::ServerConfigurationErrorKind::RelativeSocketPath,
            ..
        })
    ));
    Ok(())
}

#[cfg(feature = "tokio")]
#[test]
fn tokio_explicit_socket_uses_the_facade_error() -> Result<(), libtmux::Error> {
    let socket = std::path::Path::new("/tmp/libtmux-rs-test/facade-tokio");
    let server = libtmux::tokio::Server::at(socket)?;
    assert_eq!(server.socket_path(), socket);
    assert_eq!(server.default_timeout(), std::time::Duration::from_secs(5));
    assert!(matches!(
        libtmux::tokio::Server::at("relative"),
        Err(libtmux::Error::InvalidServerConfiguration {
            kind: libtmux::tokio::ServerConfigurationErrorKind::RelativeSocketPath,
            ..
        })
    ));
    Ok(())
}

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
