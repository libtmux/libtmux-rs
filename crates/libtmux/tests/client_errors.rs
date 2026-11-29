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
